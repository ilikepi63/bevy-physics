//! Client networking (shared design with `fyrox-client/game/src/net.rs`): a
//! background thread runs renet (netcode.io over UDP),
//! keeps the replicated world (`common::Replica`) in step with the server's
//! versioned diffs, and shuttles messages to/from the game over channels.
//! Engine-free (pure `std` + renet + `common`).
//!
//! Channels: movement `Input` goes unreliable (latest wins); `Hello`, casts and
//! catch-up requests go reliable-ordered, as does everything the server sends.

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use bevy_physics_common as proto;
use renet::{ConnectionConfig, DefaultChannel, RenetClient};
use renet_netcode::{ClientAuthentication, NetcodeClientTransport};

/// What the network thread hands the game.
#[derive(Debug)]
pub enum Incoming {
    /// The replicated world advanced to a new version (`server_time` = the
    /// server clock at that version, for extrapolating projectiles/timers).
    State {
        state: proto::WorldState,
        server_time: f64,
    },
    /// Any other server message (welcome, events, joins/leaves, ...).
    Msg(proto::ServerMessage),
    /// The renet connection came up / went down.
    Connected(bool),
}

#[derive(Debug)]
pub struct NetLink {
    pub to_net: Sender<proto::ClientMessage>,
    pub from_net: Arc<Mutex<Receiver<Incoming>>>,
}

/// After a lost connection (or a failed attempt), wait this long and retry —
/// covers a server started after the client and server restarts.
const RECONNECT_DELAY: Duration = Duration::from_secs(1);

/// The class we join as (`BEVYMMO_CLASS`: warrior/priest, default mage).
pub fn chosen_class() -> proto::Class {
    match std::env::var("BEVYMMO_CLASS").as_deref() {
        Ok("warrior") => proto::Class::Warrior,
        Ok("priest") => proto::Class::Priest,
        _ => proto::Class::Mage,
    }
}

/// One renet connection attempt.
struct Connection {
    client: RenetClient,
    transport: NetcodeClientTransport,
    hello_sent: bool,
    replica: proto::Replica,
}

fn open(server: SocketAddr) -> std::io::Result<Connection> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    // netcode needs a unique client id; time + pid is plenty for a LAN.
    let client_id = now.as_nanos() as u64 ^ ((std::process::id() as u64) << 32);
    let transport = NetcodeClientTransport::new(
        now,
        ClientAuthentication::Unsecure {
            server_addr: server,
            client_id,
            user_data: None,
            protocol_id: proto::NETCODE_PROTOCOL_ID,
        },
        socket,
    )
    .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(Connection {
        client: RenetClient::new(ConnectionConfig::default()),
        transport,
        hello_sent: false,
        replica: proto::Replica::default(),
    })
}

/// Spin up the network thread and return the channel link. The address comes
/// from `BEVYMMO_SERVER` or the bundled `data/server.txt` (see `game.rs`).
pub fn connect(addr: &str) -> std::io::Result<NetLink> {
    let server: SocketAddr = addr
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other(format!("can't resolve {addr}")))?;

    let (to_net_tx, to_net_rx) = channel::<proto::ClientMessage>();
    let (from_net_tx, from_net_rx) = channel::<Incoming>();

    let class = chosen_class();
    let name = std::env::var("BEVYMMO_NAME").unwrap_or_else(|_| "Adventurer".into());

    std::thread::spawn(move || {
        let mut conn: Option<Connection> = None;
        let mut retry_at = Instant::now();
        let mut connected = false;
        let mut last = Instant::now();
        loop {
            let now = Instant::now();
            let dt = now - last;
            last = now;

            if conn.is_none() && now >= retry_at {
                conn = open(server).ok();
                retry_at = now + RECONNECT_DELAY;
            }

            let mut drop_conn = false;
            if let Some(c) = &mut conn {
                c.client.update(dt);
                if c.transport.update(dt, &mut c.client).is_err() || c.client.is_disconnected() {
                    drop_conn = true;
                }

                if c.client.is_connected() && !c.hello_sent {
                    let hello = proto::ClientMessage::Hello { name: name.clone(), class };
                    c.client.send_message(DefaultChannel::ReliableOrdered, proto::encode(&hello));
                    c.hello_sent = true;
                }
                if c.client.is_connected() != connected {
                    connected = c.client.is_connected();
                    if from_net_tx.send(Incoming::Connected(connected)).is_err() {
                        return; // game gone
                    }
                }

                while let Some(bytes) = c.client.receive_message(DefaultChannel::ReliableOrdered) {
                    let Some(msg) = proto::decode::<proto::ServerMessage>(&bytes) else {
                        continue;
                    };
                    let update = match msg {
                        proto::ServerMessage::FullState { version, server_time, state } => {
                            c.replica.full_state(version, server_time, state)
                        }
                        proto::ServerMessage::Diff { version, server_time, diff } => {
                            c.replica.diff(version, server_time, diff)
                        }
                        other => {
                            if from_net_tx.send(Incoming::Msg(other)).is_err() {
                                return;
                            }
                            continue;
                        }
                    };
                    if let Some((from, to)) = update.request {
                        let req = proto::ClientMessage::RequestDiffs { from, to };
                        c.client.send_message(DefaultChannel::ReliableOrdered, proto::encode(&req));
                    }
                    if update.changed {
                        let state = Incoming::State {
                            state: c.replica.state.clone(),
                            server_time: c.replica.server_time,
                        };
                        if from_net_tx.send(state).is_err() {
                            return;
                        }
                    }
                }

                // Outgoing: movement unreliable, everything else reliable.
                while let Ok(msg) = to_net_rx.try_recv() {
                    if !c.client.is_connected() {
                        continue; // dropped while offline
                    }
                    let channel = match msg {
                        proto::ClientMessage::Input(_) => DefaultChannel::Unreliable,
                        _ => DefaultChannel::ReliableOrdered,
                    };
                    c.client.send_message(channel, proto::encode(&msg));
                }

                if c.transport.send_packets(&mut c.client).is_err() {
                    drop_conn = true;
                }
            } else {
                // Not connected: discard anything the game queued.
                while to_net_rx.try_recv().is_ok() {}
            }

            if drop_conn {
                conn = None;
                retry_at = Instant::now() + RECONNECT_DELAY;
                if connected {
                    connected = false;
                    if from_net_tx.send(Incoming::Connected(false)).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    Ok(NetLink {
        to_net: to_net_tx,
        from_net: Arc::new(Mutex::new(from_net_rx)),
    })
}
