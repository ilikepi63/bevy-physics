//! Authoritative game simulation + UDP networking for the WoW-inspired TPS MMO.
//!
//! The design follows the plan's Phase 2: a headless Rust server that owns the
//! *authoritative* world state, runs a fixed 20 Hz simulation, validates player
//! input and combat, and broadcasts snapshots to every connected client.
//!
//! The simulation ([`World`]) is deliberately decoupled from the transport so
//! it can be unit-tested without sockets; [`run_server`] wraps it in a plain
//! `std::net::UdpSocket` loop (QUIC/`quinn` is a later optimisation — UDP is
//! enough to get "N players moving and shooting" working and testable today).

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy_physics_common::*;

use crate::world::World;

mod user;
mod world;

pub struct ServerProjectile {
    pub id: u32,
    pub owner: PlayerId,
    pub position: Vec3,
    pub velocity: Vec3,
    pub ability_id: u8,
    pub power: i32,
    pub life: f32,
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

/// Per-connection bookkeeping.
struct Connections {
    addr_to_id: HashMap<SocketAddr, PlayerId>,
    id_to_addr: HashMap<PlayerId, SocketAddr>,
    next_id: PlayerId,
}

impl Connections {
    fn new() -> Self {
        Self {
            addr_to_id: HashMap::new(),
            id_to_addr: HashMap::new(),
            next_id: 1,
        }
    }
}

/// Run the authoritative server loop on `socket` until `running` is cleared.
///
/// The loop drains all pending packets, advances the simulation on a fixed 20
/// Hz timestep, and broadcasts a snapshot (plus any combat events) each tick.
pub fn run_server(socket: UdpSocket, running: Arc<AtomicBool>) -> std::io::Result<()> {
    socket.set_nonblocking(true)?;
    let mut world = World::new();
    let mut conns = Connections::new();
    let mut buf = [0u8; 2048];

    let tick_dt = 1.0 / SERVER_TICK_HZ as f32;
    let tick_duration = Duration::from_secs_f32(tick_dt);
    let mut last = Instant::now();
    let mut accumulator = 0.0f32;

    println!(
        "[server] authoritative loop up at {} Hz on {}",
        SERVER_TICK_HZ,
        socket.local_addr()?
    );

    while running.load(Ordering::Relaxed) {
        // 1. Drain all pending inbound packets.
        loop {
            match socket.recv_from(&mut buf) {
                Ok((n, src)) => {
                    if let Some(msg) = decode::<ClientMessage>(&buf[..n]) {
                        handle_client_message(&socket, &mut world, &mut conns, src, msg);
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        // 2. Fixed-timestep simulation.
        let now = Instant::now();
        accumulator += now.duration_since(last).as_secs_f32();
        last = now;
        // Guard against a long stall producing a spiral of death.
        accumulator = accumulator.min(0.25);

        let mut stepped = false;
        while accumulator >= tick_dt {
            world.step(tick_dt);
            accumulator -= tick_dt;
            stepped = true;
        }

        // 3. Broadcast state once per stepped frame.
        if stepped {
            let snapshot = encode(&world.snapshot());
            let events: Vec<Vec<u8>> = world.drain_events().iter().map(encode).collect();
            for addr in conns.id_to_addr.values() {
                let _ = socket.send_to(&snapshot, addr);
                for ev in &events {
                    let _ = socket.send_to(ev, addr);
                }
            }
        }

        std::thread::sleep(tick_duration / 4);
    }

    println!("[server] shutting down");
    Ok(())
}

fn handle_client_message(
    socket: &UdpSocket,
    world: &mut World,
    conns: &mut Connections,
    src: SocketAddr,
    msg: ClientMessage,
) {
    match msg {
        ClientMessage::Hello {
            protocol,
            name,
            class,
        } => {
            if protocol != PROTOCOL_VERSION {
                let _ = socket.send_to(
                    &encode(&ServerMessage::Rejected {
                        reason: format!("protocol mismatch (server {PROTOCOL_VERSION})"),
                    }),
                    src,
                );
                return;
            }
            // Re-Hello from a known address is idempotent.
            let id = *conns.addr_to_id.entry(src).or_insert_with(|| {
                let id = conns.next_id;
                conns.next_id += 1;
                id
            });
            if world.player(id).is_none() {
                world.add_player(id, name.clone(), class);
                conns.id_to_addr.insert(id, src);
                println!("[server] player {id} '{name}' joined as {class:?}");
                // Tell everyone else.
                let joined = encode(&ServerMessage::PlayerJoined { id, name, class });
                for (other_id, addr) in &conns.id_to_addr {
                    if *other_id != id {
                        let _ = socket.send_to(&joined, addr);
                    }
                }
            }
            let _ = socket.send_to(
                &encode(&ServerMessage::Welcome {
                    your_id: id,
                    tick: world.tick,
                }),
                src,
            );
        }
        ClientMessage::Input(input) => {
            if let Some(&id) = conns.addr_to_id.get(&src) {
                world.set_input(id, input);
            }
        }
        ClientMessage::Ping(nonce) => {
            let _ = socket.send_to(&encode(&ServerMessage::Pong(nonce)), src);
        }
        ClientMessage::Goodbye => {
            if let Some(id) = conns.addr_to_id.remove(&src) {
                conns.id_to_addr.remove(&id);
                world.remove_player(id);
                println!("[server] player {id} left");
                let left = encode(&ServerMessage::PlayerLeft { id });
                for addr in conns.id_to_addr.values() {
                    let _ = socket.send_to(&left, addr);
                }
            }
        }
    }
}
