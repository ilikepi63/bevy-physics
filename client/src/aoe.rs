use bevy::{picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings}, prelude::*, window::PrimaryWindow};

use crate::{character_controller::Player, health_bars::PrimaryCamera, lifetime::Lifetime, damage::Damage, projectile::Projectile};

pub trait GroundCastSpell {
    fn add_ground_target(&self, target: Vec3);
}

#[derive(Message)]
pub struct RayCastEvent {
    pub point: Vec3,
}

#[derive(Component)]
pub struct Targeting {
    position: Vec3,
}

#[derive(Message)]
pub struct GroundTargetInitEvent {
    spell: Box<dyn GroundCastSpell + Send + Sync>,
}

#[derive(Component)]
pub struct Pointer;

pub fn ground_targeting_system(
    mut events: MessageReader<GroundTargetInitEvent>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut player: Query<Entity, With<Player>>,
) {
    for event in events.read() {
        commands.entity(player.single().unwrap()).insert(Targeting {
            position: Vec3::ZERO,
        });
    }
}

pub fn targeting_system(
    mut raycast: MeshRayCast,
    windows: Query<&Window, With<PrimaryWindow>>,
    camera_q: Query<(&Camera, &GlobalTransform), With<PrimaryCamera>>,
    mut gizmos: Gizmos,
    mut targeting: Query<&mut Targeting>,
    player: Query<&Transform, With<Player>>,
) {
    let Ok(mut targeting) = targeting.single_mut() else {
        return;
    };
    let Ok(window) = windows.single() else {
        return;
    };
    let Ok((camera, camera_transform)) = camera_q.single() else {
        return;
    };
    let Some(cursor_position) = window.cursor_position() else {
        return;
    };
    let Ok(cursor_ray) = camera.viewport_to_world(camera_transform, cursor_position) else {
        return;
    };

    let hits = raycast.cast_ray(cursor_ray, &MeshRayCastSettings::default());
    if let Some((_entity, hit)) = hits.first() {
        targeting.position = hit.point;
        let player = player.single().unwrap().translation;
        gizmos.circle(hit.point, 1.0, Color::srgb(0.0, 1.0, 0.0));
        gizmos.line(player, hit.point, Color::srgb(0.0, 1.0, 0.0));
    }
}

pub fn targeting_click_system(
    targeting: Query<&Targeting>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut player: Query<(Entity, &Transform), With<Player>>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if let Ok(targeting) = targeting.single() {
        if let Ok((player, character_transform)) = player.single_mut() {
            if buttons.just_pressed(MouseButton::Left) {
                commands
                    .spawn((
                        Mesh3d(meshes.add(Sphere::new(0.2).mesh().ico(18).unwrap())),
                        MeshMaterial3d(materials.add(Color::srgb(1.0, 1.0, 1.0))),
                        Transform::from_translation(character_transform.translation),
                        Lifetime {
                            timer: Timer::from_seconds(30.0, TimerMode::Once),
                        },
                        Name::new("Bullet"),
                        Damage { amount: 10 },
                        Projectile {
                            despawn_after_hit: true,
                            speed: 0.5,
                            direction: (targeting.position - character_transform.translation).normalize() * 3.0,
                        },
                    ));
                commands.entity(player).remove::<Targeting>();
            }
        }
    }
}

struct GroundTargetSpell;

impl GroundCastSpell for GroundTargetSpell {
    fn add_ground_target(&self, target: Vec3) {}
}

pub fn target_init_system(
    keyboard_input: Res<ButtonInput<KeyCode>>,
    mut writer: MessageWriter<GroundTargetInitEvent>,
) {
    if keyboard_input.just_pressed(KeyCode::KeyF) {
        writer.write(GroundTargetInitEvent {
            spell: Box::new(GroundTargetSpell {}),
        });
    }
}

pub struct AoeTargetingPlugin;

impl Plugin for AoeTargetingPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<GroundTargetInitEvent>().add_systems(
            Update,
            (
                ground_targeting_system,
                target_init_system,
                targeting_system,
                targeting_click_system,
            ),
        );
    }
}
