//! Client networking transport — copied almost verbatim from the Bevy client
//! (`client/src/server/mod.rs`), because it's pure `std` + `common` (`proto`)
//! with no engine dependency. A background thread owns the UDP socket and
//! shuttles messages to/from the game over channels.

use std::net::UdpSocket;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy_physics_common as proto;

#[derive(Debug)]
pub struct NetLink {
    pub to_net: Sender<proto::ClientMessage>,
    pub from_net: Arc<Mutex<Receiver<proto::ServerMessage>>>,
}

/// Without a packet from the server for this long, re-send `Hello` (handles a
/// lost first Hello, a server started after the client, and server restarts —
/// re-Hello is idempotent server-side).
const HELLO_RETRY: Duration = Duration::from_secs(1);

/// The class we join as (`BEVYMMO_CLASS`: warrior/priest, default mage).
pub fn chosen_class() -> proto::Class {
    match std::env::var("BEVYMMO_CLASS").as_deref() {
        Ok("warrior") => proto::Class::Warrior,
        Ok("priest") => proto::Class::Priest,
        _ => proto::Class::Mage,
    }
}

/// Spin up the socket thread and return the channel link. The address comes
/// from `BEVYMMO_SERVER` or the bundled `data/server.txt` (see `game.rs`).
pub fn connect(addr: &str) -> std::io::Result<NetLink> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(addr)?;
    socket.set_nonblocking(true)?;

    let (to_net_tx, to_net_rx) = channel::<proto::ClientMessage>();
    let (from_net_tx, from_net_rx) = channel::<proto::ServerMessage>();

    let class = chosen_class();
    let name = std::env::var("BEVYMMO_NAME").unwrap_or_else(|_| "Adventurer".into());
    let hello = proto::encode(&proto::ClientMessage::Hello { name, class });

    std::thread::spawn(move || {
        // Max UDP payload: big snapshots (40+ enemies) exceed a few KB.
        let mut buf = vec![0u8; 65_536];
        let mut last_rx: Option<Instant> = None;
        let mut last_hello: Option<Instant> = None;
        loop {
            let quiet = last_rx.is_none_or(|t| t.elapsed() > HELLO_RETRY);
            if quiet && last_hello.is_none_or(|t| t.elapsed() > HELLO_RETRY) {
                let _ = socket.send(&hello);
                last_hello = Some(Instant::now());
            }
            loop {
                match socket.recv(&mut buf) {
                    Ok(n) => {
                        last_rx = Some(Instant::now());
                        if let Some(msg) = proto::decode::<proto::ServerMessage>(&buf[..n]) {
                            if from_net_tx.send(msg).is_err() {
                                return;
                            }
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            while let Ok(msg) = to_net_rx.try_recv() {
                let _ = socket.send(&proto::encode(&msg));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    Ok(NetLink {
        to_net: to_net_tx,
        from_net: Arc::new(Mutex::new(from_net_rx)),
    })
}
