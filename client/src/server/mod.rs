//! Client-side networking (Phase 3, legacy Bevy client).
//!
//! `transport` runs renet on a background thread and keeps the replicated
//! world in step with the server's versioned diffs. On the main thread we
//! stream movement at `CLIENT_INPUT_HZ`, send casts as `BeginCast` /
//! `ReleaseCast`, and spawn a low-poly avatar for every *other* player.
//!
//! This plugin is opt-in: it only activates when the `BEVYMMO_SERVER`
//! environment variable is set (e.g. `BEVYMMO_SERVER=127.0.0.1:5555`), so the
//! single-player Elwynn Forest demo keeps running with no server attached.

use std::collections::HashMap;
use std::time::Duration;

use bevy::prelude::*;
use bevy_physics_common as proto;

use crate::character_controller::{CharacterDirection, Player};
use crate::character_model::{spawn_humanoid, HumanStyle};

mod transport;
use transport::{connect, Incoming, NetLink};

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct Net(NetLink);

#[derive(Resource, Default)]
struct NetState {
    local_id: Option<proto::PlayerId>,
    remotes: HashMap<proto::PlayerId, Entity>,
    input_seq: u32,
    /// Cast-time spell in progress: id + seconds until its `ReleaseCast`.
    casting: Option<(u8, f32)>,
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
                app.insert_resource(Net(link))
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

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

/// Sample the local player's intent and stream it to the server at a fixed rate.
fn send_input(
    time: Res<Time>,
    mut throttle: ResMut<InputThrottle>,
    link: Res<Net>,
    mut state: ResMut<NetState>,
    keys: Res<ButtonInput<KeyCode>>,
    player: Query<(&Transform, &CharacterDirection), With<Player>>,
) {
    let Ok((transform, dir)) = player.single() else {
        return;
    };
    let aim = proto::Vec3::new(
        transform.translation.x + dir.forward.x * 20.0,
        transform.translation.y,
        transform.translation.z + dir.forward.z * 20.0,
    );
    let send = |msg| {
        let _ = link.0.to_net.send(msg);
    };

    // Casts (legacy): keys 1–3 cast the first three spells of the starter
    // spellbook (ids 1..=3, resolved with the starter specialization). Instants
    // release now; a cast-time spell sends BeginCast and releases when its
    // time is up.
    let slot = if keys.just_pressed(KeyCode::Digit1) {
        Some(1u8)
    } else if keys.just_pressed(KeyCode::Digit2) {
        Some(2)
    } else if keys.just_pressed(KeyCode::Digit3) {
        Some(3)
    } else {
        None
    };
    let spell = slot.and_then(|id| {
        let design = proto::starter_spells().into_iter().nth(id as usize - 1)?;
        proto::resolve(&design, &proto::Specialization::starter()).ok().map(|s| (id, s))
    });
    if let Some((id, a)) = spell {
        if a.cast_time > 0.0 {
            if state.casting.is_none() {
                send(proto::ClientMessage::BeginCast { spell_id: id });
                state.casting = Some((id, a.cast_time));
            }
        } else {
            send(proto::ClientMessage::ReleaseCast { spell_id: id, aim });
        }
    }
    if let Some((id, left)) = &mut state.casting {
        *left -= time.delta_secs();
        if *left <= 0.0 {
            send(proto::ClientMessage::ReleaseCast { spell_id: *id, aim });
            state.casting = None;
        }
    }

    if !throttle.0.tick(time.delta()).just_finished() {
        return;
    }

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

    // The protocol takes a world-space direction: rotate the camera-local
    // stick by the facing yaw.
    let (sin, cos) = dir.forward.x.atan2(dir.forward.z).sin_cos();
    let world = proto::Vec2::new(mv.x * cos + mv.y * sin, mv.y * cos - mv.x * sin);

    state.input_seq += 1;
    let cmd = proto::InputCommand { seq: state.input_seq, move_dir: world };
    send(proto::ClientMessage::Input(cmd));
}

/// Drain server messages and reconcile remote avatars with the authority.
fn apply_messages(
    mut commands: Commands,
    link: Res<Net>,
    mut state: ResMut<NetState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut avatars: Query<(&RemoteAvatar, &mut Transform)>,
) {
    let messages: Vec<Incoming> = {
        let rx = link.0.from_net.lock().unwrap();
        rx.try_iter().collect()
    };

    for msg in messages {
        match msg {
            Incoming::Connected(up) => {
                if !up {
                    state.local_id = None; // a reconnect is a fresh join
                }
            }
            Incoming::Msg(proto::ServerMessage::Welcome { your_id }) => {
                state.local_id = Some(your_id);
                info!("[net] welcomed as player {your_id}");
            }
            Incoming::State { state: world, .. } => {
                for snap in world.players {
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
            Incoming::Msg(proto::ServerMessage::PlayerLeft { id }) => {
                if let Some(entity) = state.remotes.remove(&id) {
                    commands.entity(entity).despawn();
                }
            }
            Incoming::Msg(proto::ServerMessage::CombatEvent { target, amount, healing, .. }) => {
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
