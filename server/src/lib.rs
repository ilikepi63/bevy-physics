//! Authoritative game simulation + networking for the WoW-inspired TPS MMO.
//!
//! A headless server that owns the *authoritative* world, runs a fixed 20 Hz
//! simulation, validates player actions and combat, and replicates the world
//! to each client as versioned diffs (`common::replication`).
//!
//! The simulation ([`World`]) is decoupled from the transport so it can be
//! unit-tested without sockets; [`run_server`] runs it over renet (netcode.io
//! on UDP): a reliable-ordered channel for actions, diffs and events, and an
//! unreliable channel for movement input.

use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bevy_physics_common::*;
use renet::{ClientId, ConnectionConfig, DefaultChannel, RenetServer, ServerEvent};
use renet_netcode::{NetcodeServerTransport, ServerAuthentication, ServerConfig};

use crate::world::{Action, World};

mod user;
mod world;

pub struct ServerProjectile {
    pub id: u32,
    pub owner: PlayerId,
    /// Spawn point + server time (replicated; clients extrapolate from these).
    pub origin: Vec3,
    pub spawn_time: f64,
    /// Current position (server-side hit detection).
    pub position: Vec3,
    pub velocity: Vec3,
    /// The spell it delivers when it hits.
    pub payload: world::Payload,
    pub life: f32,
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

/// Most clients the server accepts at once.
const MAX_CLIENTS: usize = 64;

/// One joined client: its player and its replication feed.
struct Session {
    player: PlayerId,
    feed: ClientFeed,
}

fn send(server: &mut RenetServer, client: ClientId, msg: &ServerMessage) {
    server.send_message(client, DefaultChannel::ReliableOrdered, encode(msg));
}

fn full_state(feed: &ClientFeed, server_time: f64) -> ServerMessage {
    ServerMessage::FullState {
        version: feed.version(),
        server_time,
        state: feed.state().clone(),
    }
}

/// Run the authoritative server on `socket` until `running` is cleared.
///
/// Each loop: pump renet, handle connects/disconnects and client messages
/// (movement → `set_input`, casts → queued actions, catch-up requests), step
/// the fixed 20 Hz simulation (which applies the batched actions), then send
/// each client a diff if its view changed, plus any combat events.
pub fn run_server(socket: UdpSocket, running: Arc<AtomicBool>) -> std::io::Result<()> {
    let local = socket.local_addr()?;
    let mut server = RenetServer::new(ConnectionConfig::default());
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let mut transport = NetcodeServerTransport::new(
        ServerConfig {
            current_time: now,
            max_clients: MAX_CLIENTS,
            protocol_id: NETCODE_PROTOCOL_ID,
            public_addresses: vec![local],
            // LAN prototype: no token server yet, so connect unauthenticated
            // (netcode skips the host-list check in this mode).
            authentication: ServerAuthentication::Unsecure,
        },
        socket,
    )?;

    let mut world = World::new();
    let mut sessions: HashMap<ClientId, Session> = HashMap::new();
    let mut next_player: PlayerId = 1;

    let tick_dt = 1.0 / SERVER_TICK_HZ as f32;
    let mut last = Instant::now();
    let mut accumulator = 0.0f32;

    println!("[server] authoritative loop up at {SERVER_TICK_HZ} Hz on {local} (renet/netcode)");

    while running.load(Ordering::Relaxed) {
        let now = Instant::now();
        let elapsed = now.duration_since(last);
        last = now;

        server.update(elapsed);
        if let Err(e) = transport.update(elapsed, &mut server) {
            eprintln!("[server] transport error: {e}");
        }

        // Connections: a client becomes a player once it sends `Hello`; a
        // disconnect (clean or timed out) removes it.
        while let Some(event) = server.get_event() {
            match event {
                ServerEvent::ClientConnected { client_id } => {
                    println!("[server] client {client_id} connected");
                }
                ServerEvent::ClientDisconnected { client_id, reason } => {
                    if let Some(session) = sessions.remove(&client_id) {
                        let id = session.player;
                        world.remove_player(id);
                        println!("[server] player {id} left ({reason})");
                        server.broadcast_message(
                            DefaultChannel::ReliableOrdered,
                            encode(&ServerMessage::PlayerLeft { id }),
                        );
                    }
                }
            }
        }

        for client_id in server.clients_id() {
            // Movement: unreliable, latest wins.
            while let Some(bytes) = server.receive_message(client_id, DefaultChannel::Unreliable) {
                if let (Some(ClientMessage::Input(input)), Some(s)) =
                    (decode::<ClientMessage>(&bytes), sessions.get(&client_id))
                {
                    world.set_input(s.player, input);
                }
            }
            // Everything else: reliable, in order.
            while let Some(bytes) = server.receive_message(client_id, DefaultChannel::ReliableOrdered) {
                let Some(msg) = decode::<ClientMessage>(&bytes) else {
                    continue;
                };
                match msg {
                    ClientMessage::Hello { name, class } => {
                        if sessions.contains_key(&client_id) {
                            continue;
                        }
                        let id = next_player;
                        next_player += 1;
                        world.add_player(id, name.clone(), class);
                        println!("[server] player {id} '{name}' joined as {class:?}");
                        let feed = ClientFeed::new(world.world_state());
                        send(&mut server, client_id, &ServerMessage::Welcome { your_id: id });
                        if let Some(book) = world.spellbook(id) {
                            send(&mut server, client_id, &book);
                        }
                        send(&mut server, client_id, &full_state(&feed, world.time));
                        server.broadcast_message_except(
                            client_id,
                            DefaultChannel::ReliableOrdered,
                            encode(&ServerMessage::PlayerJoined { id, name, class }),
                        );
                        sessions.insert(client_id, Session { player: id, feed });
                    }
                    ClientMessage::BeginCast { spell_id } => {
                        if let Some(s) = sessions.get(&client_id) {
                            world.queue_action(s.player, Action::BeginCast { spell_id });
                        }
                    }
                    ClientMessage::ReleaseCast { spell_id, aim } => {
                        if let Some(s) = sessions.get(&client_id) {
                            world.queue_action(s.player, Action::ReleaseCast { spell_id, aim });
                        }
                    }
                    ClientMessage::RequestDiffs { from, to } => {
                        if let Some(s) = sessions.get(&client_id) {
                            // Resend from history, or a full state if it's gone.
                            let replies: Vec<ServerMessage> = match s.feed.diffs(from, to) {
                                Some(diffs) => diffs
                                    .into_iter()
                                    .map(|d| ServerMessage::Diff {
                                        version: d.version,
                                        server_time: d.server_time,
                                        diff: d.diff,
                                    })
                                    .collect(),
                                None => vec![full_state(&s.feed, world.time)],
                            };
                            for reply in &replies {
                                send(&mut server, client_id, reply);
                            }
                        }
                    }
                    ClientMessage::Input(input) => {
                        if let Some(s) = sessions.get(&client_id) {
                            world.set_input(s.player, input);
                        }
                    }
                    // Spellbook edits: reply with the updated spellbook or a
                    // rejection.
                    ClientMessage::SetSpecialization(spec) => {
                        if let Some(reply) = sessions.get(&client_id).and_then(|s| world.set_specialization(s.player, spec)) {
                            send(&mut server, client_id, &reply);
                        }
                    }
                    ClientMessage::SaveSpell { id, design } => {
                        if let Some(reply) = sessions.get(&client_id).and_then(|s| world.save_spell(s.player, id, design)) {
                            send(&mut server, client_id, &reply);
                        }
                    }
                    ClientMessage::MoveSpell { id, up } => {
                        if let Some(reply) = sessions.get(&client_id).and_then(|s| world.move_spell(s.player, id, up)) {
                            send(&mut server, client_id, &reply);
                        }
                    }
                    ClientMessage::DeleteSpell { id } => {
                        if let Some(reply) = sessions.get(&client_id).and_then(|s| world.delete_spell(s.player, id)) {
                            send(&mut server, client_id, &reply);
                        }
                    }
                }
            }
        }

        // Fixed-timestep simulation (guard against a stall spiral).
        accumulator = (accumulator + elapsed.as_secs_f32()).min(0.25);
        let mut stepped = false;
        while accumulator >= tick_dt {
            world.step(tick_dt);
            accumulator -= tick_dt;
            stepped = true;
        }

        if stepped {
            // Replicate: a diff to each client whose view changed.
            let state = world.world_state();
            for (&client_id, session) in sessions.iter_mut() {
                if let Some(d) = session.feed.update(&state, world.time) {
                    let msg = ServerMessage::Diff {
                        version: d.version,
                        server_time: d.server_time,
                        diff: d.diff,
                    };
                    server.send_message(client_id, DefaultChannel::ReliableOrdered, encode(&msg));
                }
            }
            for event in world.drain_events() {
                let bytes = encode(&event);
                for &client_id in sessions.keys() {
                    server.send_message(client_id, DefaultChannel::ReliableOrdered, bytes.clone());
                }
            }
        }

        transport.send_packets(&mut server);
        std::thread::sleep(Duration::from_millis(4));
    }

    println!("[server] shutting down");
    Ok(())
}
