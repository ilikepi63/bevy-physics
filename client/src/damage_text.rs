use bevy::prelude::*;

use crate::{
    health_bars::{
        convert_ndc_to_percentage_values, get_sceen_transform_and_visibility, PrimaryCamera,
    },
    orbit_camera::OrbitCamera,
};

pub fn spawn_damage_text_on_entity(commands: &mut Commands, entity: Entity, value: u32) {
    // `try_insert` so a lethal hit that despawns the target this same frame
    // doesn't panic when this command's buffer is applied.
    commands.entity(entity).try_insert(AppliedDamage { value });
}

#[derive(Component)]
pub struct AppliedDamage {
    pub value: u32,
}

#[derive(Component)]
pub struct DamageTextAttach {
    pub(crate) attached_to: Entity,
}

// just to keep track so we dont spawn the same thing twice
#[derive(Component)]
pub struct DamageText {
    pub value: u32,
}

#[derive(Bundle)]
pub struct DamageTextBundle {
    pub amount: DamageText,
    pub(crate) damage: DamageTextAttach,
    pub(crate) text: Text,
    pub(crate) text_font: TextFont,
    pub(crate) text_color: TextColor,
    pub(crate) style: Node,
    pub(crate) visibility: Visibility,
}

pub struct DamageTextPlugin;

impl Plugin for DamageTextPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                spawn_damage_text_children,
                update_damage_text,
                lifetime_despawn,
            ),
        );
    }
}

fn update_damage_text(
    mut healthbars: Query<
        (
            Entity,
            &mut Text,
            &mut Node,
            &DamageTextAttach,
            &mut Visibility,
            &DamageTextLifetime,
            &DamageText,
        ),
    >,
    asset_server: Res<AssetServer>,
    entites: Query<&Transform>,
    camera_q: Query<(&Camera, &GlobalTransform), With<PrimaryCamera>>,
    orbit_camera: Query<&OrbitCamera>,
) {
    for (_hb_entity, mut hb_text, mut hb_style, hb_attach, mut hb_visibility, lifetime, text) in
        healthbars.iter_mut()
    {
        if let Ok(e_transform) = entites.get(hb_attach.attached_to) {
            let (x, y) = get_sceen_transform_and_visibility(&camera_q, e_transform, &orbit_camera);

            *hb_visibility = Visibility::Visible;

            let (x, y) = (
                convert_ndc_to_percentage_values(x),
                convert_ndc_to_percentage_values(y),
            );

            let remaining_ms = lifetime.timer.elapsed().as_millis();

            if remaining_ms > 2000 {
                hb_style.top = Val::Percent(100.0 - y);
            } else {
                let remaining_ms_in_f32 = remaining_ms as f32 / 2000.0;
                hb_style.top = Val::Percent((100.0 - y) - (5.0 * remaining_ms_in_f32));
            }
            hb_style.left = Val::Percent(x);

            let current = text.value;
            *hb_text = Text::new(format!("{current}"));
        }
    }
}

fn spawn_damage_text_children(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    entities: Query<(Entity, &AppliedDamage, &Transform), Added<AppliedDamage>>,
    camera_q: Query<(&Camera, &GlobalTransform), With<PrimaryCamera>>,
    orbit_camera: Query<&OrbitCamera>,
) {
    for (entity, health, transform) in entities.iter() {
        let current = health.value;
        let bartrans = get_sceen_transform_and_visibility(&camera_q, transform, &orbit_camera);

        commands
            .spawn(
                DamageTextBundle {
                    amount: DamageText {
                        value: health.value,
                    },
                    damage: DamageTextAttach {
                        attached_to: entity,
                    },
                    text: Text::new(format!("{current}")),
                    text_font: TextFont {
                        font: asset_server.load("Rosela.ttf").into(),
                        font_size: FontSize::Px(100.0),
                        ..default()
                    },
                    text_color: TextColor(Color::srgb(1.0, 1.0, 1.0)),
                    style: Node {
                        position_type: PositionType::Absolute,
                        left: Val::Percent(convert_ndc_to_percentage_values(bartrans.0)),
                        top: Val::Percent(convert_ndc_to_percentage_values(100.0 - bartrans.1)),
                        ..Default::default()
                    },
                    visibility: Visibility::Visible,
                },
            )
            .insert(DamageTextLifetime {
                timer: Timer::from_seconds(2.0, TimerMode::Once),
            });

        // The target may have died (and been despawned) since the damage was
        // applied — `try_remove` tolerates that instead of panicking.
        commands.entity(entity).try_remove::<AppliedDamage>();
    }
}

#[derive(Reflect, Component, Default)]
#[reflect(Component)]
pub struct DamageTextLifetime {
    pub timer: Timer,
}

fn lifetime_despawn(
    mut commands: Commands,
    mut entities: Query<(Entity, &mut DamageTextLifetime)>,
    time: Res<Time>,
) {
    for (entity, mut lifetime) in &mut entities {
        lifetime.timer.tick(time.delta());
        if lifetime.timer.just_finished() {
            commands.entity(entity).despawn();
        }
    }
}
