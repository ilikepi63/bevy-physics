use bevy::prelude::*;
use bevy_rapier3d::prelude::*;

use crate::Floor;

pub fn setup_map(
    mut commands: Commands,
    _asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // A large flat ground plane, both visible and collidable, so physics bodies
    // have something to rest on. (The original glTF map is skipped because the
    // scene-spawning API changed significantly in this Bevy version; a flat
    // ground keeps the prototype runnable.)
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(1000.0, 0.2, 1000.0))),
        MeshMaterial3d(materials.add(Color::srgb(0.3, 0.5, 0.3))),
        Collider::cuboid(500.0, 0.1, 500.0),
        RigidBody::Fixed,
        Transform::from_xyz(0.0, 0.0, 0.0),
        Floor {},
    ));
}

pub struct MapPlugin;

impl Plugin for MapPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_map);
    }
}
