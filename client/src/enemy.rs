use bevy::prelude::*;
use bevy_rapier3d::prelude::*;

use crate::{
    auras::{Aura, Auras},
    character_controller::Player,
    damage::apply_damage,
    health::Health,
    hit_box::HitBox,
};

#[derive(Debug, Component)]
pub struct Enemy;

/// Marks a big, tanky boss-type enemy (the ogre). Used by the quest tracker to
/// tell "kill a boss" objectives apart from trash mobs.
#[derive(Debug, Component)]
pub struct LargeMonster;

/// Which side an NPC is on. Only [`Faction::Hostile`] NPCs will aggro, chase and
/// attack the player — friendly NPCs are ignored by the combat AI.
#[derive(Debug, Component, Clone, Copy, PartialEq, Eq)]
pub enum Faction {
    Friendly,
    Hostile,
}

/// Per-enemy combat tuning, so bandits and bosses can behave differently.
#[derive(Debug, Component, Clone, Copy)]
pub struct CombatStats {
    /// Player must come within this distance (m, horizontal) to pull aggro.
    pub aggro_radius: f32,
    /// Once aggroed, the enemy gives up if the player gets this far away.
    pub leash_radius: f32,
    /// How close the enemy needs to be to land a melee hit.
    pub attack_range: f32,
    /// Damage per melee swing.
    pub damage: u32,
    /// Seconds between melee swings.
    pub attack_interval: f32,
    /// Chase speed (m/s).
    pub chase_speed: f32,
    /// Vertical offset seating the capsule's feet on the terrain.
    pub ground_offset: f32,
}

impl CombatStats {
    /// A nimble trash mob — the Defias bandits.
    pub fn bandit() -> Self {
        Self {
            aggro_radius: 15.0,
            leash_radius: 30.0,
            attack_range: 2.5,
            damage: 8,
            attack_interval: 1.2,
            chase_speed: 4.0,
            ground_offset: 1.2,
        }
    }

    /// A slow but devastating boss — the ogre. Bigger reach, huge hits.
    pub fn ogre() -> Self {
        Self {
            aggro_radius: 22.0,
            leash_radius: 45.0,
            attack_range: 5.0,
            damage: 25,
            attack_interval: 1.8,
            chase_speed: 3.0,
            ground_offset: 3.0,
        }
    }
}

/// Per-enemy combat AI state. `aggroed` is sticky: once acquired, the enemy
/// keeps chasing until the player breaks the leash range. `attack_cd` counts
/// down the seconds until the next melee swing is allowed.
#[derive(Debug, Component, Default)]
pub struct AiState {
    pub aggroed: bool,
    pub attack_cd: f32,
}

/// Emitted the frame an enemy's health hits zero (before it is despawned), so
/// quests can tally kills and loot can drop. `large` distinguishes bosses from
/// trash; `position` is where the corpse fell.
#[derive(Message)]
pub struct EnemyDied {
    pub large: bool,
    pub position: Vec3,
}

/// Marks an enemy whose death has already been counted, so [`detect_deaths`]
/// doesn't emit [`EnemyDied`] twice before the despawn lands.
#[derive(Component)]
struct DeathCounted;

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
            let stats = CombatStats::bandit();
            let y = crate::map::terrain_height(x, z) + stats.ground_offset;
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
                    stats,
                    crate::auras::Auras::default(),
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

        // Debug hook: spawn the ogre immediately (normally it appears when the
        // bandit quest completes). Handy for eyeballing the boss.
        if std::env::var("BEVYMMO_SPAWN_OGRE").is_ok() {
            spawn_large_monster(&mut commands, &mut meshes, &mut materials, 8.0, -20.0);
        }
    }
}

/// Spawn the ogre boss at `(x, z)`. It reuses the humanoid model, scaled up via
/// an intermediate child node so the physics capsule stays unscaled.
pub fn spawn_large_monster(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    x: f32,
    z: f32,
) {
    const SCALE: f32 = 3.0;
    let stats = CombatStats::ogre();
    let y = crate::map::terrain_height(x, z) + stats.ground_offset;
    let transform = Transform::from_xyz(x, y, z);

    let monster = commands
        .spawn((
            transform,
            Health { current: 900, max: 900 },
            Enemy,
            LargeMonster,
            Faction::Hostile,
            AiState::default(),
            stats,
            crate::auras::Auras::default(),
            HitBox { radius: 3, height: 3 },
            RigidBody::KinematicPositionBased,
            // A chunky capsule sized for the scaled-up body.
            Collider::capsule_y(1.5, 1.2),
        ))
        .id();

    // Scale only the visuals: parts hang off this child, the collider does not.
    let visual = commands
        .spawn((Transform::from_scale(Vec3::splat(SCALE)), ChildOf(monster)))
        .id();
    crate::character_model::spawn_humanoid(
        commands,
        meshes,
        materials,
        visual,
        &crate::character_model::HumanStyle::ogre(),
    );
}

/// Combat AI for hostile NPCs: acquire aggro on the player within
/// `stats.aggro_radius`, chase (facing them) until within `stats.attack_range`,
/// then swing on cooldown. Aggro releases past `stats.leash_radius`.
fn enemy_ai(
    time: Res<Time>,
    mut commands: Commands,
    mut players: Query<(Entity, &Transform, &mut Health, &mut Auras), (With<Player>, Without<Enemy>)>,
    mut enemies: Query<
        (&mut Transform, &Faction, &CombatStats, &mut AiState, Option<&Auras>, Has<LargeMonster>),
        (With<Enemy>, Without<Player>),
    >,
) {
    let Ok((player_entity, player_tf, mut player_health, mut player_auras)) = players.single_mut()
    else {
        return;
    };
    let player_pos = player_tf.translation;
    let dt = time.delta_secs();

    for (mut transform, faction, stats, mut ai, enemy_auras, is_large) in &mut enemies {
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

        // Sticky aggro with a leash.
        if ai.aggroed {
            if dist > stats.leash_radius {
                ai.aggroed = false;
            }
        } else if dist <= stats.aggro_radius {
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

        if dist > stats.attack_range {
            // Chase: step toward the player and reseat on the terrain. Slow/haste
            // auras on the enemy scale its speed.
            let speed = stats.chase_speed * enemy_auras.map(|a| a.speed_multiplier()).unwrap_or(1.0);
            let dir = flat.normalize_or_zero();
            let mut next = transform.translation + dir * speed * dt;
            next.y = crate::map::terrain_height(next.x, next.z) + stats.ground_offset;
            transform.translation = next;
        } else if ai.attack_cd <= 0.0 {
            // In range and off cooldown: swing. The player's vulnerability auras
            // scale the damage taken.
            let dmg = (stats.damage as f32 * player_auras.incoming_damage_multiplier()).round() as u32;
            apply_damage(&mut commands, player_entity, dmg, &mut player_health);
            ai.attack_cd = stats.attack_interval;

            // The ogre's crushing blow hamstrings the player.
            if is_large {
                player_auras.add(Aura::slow("hamstring", "Slow", 0.5, 3.0));
            }
        }
    }
}

/// Detect enemies that have just died and announce it via [`EnemyDied`] before
/// `health_system` despawns them, so quests can count the kill exactly once.
fn detect_deaths(
    mut commands: Commands,
    mut died: MessageWriter<EnemyDied>,
    dying: Query<(Entity, &Transform, &Health, Has<LargeMonster>), (With<Enemy>, Without<DeathCounted>)>,
) {
    for (entity, transform, health, large) in &dying {
        if health.current == 0 {
            died.write(EnemyDied {
                large,
                position: transform.translation,
            });
            commands.entity(entity).try_insert(DeathCounted);
        }
    }
}

pub struct EnemyPlugin;

impl Plugin for EnemyPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<EnemyDied>()
            .add_systems(Startup, spawner)
            // `detect_deaths` must run before `health_system` despawns the corpse.
            .add_systems(
                Update,
                (
                    detect_deaths.before(crate::health::health_system),
                    enemy_ai,
                ),
            );
    }
}
