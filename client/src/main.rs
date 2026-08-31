#![allow(clippy::type_complexity)]

use std::time::Duration;

use auras::AurasPlugin;
use bevy::app::{Startup, Update};
use bevy::prelude::{
    default, App, ButtonInput, Color, Commands, Component, DirectionalLight, KeyCode, MessageWriter,
    MouseButton, Query, Res, Resource, Transform, Vec3, With,
};
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow, Window};
use bevy::DefaultPlugins;
use bevy_rapier3d::prelude::*;
use character_controller::{create_character_controller, update_character_transform};
use damage_text::DamageTextPlugin;
use enemy::EnemyPlugin;
use fps_measure::{setup_fps_counter, fps_text_update_system};
use health::health_system;
use health_bars::HealthBarPlugin;
use lifetime::LifetimePlugin;
use map::setup_map;
use projectile::ProjectilePlugin;
use spells::{CastSpellInit, SpellsPlugin};
use ui::UIPlugin;
use bevy::diagnostic::FrameTimeDiagnosticsPlugin;

pub mod character_controller;
mod aoe;
mod auras;
mod controller;
mod damage;
mod damage_text;
pub mod enemy;
mod health;
pub mod health_bars;
pub mod hit_box;
mod lifetime;
mod map;
pub mod orbit_camera;
mod particles;
pub mod projectile;
mod spells;
mod ui;
pub mod utils;
mod server;
mod fps_measure;

pub const PLAYER: u16 = 0b1;
pub const STATIC_GEOMETRY: u16 = 0b10;

#[derive(Resource)]
pub struct MovementResource {
    pub speed: f32,
}

impl Default for MovementResource {
    fn default() -> Self {
        Self { speed: 7.0 }
    }
}

#[derive(Component)]
struct Despawnable {}

#[derive(Component)]
pub struct Floor {}

fn main() {
    App::new()
        .init_resource::<InputState>()
        .init_resource::<MovementResource>()
        .add_plugins((
            DefaultPlugins,
            RapierPhysicsPlugin::<NoUserData>::default(),
            controller::CharacterControllerPlugin,
            FrameTimeDiagnosticsPlugin::default(),
            orbit_camera::OrbitCameraPlugin,
            EnemyPlugin,
            LifetimePlugin,
            HealthBarPlugin,
            ProjectilePlugin,
            DamageTextPlugin,
            AurasPlugin,
            UIPlugin,
            SpellsPlugin,
            aoe::AoeTargetingPlugin,
        ))
        .add_systems(
            Startup,
            (setup_map, setup_graphics, create_character_controller, setup_fps_counter),
        )
        .add_systems(
            Update,
            (
                cursor_grab,
                on_mouse_shoot,
                health_system,
                basic_attack,
                update_character_transform,
                fps_text_update_system
            ),
        )
        .run();
}

fn setup_graphics(mut commands: Commands) {
    // A directional light so the scene is lit. Ambient light is now a per-camera
    // component (attached where the camera is spawned).
    commands.spawn((
        DirectionalLight {
            illuminance: 10_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

#[derive(Resource, Default)]
struct InputState {}

fn cursor_grab(
    buttons: Res<ButtonInput<MouseButton>>,
    mut primary_window: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if let Ok(mut cursor_options) = primary_window.single_mut() {
        if buttons.just_pressed(MouseButton::Right) {
            cursor_options.grab_mode = CursorGrabMode::Confined;
            cursor_options.visible = false;
        }

        if buttons.just_released(MouseButton::Right) {
            cursor_options.grab_mode = CursorGrabMode::None;
            cursor_options.visible = true;
        }
    }
}

fn on_mouse_shoot(
    buttons: Res<ButtonInput<KeyCode>>,
    mut spell_writer: MessageWriter<spells::CastSpellInit>,
) {
    if buttons.just_pressed(KeyCode::KeyQ) {
        spell_writer.write(CastSpellInit {
            spell_id: "s".to_string(),
            cast_time: spells::CastTime::Duration(Duration::from_secs(2)),
            damage: 10,
            apply_auras: vec![],
        });
    }
}

fn basic_attack(
    buttons: Res<ButtonInput<KeyCode>>,
    mut spell_writer: MessageWriter<spells::CastSpellInit>,
) {
    if buttons.just_pressed(KeyCode::KeyR) {
        spell_writer.write(CastSpellInit {
            spell_id: "a".to_string(),
            cast_time: spells::CastTime::Instant,
            damage: 10,
            apply_auras: vec![],
        });
    }
}
