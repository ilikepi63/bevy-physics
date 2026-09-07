use crate::{
    auras::Auras, damage::Damage, damage_text::spawn_damage_text_on_entity, health::Health,
    hit_box::HitBox, utils::safe_minus,
};
use bevy::prelude::*;
use std::cmp::min;

#[derive(Component)]
pub struct Projectile {
    pub despawn_after_hit: bool,
    pub direction: Vec3,
    pub speed: f32,
}

pub fn projectile_system(
    mut commands: Commands,
    mut hitboxes: Query<(Entity, &Transform, &HitBox, &mut Health, Option<&Auras>)>,
    projectiles: Query<(Entity, &Transform, &Projectile, &Damage)>,
) {
    for (entity, transform, hitbox, mut health, auras) in hitboxes.iter_mut() {
        // Vulnerability auras on the target scale incoming projectile damage.
        let mult = auras.map(|a| a.incoming_damage_multiplier()).unwrap_or(1.0);
        for (projectile_entity, projectile_transform, projectile, damage) in projectiles.iter() {
            // calculate that a projectile is in the range
            // let  = transform.translation.z - projectile_transform.translation.z;
            let (hitbox_translation, projectile_translation) =
                (transform.translation, projectile_transform.translation);

            //TODO: height

            let distance = ((safe_minus(projectile_translation.z, hitbox_translation.z)).powi(2)
                + (safe_minus(projectile_translation.x, hitbox_translation.x)).powi(2))
            .sqrt();

            if distance < hitbox.radius as f32 {
                let dmg = (damage.amount as f32 * mult).round() as u32;
                spawn_damage_text_on_entity(&mut commands, entity, dmg);

                health.current = health.current - min(dmg, health.current);

                if projectile.despawn_after_hit {
                    commands.entity(projectile_entity).despawn();
                }
            }
        }
    }
}

pub fn projectile_movement_system(mut projectiles: Query<(&mut Transform, &Projectile)>) {
    for (mut transform, projectile) in projectiles.iter_mut() {
        transform.translation = transform.translation + projectile.direction * projectile.speed;
    }
}

pub struct ProjectilePlugin;

impl Plugin for ProjectilePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (projectile_system, projectile_movement_system));
    }
}
