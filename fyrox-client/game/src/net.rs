//! Client networking transport — copied almost verbatim from the Bevy client
//! (`client/src/server/mod.rs`), because it's pure `std` + `common` (`proto`)
//! with no engine dependency. A background thread owns the UDP socket and
//! shuttles messages to/from the game over channels.

use std::net::UdpSocket;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy_physics_common as proto;

#[derive(Debug)]
pub struct NetLink {
    pub to_net: Sender<proto::ClientMessage>,
    pub from_net: Arc<Mutex<Receiver<proto::ServerMessage>>>,
}

/// Spin up the socket thread and return the channel link. Opt-in via the
/// `BEVYMMO_SERVER` env var (e.g. `127.0.0.1:5555`).
pub fn connect(addr: &str) -> std::io::Result<NetLink> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(addr)?;
    socket.set_nonblocking(true)?;

    let (to_net_tx, to_net_rx) = channel::<proto::ClientMessage>();
    let (from_net_tx, from_net_rx) = channel::<proto::ServerMessage>();

    let class = match std::env::var("BEVYMMO_CLASS").as_deref() {
        Ok("warrior") => proto::Class::Warrior,
        Ok("priest") => proto::Class::Priest,
        _ => proto::Class::Mage,
    };
    let name = std::env::var("BEVYMMO_NAME").unwrap_or_else(|_| "Adventurer".into());
    socket
        .send(&proto::encode(&proto::ClientMessage::Hello {
            protocol: proto::PROTOCOL_VERSION,
            name,
            class,
        }))
        .ok();

    std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        loop {
            loop {
                match socket.recv(&mut buf) {
                    Ok(n) => {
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
