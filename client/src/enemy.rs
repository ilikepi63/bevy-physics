use bevy::prelude::*;
use bevy_rapier3d::prelude::*;

use crate::{health::Health, hit_box::HitBox};

#[derive(Debug, Component)]
pub struct Enemy;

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
            let y = crate::map::terrain_height(x, z) + 1.2;
            let transform = Transform::from_xyz(x, y, z).looking_at(
                Vec3 { x: 0.0, y, z: 0.0 },
                Vec3::Y,
            );

            let enemy = commands
                .spawn((
                    transform,
                    Health { current: 150, max: 150 },
                    Enemy,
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

pub struct EnemyPlugin;

impl Plugin for EnemyPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawner);
    }
}
