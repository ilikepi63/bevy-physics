use bevy::input::mouse::MouseMotion;
use bevy::input::mouse::MouseScrollUnit::{Line, Pixel};
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy_rapier3d::prelude::*;
use std::ops::RangeInclusive;

use crate::character_controller::{CharacterDirection, Player};

const LINE_TO_PIXEL_RATIO: f32 = 0.1;

#[derive(Message)]
pub enum CameraEvents {
    Orbit(Vec2),
    Pan(Vec2),
    Zoom(f32),
}

#[derive(Component)]
pub struct OrbitCamera {
    pub x: f32,
    pub y: f32,
    pub direction: Vec3,
    pub pitch_range: RangeInclusive<f32>,
    pub distance: f32,
    pub center: Vec3,
    pub rotate_sensitivity: f32,
    pub pan_sensitivity: f32,
    pub zoom_sensitivity: f32,
    pub rotate_button: MouseButton,
    pub pan_button: MouseButton,
    pub enabled: bool,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        OrbitCamera {
            x: 0.0,
            y: std::f32::consts::FRAC_PI_2,
            direction: Vec3::Y,
            pitch_range: 0.01..=3.13,
            distance: 5.0,
            center: Vec3::ZERO,
            rotate_sensitivity: 1.0,
            pan_sensitivity: 1.0,
            zoom_sensitivity: 0.8,
            rotate_button: MouseButton::Right,
            pan_button: MouseButton::Left,
            enabled: true,
        }
    }
}

impl OrbitCamera {
    pub fn new(dist: f32, center: Vec3) -> OrbitCamera {
        OrbitCamera {
            distance: dist,
            center,
            ..Self::default()
        }
    }
}

pub struct OrbitCameraPlugin;
impl OrbitCameraPlugin {
    pub fn update_transform_system(
        mut query: Query<(&mut OrbitCamera, &Transform), (Changed<OrbitCamera>, With<Camera>)>,
        mut character_direction: Query<&mut CharacterDirection>,
    ) {
        for (mut camera, transform) in query.iter_mut() {
            if camera.enabled {
                let mut character_direction = character_direction.single_mut().unwrap();
                camera.direction = *transform.forward();
                character_direction.forward = Vec3 {
                    x: camera.direction.x,
                    z: camera.direction.z,
                    y: 0.0,
                };
                character_direction.right = Vec3 {
                    x: transform.right().x,
                    z: transform.right().z,
                    y: 0.0,
                };
            }
        }
    }

    pub fn emit_motion_events(
        mut events: MessageWriter<CameraEvents>,
        mut mouse_motion_events: MessageReader<MouseMotion>,
        mouse_button_input: Res<ButtonInput<MouseButton>>,
        mut query: Query<&OrbitCamera>,
    ) {
        let mut delta = Vec2::ZERO;
        for event in mouse_motion_events.read() {
            delta += event.delta;
        }
        for camera in query.iter_mut() {
            if camera.enabled
                && (mouse_button_input.pressed(camera.rotate_button)
                    || mouse_button_input.pressed(camera.pan_button))
            {
                events.write(CameraEvents::Orbit(delta));
            }
        }
    }

    pub fn mouse_motion_system(
        time: Res<Time>,
        mut events: MessageReader<CameraEvents>,
        mut query: Query<(&mut OrbitCamera, &mut Transform, &mut Camera)>,
    ) {
        for (mut camera, _, _) in query.iter_mut() {
            if !camera.enabled {
                continue;
            }
            for event in events.read() {
                if let CameraEvents::Orbit(delta) = event {
                    camera.x -= delta.x * camera.rotate_sensitivity * time.delta_secs();
                    camera.y -= delta.y * camera.rotate_sensitivity * time.delta_secs();
                    camera.y = camera
                        .y
                        .max(*camera.pitch_range.start())
                        .min(*camera.pitch_range.end());
                }
            }
        }
    }

    pub fn emit_zoom_events(
        mut events: MessageWriter<CameraEvents>,
        mut mouse_wheel_events: MessageReader<MouseWheel>,
        mut query: Query<&OrbitCamera>,
    ) {
        let mut total = 0.0;
        for event in mouse_wheel_events.read() {
            total += event.y
                * match event.unit {
                    Line => 1.0,
                    Pixel => LINE_TO_PIXEL_RATIO,
                };
        }
        if total != 0.0 {
            for camera in query.iter_mut() {
                if camera.enabled {
                    events.write(CameraEvents::Zoom(total));
                }
            }
        }
    }

    pub fn zoom_system(
        mut query: Query<&mut OrbitCamera, With<Camera>>,
        mut events: MessageReader<CameraEvents>,
    ) {
        for mut camera in query.iter_mut() {
            for event in events.read() {
                if camera.enabled {
                    if let CameraEvents::Zoom(distance) = event {
                        camera.distance *= camera.zoom_sensitivity.powf(*distance);
                    }
                }
            }
        }
    }
}

/// How far above the player's origin the camera pivots and aims. The player
/// transform sits near the feet, so raising the target to roughly head height
/// gives an over-the-shoulder view aimed slightly above the character.
const TARGET_HEIGHT: f32 = 1.8;

pub fn movement(
    mut query: Query<(&OrbitCamera, &mut Transform), (With<Camera>, Without<Player>)>,
    character_controllers: Query<&Transform, With<Player>>,
) {
    for (camera, mut transform) in query.iter_mut() {
        if camera.enabled {
            let rot = Quat::from_axis_angle(Vec3::Y, camera.x)
                * Quat::from_axis_angle(-Vec3::X, camera.y);
            let center = if let Ok(center) = character_controllers.single() {
                center.translation
            } else {
                camera.center
            } + Vec3::Y * TARGET_HEIGHT;
            transform.translation = (rot * Vec3::Y) * camera.distance + center;
            transform.look_at(center, Vec3::Y);
        }
    }
}

impl Plugin for OrbitCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                Self::emit_motion_events,
                Self::mouse_motion_system,
                Self::emit_zoom_events,
                Self::zoom_system,
                Self::update_transform_system,
                movement,
            ),
        )
        .add_message::<CameraEvents>();
    }
}
