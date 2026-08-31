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
            let transform = Transform::from_xyz(-20.0 * i as f32, 1.5, 15.0).looking_at(
                Vec3 { x: 0.0, y: 1.0, z: 0.0 },
                Vec3::Y,
            );

            commands.spawn((
                Mesh3d(meshes.add(Capsule3d::new(0.4, 1.0))),
                MeshMaterial3d(materials.add(Color::srgb(1.0, 0.0, 0.0))),
                transform,
                Health { current: 150, max: 150 },
                Enemy,
                HitBox { radius: 1, height: 1 },
                RigidBody::KinematicPositionBased,
                Collider::capsule_y(0.5, 0.4),
            ));
        }
    }
}

pub struct EnemyPlugin;

impl Plugin for EnemyPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawner);
    }
}
