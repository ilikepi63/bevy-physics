//! Client-side networking (Phase 3).
//!
//! A background thread owns the UDP socket and shuttles messages to/from the
//! Bevy world over channels. On the main thread we stream the local player's
//! input up at `CLIENT_INPUT_HZ` and apply authoritative snapshots down,
//! spawning a low-poly avatar for every *other* connected player.
//!
//! This plugin is opt-in: it only activates when the `BEVYMMO_SERVER`
//! environment variable is set (e.g. `BEVYMMO_SERVER=127.0.0.1:5555`), so the
//! single-player Elwynn Forest demo keeps running with no server attached.

use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::prelude::*;
use bevy_physics_common as proto;

use crate::character_controller::{CharacterDirection, Player};
use crate::character_model::{spawn_humanoid, HumanStyle};

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct NetLink {
    to_net: Sender<proto::ClientMessage>,
    from_net: Arc<Mutex<Receiver<proto::ServerMessage>>>,
}

#[derive(Resource, Default)]
struct NetState {
    local_id: Option<proto::PlayerId>,
    remotes: HashMap<proto::PlayerId, Entity>,
    input_seq: u32,
}

#[derive(Resource)]
struct InputThrottle(Timer);

/// Marks an avatar that mirrors another player's authoritative state.
#[derive(Component)]
struct RemoteAvatar(proto::PlayerId);

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

pub struct NetworkClientPlugin;

impl Plugin for NetworkClientPlugin {
    fn build(&self, app: &mut App) {
        let Ok(addr) = std::env::var("BEVYMMO_SERVER") else {
            info!("[net] BEVYMMO_SERVER not set — running offline (single-player)");
            return;
        };

        match connect(&addr) {
            Ok(link) => {
                info!("[net] connecting to {addr}");
                app.insert_resource(link)
                    .init_resource::<NetState>()
                    .insert_resource(InputThrottle(Timer::new(
                        Duration::from_secs_f32(1.0 / proto::CLIENT_INPUT_HZ as f32),
                        TimerMode::Repeating,
                    )))
                    .add_systems(Update, (send_input, apply_messages));
            }
            Err(e) => error!("[net] failed to connect to {addr}: {e}"),
        }
    }
}

/// Spin up the socket thread and return the channel link. The client's chosen
/// class defaults to Mage but can be overridden with `BEVYMMO_CLASS`.
fn connect(addr: &str) -> std::io::Result<NetLink> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(addr)?;
    socket.set_nonblocking(true)?;

    let (to_net_tx, to_net_rx) = channel::<proto::ClientMessage>();
    let (from_net_tx, from_net_rx) = channel::<proto::ServerMessage>();

    // Say hello immediately.
    let class = match std::env::var("BEVYMMO_CLASS").as_deref() {
        Ok("warrior") => proto::Class::Warrior,
        Ok("priest") => proto::Class::Priest,
        _ => proto::Class::Mage,
    };
    let name = std::env::var("BEVYMMO_NAME").unwrap_or_else(|_| "Adventurer".into());
    socket
        .send(&proto::encode(&proto::ClientMessage::Hello {
            name,
            class,
        }))
        .ok();

    std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        loop {
            // Inbound: socket -> world.
            loop {
                match socket.recv(&mut buf) {
                    Ok(n) => {
                        if let Some(msg) = proto::decode::<proto::ServerMessage>(&buf[..n]) {
                            if from_net_tx.send(msg).is_err() {
                                return; // world dropped the receiver — shut down
                            }
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            // Outbound: world -> socket.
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

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

/// Sample the local player's intent and stream it to the server at a fixed rate.
fn send_input(
    time: Res<Time>,
    mut throttle: ResMut<InputThrottle>,
    link: Res<NetLink>,
    mut state: ResMut<NetState>,
    keys: Res<ButtonInput<KeyCode>>,
    player: Query<(&Transform, &CharacterDirection), With<Player>>,
) {
    if !throttle.0.tick(time.delta()).just_finished() {
        return;
    }
    let Ok((transform, dir)) = player.single() else {
        return;
    };

    // WASD in the camera's local frame: y = forward, x = strafe.
    let mut mv = proto::Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) {
        mv.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) {
        mv.y -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) {
        mv.x += 1.0;
    }
    if keys.pressed(KeyCode::KeyA) {
        mv.x -= 1.0;
    }

    let yaw = dir.forward.x.atan2(dir.forward.z);
    // Legacy Bevy client (superseded by fyrox-client): map the number keys to
    // spell ids directly, since the protocol now casts by spell, not slot.
    let ability_id = if keys.just_pressed(KeyCode::Digit1) {
        Some(proto::Ability::FIREBALL.id)
    } else if keys.just_pressed(KeyCode::Digit2) {
        Some(proto::Ability::FROST_NOVA.id)
    } else if keys.just_pressed(KeyCode::Digit3) {
        Some(proto::Ability::HEAL.id)
    } else {
        None
    };

    state.input_seq += 1;
    let cmd = proto::InputCommand {
        seq: state.input_seq,
        move_dir: mv,
        yaw,
        buttons: proto::Buttons::default(),
        ability_id,
        aim_point: Some(proto::Vec3::new(
            transform.translation.x + dir.forward.x * 20.0,
            transform.translation.y,
            transform.translation.z + dir.forward.z * 20.0,
        )),
    };
    let _ = link.to_net.send(proto::ClientMessage::Input(cmd));
}

/// Drain server messages and reconcile remote avatars with the authority.
fn apply_messages(
    mut commands: Commands,
    link: Res<NetLink>,
    mut state: ResMut<NetState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut avatars: Query<(&RemoteAvatar, &mut Transform)>,
) {
    let messages: Vec<proto::ServerMessage> = {
        let rx = link.from_net.lock().unwrap();
        rx.try_iter().collect()
    };

    for msg in messages {
        match msg {
            proto::ServerMessage::Welcome { your_id, .. } => {
                state.local_id = Some(your_id);
                info!("[net] welcomed as player {your_id}");
            }
            proto::ServerMessage::Snapshot { players, .. } => {
                for snap in players {
                    if Some(snap.id) == state.local_id {
                        continue; // don't puppet our own locally-controlled body
                    }
                    let pos = Vec3::new(snap.position.x, snap.position.y, snap.position.z);
                    if let Some(&entity) = state.remotes.get(&snap.id) {
                        if let Ok((_, mut tf)) = avatars.get_mut(entity) {
                            tf.translation = pos;
                            tf.rotation = Quat::from_rotation_y(snap.yaw);
                        }
                    } else {
                        let entity = commands
                            .spawn((
                                Transform::from_translation(pos),
                                Visibility::default(),
                                RemoteAvatar(snap.id),
                            ))
                            .id();
                        spawn_humanoid(
                            &mut commands,
                            &mut meshes,
                            &mut materials,
                            entity,
                            &HumanStyle::bandit(),
                        );
                        state.remotes.insert(snap.id, entity);
                        info!("[net] spawned avatar for player {}", snap.id);
                    }
                }
            }
            proto::ServerMessage::PlayerLeft { id } => {
                if let Some(entity) = state.remotes.remove(&id) {
                    commands.entity(entity).despawn();
                }
            }
            proto::ServerMessage::CombatEvent { target, amount, healing, .. } => {
                debug!(
                    "[net] combat: {} {} to player {target}",
                    if healing { "heal" } else { "damage" },
                    amount
                );
            }
            _ => {}
        }
    }
}
