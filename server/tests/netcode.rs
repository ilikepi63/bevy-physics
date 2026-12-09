//! End-to-end networking smoke test: run the real server loop, connect a renet
//! client, stream movement, cast a spell, and check the replicated world
//! (full state + versioned diffs applied to a `Replica`) reflects both.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bevy_physics_common::*;
use bevy_physics_server::run_server;
use renet::{ConnectionConfig, DefaultChannel, RenetClient};
use renet_netcode::{ClientAuthentication, NetcodeClientTransport};

struct TestClient {
    client: RenetClient,
    transport: NetcodeClientTransport,
    last: Instant,
    my_id: Option<PlayerId>,
    replica: Replica,
    spellbook: Vec<(u8, SpellDesign)>,
}

impl TestClient {
    fn connect(server_addr: std::net::SocketAddr) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
        let transport = NetcodeClientTransport::new(
            now,
            ClientAuthentication::Unsecure {
                server_addr,
                client_id: now.as_nanos() as u64,
                user_data: None,
                protocol_id: NETCODE_PROTOCOL_ID,
            },
            socket,
        )
        .unwrap();
        Self {
            client: RenetClient::new(ConnectionConfig::default()),
            transport,
            last: Instant::now(),
            my_id: None,
            replica: Replica::default(),
            spellbook: Vec::new(),
        }
    }

    /// Pump the connection for `dur`, applying everything received.
    fn pump(&mut self, dur: Duration) {
        let end = Instant::now() + dur;
        while Instant::now() < end {
            let now = Instant::now();
            let dt = now - self.last;
            self.last = now;
            self.client.update(dt);
            self.transport.update(dt, &mut self.client).unwrap();
            while let Some(bytes) = self.client.receive_message(DefaultChannel::ReliableOrdered) {
                match decode::<ServerMessage>(&bytes) {
                    Some(ServerMessage::Welcome { your_id }) => self.my_id = Some(your_id),
                    Some(ServerMessage::Spellbook { spells, .. }) => self.spellbook = spells,
                    Some(ServerMessage::FullState { version, server_time, state }) => {
                        self.replica.full_state(version, server_time, state);
                    }
                    Some(ServerMessage::Diff { version, server_time, diff }) => {
                        let u = self.replica.diff(version, server_time, diff);
                        if let Some((from, to)) = u.request {
                            self.send(ClientMessage::RequestDiffs { from, to }, DefaultChannel::ReliableOrdered);
                        }
                    }
                    _ => {}
                }
            }
            self.transport.send_packets(&mut self.client).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn send(&mut self, msg: ClientMessage, channel: DefaultChannel) {
        self.client.send_message(channel, encode(&msg));
    }

    fn me(&self) -> &PlayerSnapshot {
        let id = self.my_id.expect("welcomed");
        self.replica.state.players.iter().find(|p| p.id == id).expect("we're replicated")
    }
}

#[test]
fn client_connects_moves_and_casts() {
    let server_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let server_addr = server_socket.local_addr().unwrap();
    let running = Arc::new(AtomicBool::new(true));
    let handle = {
        let running = running.clone();
        std::thread::spawn(move || run_server(server_socket, running).unwrap())
    };

    let mut c = TestClient::connect(server_addr);
    let t = Instant::now();
    while !c.client.is_connected() && t.elapsed() < Duration::from_secs(3) {
        c.pump(Duration::from_millis(20));
    }
    assert!(c.client.is_connected(), "should connect over netcode");

    c.send(ClientMessage::Hello { name: "Tester".into(), class: Class::Mage }, DefaultChannel::ReliableOrdered);
    c.pump(Duration::from_millis(400));
    assert!(c.my_id.is_some(), "server should have welcomed us");
    assert!(c.replica.version >= 1, "full state received");
    let start_pos = c.me().position;
    let start_mana = c.me().resource;

    // Stream "full forward" movement for ~1 s (unreliable channel).
    for seq in 0..30 {
        c.send(
            ClientMessage::Input(InputCommand { seq, move_dir: Vec2::new(0.0, 1.0) }),
            DefaultChannel::Unreliable,
        );
        c.pump(Duration::from_millis(33));
    }
    c.send(ClientMessage::Input(InputCommand { seq: 31, move_dir: Vec2::ZERO }), DefaultChannel::Unreliable);
    c.pump(Duration::from_millis(300));
    let moved = c.me().position.distance(start_pos);
    assert!(moved > 3.0, "player should have moved (moved {moved:.2} m)");

    // We got a starter spellbook; an instant spell from it (Frost Nova costs
    // mana) shows up in the replicated state.
    let (nova, _) = c
        .spellbook
        .iter()
        .find(|(_, d)| d.kind == SpellKind::Area && d.types == [PowerType::Frost])
        .expect("starter spellbook has Frost Nova")
        .clone();
    let aim = c.me().position.add(Vec3::new(0.0, 0.0, 5.0));
    c.send(ClientMessage::ReleaseCast { spell_id: nova, aim }, DefaultChannel::ReliableOrdered);
    c.pump(Duration::from_millis(300));
    assert!(c.me().resource < start_mana, "the cast should have spent mana");

    running.store(false, Ordering::Relaxed);
    let _ = handle.join();
}
