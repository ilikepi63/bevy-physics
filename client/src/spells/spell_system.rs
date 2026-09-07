use std::{cmp::min, time::Duration};

use bevy::prelude::*;

use crate::{
    auras::{apply_aura, Aura, Auras},
    character_controller::Player,
    damage::Damage,
    damage_text::spawn_damage_text_on_entity,
    health::Health,
    lifetime::Lifetime,
    projectile::Projectile,
    utils,
};

use super::{casting::Casting, model::CastSpellFire, CastSpellInit, CastTime};

pub fn spell_init_system(
    mut cast_spell_init_events: MessageReader<CastSpellInit>,
    mut cast_spell_fire_events: MessageWriter<CastSpellFire>,
    mut player_query: Query<Entity, With<Player>>,
    mut commands: Commands,
) {
    for event in &mut cast_spell_init_events.read() {
        match event.cast_time {
            CastTime::Instant => {
                cast_spell_fire_events.write(CastSpellFire {
                    id: event.spell_id.to_string(),
                });
            }
            CastTime::Duration(duration) => {
                let player = player_query.single_mut().unwrap();

                commands.entity(player).insert(Casting {
                    spell_id: event.spell_id.to_string(),
                    current_duration: Duration::ZERO,
                    total_duration: duration,
                });
            }
        }
    }
}

pub fn spell_system(
    mut cast_spell_fire_events: MessageReader<CastSpellFire>,
    character_query: Query<&Transform, With<Player>>,
    camera_query: Query<&Transform, (With<Camera3d>, Without<Player>)>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,

    // This is a big query right now
    mut other_entities: Query<
        (
            Entity,
            &Transform,
            &mut Health,
            Option<&mut Auras>,
        ),
        (With<Health>, Without<Player>),
    >,
) {
    for event in &mut cast_spell_fire_events.read() {
        match event.id.as_str() {
            "s" => {
                let character = character_query.single().unwrap();
                // Fire toward where the camera is aiming (includes pitch), so the
                // projectile follows the crosshair rather than the flat facing.
                let aim = camera_query
                    .single()
                    .map(|cam| *cam.forward())
                    .unwrap_or_else(|_| *character.forward());
                cast_spell(character, aim, &mut commands, &mut meshes, &mut materials)
            }
            "a" => {
                let character = character_query.single().unwrap();
                basic_attack(character, &mut commands, &mut other_entities)
            }
            _ => {}
        }
    }
}

fn cast_spell(
    character: &Transform,
    aim: Vec3,
    commands: &mut Commands,
    meshes: &mut ResMut<Assets<Mesh>>,
    materials: &mut ResMut<Assets<StandardMaterial>>,
) {
    // Aim toward the camera target; fall back to the character's facing if the
    // aim vector is degenerate.
    let direction = aim.normalize_or(*character.forward());

    // Spawn from roughly chest height so the shot originates near the crosshair
    // rather than at the feet.
    let spawn = character.translation + Vec3::Y * 1.2;

    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(0.2).mesh().ico(18).unwrap())),
        MeshMaterial3d(materials.add(Color::srgb(0.0, 0.0, 0.0))),
        Transform::from_translation(spawn),
        Lifetime {
            timer: Timer::from_seconds(1.0, TimerMode::Once),
        },
        Name::new("Bullet"),
        Damage { amount: 10 },
        Projectile {
            despawn_after_hit: true,
            speed: 1.0,
            direction,
        },
    ));
}

fn basic_attack(
    player: &Transform,
    commands: &mut Commands,
    other_entities: &mut Query<
        (
            Entity,
            &Transform,
            &mut Health,
            Option<&mut Auras>,
        ),
        (With<Health>, Without<Player>),
    >,
) {
    let player = player.translation;

    for (entity, transform, mut health, mut auras) in other_entities.iter_mut() {
        let distance = ((utils::safe_minus(transform.translation.z, player.z)).powi(2)
            + (utils::safe_minus(transform.translation.x, player.x)).powi(2))
        .sqrt();

        if distance < 2.0 {
            // Vulnerability debuffs make the strike land harder.
            let mult = auras
                .as_ref()
                .map(|a| a.incoming_damage_multiplier())
                .unwrap_or(1.0);
            let amount = (10.0 * mult).round() as u32;

            spawn_damage_text_on_entity(commands, entity, amount);

            health.current = health.current - min(amount, health.current);

            // Rend (DoT) + Sunder (vulnerability) debuffs.
            apply_aura(commands, entity, Aura::dot("rend", "Rend", 3.0, 5.0), &mut auras);
            apply_aura(
                commands,
                entity,
                Aura::vulnerability("sunder", "Sunder", 1.5, 8.0),
                &mut auras,
            );
        }
    }
}
