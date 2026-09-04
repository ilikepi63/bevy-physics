//! End-to-end networking smoke test: spin up the real UDP server loop, connect
//! a bare-socket client, stream input, and confirm the authoritative snapshots
//! reflect the client's movement.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy_physics_common::*;
use bevy_physics_server::run_server;

fn recv_server_msg(socket: &UdpSocket, deadline: Duration) -> Option<ServerMessage> {
    socket
        .set_read_timeout(Some(deadline))
        .expect("set timeout");
    let mut buf = [0u8; 2048];
    match socket.recv_from(&mut buf) {
        Ok((n, _)) => decode::<ServerMessage>(&buf[..n]),
        Err(_) => None,
    }
}

#[test]
fn client_connects_and_moves() {
    // Server on an OS-assigned port.
    let server_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let server_addr = server_socket.local_addr().unwrap();

    let running = Arc::new(AtomicBool::new(true));
    let handle = {
        let running = running.clone();
        std::thread::spawn(move || run_server(server_socket, running).unwrap())
    };

    // Client.
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    client.connect(server_addr).unwrap();

    // Handshake.
    client
        .send(&encode(&ClientMessage::Hello {
            protocol: PROTOCOL_VERSION,
            name: "Tester".into(),
            class: Class::Mage,
        }))
        .unwrap();

    // Expect a Welcome within a second.
    let mut my_id = None;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) && my_id.is_none() {
        if let Some(ServerMessage::Welcome { your_id, .. }) =
            recv_server_msg(&client, Duration::from_millis(500))
        {
            my_id = Some(your_id);
        }
    }
    let my_id = my_id.expect("server should have welcomed us");

    // Grab an initial position from a snapshot.
    let mut start_pos = None;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) && start_pos.is_none() {
        if let Some(ServerMessage::Snapshot { players, .. }) =
            recv_server_msg(&client, Duration::from_millis(500))
        {
            start_pos = players.iter().find(|p| p.id == my_id).map(|p| p.position);
        }
    }
    let start_pos = start_pos.expect("we should appear in a snapshot");

    // Stream "full forward" input for ~1 second.
    for seq in 0..30 {
        let mut input = InputCommand::default();
        input.seq = seq;
        input.move_dir = Vec2::new(0.0, 1.0);
        input.yaw = 0.0;
        client.send(&encode(&ClientMessage::Input(input))).unwrap();
        std::thread::sleep(Duration::from_millis(33));
    }

    // Confirm the authoritative position advanced.
    let mut end_pos = start_pos;
    let mut last_seq_ack = 0;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        if let Some(ServerMessage::Snapshot { players, .. }) =
            recv_server_msg(&client, Duration::from_millis(500))
        {
            if let Some(p) = players.iter().find(|p| p.id == my_id) {
                end_pos = p.position;
                last_seq_ack = p.last_processed_input;
            }
        }
    }

    running.store(false, Ordering::Relaxed);
    let _ = handle.join();

    let moved = end_pos.distance(start_pos);
    assert!(moved > 3.0, "player should have moved (moved {moved:.2} m)");
    assert!(last_seq_ack > 0, "server should have acked our inputs");
}
