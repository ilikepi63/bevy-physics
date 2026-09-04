use bevy::prelude::*;
use bevy_rapier3d::prelude::*;

use crate::{
    character_controller::Player, damage::apply_damage, health::Health, hit_box::HitBox,
};

#[derive(Debug, Component)]
pub struct Enemy;

/// Which side an NPC is on. Only [`Faction::Hostile`] NPCs will aggro, chase and
/// attack the player — friendly NPCs are ignored by the combat AI.
#[derive(Debug, Component, Clone, Copy, PartialEq, Eq)]
pub enum Faction {
    Friendly,
    Hostile,
}

/// Per-enemy combat AI state. `aggroed` is sticky: once acquired, the enemy
/// keeps chasing until the player breaks the leash range. `attack_cd` counts
/// down the seconds until the next melee swing is allowed.
#[derive(Debug, Component, Default)]
pub struct AiState {
    pub aggroed: bool,
    pub attack_cd: f32,
}

// --- AI tuning knobs -------------------------------------------------------
/// Player must come within this distance (metres, horizontal) to pull aggro.
const AGGRO_RADIUS: f32 = 15.0;
/// Once aggroed, the enemy gives up if the player gets this far away.
const LEASH_RADIUS: f32 = 30.0;
/// How close the enemy needs to be to land a melee hit.
const ATTACK_RANGE: f32 = 2.5;
/// Damage per melee swing.
const ATTACK_DAMAGE: u32 = 8;
/// Seconds between melee swings.
const ATTACK_INTERVAL: f32 = 1.2;
/// Chase speed (m/s). Deliberately slower than the player (7.0) so they can kite.
const CHASE_SPEED: f32 = 4.0;
/// Vertical offset seating the capsule's feet on the terrain (half height 0.5 +
/// radius 0.4 + a little clearance) — matches the spawn height below.
const GROUND_OFFSET: f32 = 1.2;

pub fn spawner(
    mut commands: Commands,
    enemies: Query<&Enemy>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if enemies.is_empty() {
        for i in 1..=3 {
            let x = -20.0 * i as f32;
            let z = 15.0;
            let y = crate::map::terrain_height(x, z) + GROUND_OFFSET;
            let transform = Transform::from_xyz(x, y, z).looking_at(
                Vec3 { x: 0.0, y, z: 0.0 },
                Vec3::Y,
            );

            let enemy = commands
                .spawn((
                    transform,
                    Health { current: 150, max: 150 },
                    Enemy,
                    Faction::Hostile,
                    AiState::default(),
                    HitBox { radius: 1, height: 1 },
                    RigidBody::KinematicPositionBased,
                    Collider::capsule_y(0.5, 0.4),
                ))
                .id();
            crate::character_model::spawn_humanoid(
                &mut commands,
                &mut meshes,
                &mut materials,
                enemy,
                &crate::character_model::HumanStyle::bandit(),
            );
        }
    }
}

/// Combat AI for hostile NPCs: acquire aggro on the player within [`AGGRO_RADIUS`],
/// chase (facing them) until within [`ATTACK_RANGE`], then swing on cooldown.
/// Aggro releases if the player breaks [`LEASH_RADIUS`].
fn enemy_ai(
    time: Res<Time>,
    mut commands: Commands,
    mut players: Query<(Entity, &Transform, &mut Health), (With<Player>, Without<Enemy>)>,
    mut enemies: Query<(&mut Transform, &Faction, &mut AiState), (With<Enemy>, Without<Player>)>,
) {
    let Ok((player_entity, player_tf, mut player_health)) = players.single_mut() else {
        return;
    };
    let player_pos = player_tf.translation;
    let dt = time.delta_secs();

    for (mut transform, faction, mut ai) in &mut enemies {
        if ai.attack_cd > 0.0 {
            ai.attack_cd = (ai.attack_cd - dt).max(0.0);
        }

        if *faction != Faction::Hostile {
            continue;
        }

        // Horizontal vector to the player (ignore height for range checks).
        let to_player = player_pos - transform.translation;
        let flat = Vec3::new(to_player.x, 0.0, to_player.z);
        let dist = flat.length();

        // Sticky aggro with a leash: acquire inside AGGRO_RADIUS, release only
        // once the player escapes past LEASH_RADIUS.
        if ai.aggroed {
            if dist > LEASH_RADIUS {
                ai.aggroed = false;
            }
        } else if dist <= AGGRO_RADIUS {
            ai.aggroed = true;
        }

        if !ai.aggroed {
            continue;
        }

        // Face the player.
        if flat.length_squared() > 1e-4 {
            let dir = flat.normalize();
            let y = transform.translation.y;
            let look = transform.translation + dir;
            transform.look_at(Vec3::new(look.x, y, look.z), Vec3::Y);
        }

        if dist > ATTACK_RANGE {
            // Chase: step toward the player and reseat on the terrain.
            let dir = flat.normalize_or_zero();
            let mut next = transform.translation + dir * CHASE_SPEED * dt;
            next.y = crate::map::terrain_height(next.x, next.z) + GROUND_OFFSET;
            transform.translation = next;
        } else if ai.attack_cd <= 0.0 {
            // In range and off cooldown: swing.
            apply_damage(&mut commands, player_entity, ATTACK_DAMAGE, &mut player_health);
            ai.attack_cd = ATTACK_INTERVAL;
        }
    }
}

pub struct EnemyPlugin;

impl Plugin for EnemyPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawner)
            .add_systems(Update, enemy_ai);
    }
}
