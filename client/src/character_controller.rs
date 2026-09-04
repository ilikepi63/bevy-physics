use bevy::prelude::*;
use bevy_rapier3d::prelude::*;

use crate::{
    controller::CharacterControllerBundle,
    health::Health,
    health_bars::PrimaryCamera,
    orbit_camera::{self},
};

#[derive(Debug, Component)]
pub struct Player;

#[derive(Debug, Component)]
pub struct CharacterDirection {
    pub forward: Vec3,
    pub right: Vec3,
}

#[derive(Component)]
pub struct CharacterTranslation(pub Vec3);

pub fn create_character_controller(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    _asset_server: Res<AssetServer>,
) {
    let transform = Transform::from_xyz(-2.0, 1.5, 5.0).looking_at(
        Vec3 { x: 0.0, y: 3.0, z: 0.0 },
        Vec3::Y,
    );

    let camera_transform = transform.looking_at(
        Vec3 { x: 0.0, y: 1.0, z: 0.0 },
        Vec3::Y,
    );

    let result = camera_transform.translation - (camera_transform.forward().normalize() * 20.0);

    // Drop the player in just above the ground at the centre of the world.
    let spawn_y = crate::map::terrain_height(0.0, 0.0) + 3.0;
    let transform = Transform::from_xyz(0.0, spawn_y, 0.0);
    let character_translation = CharacterTranslation(transform.translation);

    // The capsule collider still drives the physics; the visible body is a
    // low-poly WoW-style human parented to it (see `character_model`).
    let player = commands
        .spawn((
            transform,
            Health { current: 100, max: 100 },
            Player {},
            CharacterControllerBundle::new(Collider::capsule_y(0.5, 0.4), Vec3::NEG_Y * 9.81 * 2.0)
                .with_movement(100.0, 0.92, 7.0, (30.0_f32).to_radians()),
            CharacterDirection {
                forward: Vec3 { x: 1.0, y: 0.0, z: 0.0 },
                right: Vec3 { x: 1.0, y: 0.0, z: 0.0 },
            },
            character_translation,
        ))
        .id();
    crate::character_model::spawn_humanoid(
        &mut commands,
        &mut meshes,
        &mut materials,
        player,
        &crate::character_model::HumanStyle::stormwind(),
    );

    commands
        .spawn((
            Camera3d::default(),
            Transform::from_translation(result),
            AmbientLight {
                color: Color::WHITE,
                brightness: 200.0,
                ..default()
            },
        ))
        .insert(orbit_camera::OrbitCamera {
            center: transform.translation,
            ..Default::default()
        })
        .insert(PrimaryCamera);
}

pub fn update_character_transform(
    mut character_direction: Query<(&mut Transform, &CharacterDirection)>,
) {
    for (mut transform, direction) in character_direction.iter_mut() {
        transform.look_to(direction.forward, Vec3::Y);
    }
}
