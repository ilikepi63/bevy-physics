use bevy::prelude::*;

use crate::{health::Health, orbit_camera::OrbitCamera};

impl HealthTrait for Health {
    fn current(&self) -> u32 {
        self.current
    }

    fn max(&self) -> u32 {
        self.max
    }
}

#[derive(Component)]
pub struct PrimaryCamera;

pub trait HealthTrait {
    fn current(&self) -> u32;
    fn max(&self) -> u32;
}

#[derive(Component)]
pub struct HealthBarAttach {
    pub(crate) attached_to: Entity,
}

// just to keep track so we dont spawn the same thing twice
#[derive(Component)]
pub struct HealthBar {
    pub offset: Vec2,
    pub size: f32,
    pub color: Color,
}
impl Default for HealthBar {
    fn default() -> Self {
        Self {
            offset: Vec2::new(0.0, 0.0),
            size: 10.,
            color: Color::srgb(1.0, 1.0, 1.0),
        }
    }
}

#[derive(Bundle)]
pub struct HealthBarBundle {
    pub(crate) healthbar: HealthBarAttach,
    pub(crate) text: Text,
    pub(crate) text_font: TextFont,
    pub(crate) text_color: TextColor,
    pub(crate) style: Node,
    pub(crate) visibility: Visibility,
}

pub struct HealthBarPlugin;

impl Plugin for HealthBarPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                add_healthbars_to_entites_with_health,
                spawn_health_bar_children,
                update_healthbars,
                despawn_unattached_healthbars,
            ),
        );
    }
}

fn add_healthbars_to_entites_with_health(
    mut commands: Commands,
    entities: Query<Entity, (With<Health>, Without<HealthBar>)>,
) {
    for entity in entities.iter() {
        if let Ok(mut ec) = commands.get_entity(entity) {
            ec.insert(HealthBar::default());
        }
    }
}

fn despawn_unattached_healthbars(
    mut commands: Commands,
    healthbars: Query<(Entity, &HealthBarAttach), Without<HealthBar>>,
    entites: Query<(&Health, &Transform), With<HealthBar>>,
) {
    for (hb_entity, attach) in healthbars.iter() {
        // despawn the healthbar
        if entites.get(attach.attached_to).is_err() {
            if let Ok(mut ec) = commands.get_entity(hb_entity) {
                ec.despawn()
            }
        }
    }
}

fn update_healthbars(
    mut healthbars: Query<
        (
            Entity,
            &mut Text,
            &mut Node,
            &mut Transform,
            &HealthBarAttach,
            &mut Visibility,
        ),
        Without<HealthBar>,
    >,
    asset_server: Res<AssetServer>,
    entites: Query<(&Health, &Transform, &HealthBar)>,
    camera_q: Query<(&Camera, &GlobalTransform), With<PrimaryCamera>>,
    orbit_camera: Query<&OrbitCamera>,
) {
    for (_hb_entity, mut hb_text, mut hb_style, _hb_transform, hb_attach, mut hb_visibility) in
        healthbars.iter_mut()
    {
        if let Ok((e_health, e_transform, e_bar)) = entites.get(hb_attach.attached_to) {
            let (x, y) = get_sceen_transform_and_visibility(&camera_q, e_transform, &orbit_camera);
            // *hb_transform = bartrans;
            *hb_visibility = Visibility::Visible;

            let (x, y) = (
                convert_ndc_to_percentage_values(x),
                convert_ndc_to_percentage_values(y),
            );

            hb_style.left = Val::Percent(x - 1.0);
            hb_style.top = Val::Percent(100.0 - y - 6.0);

            let current = e_health.current();
            let max = e_health.max();

            *hb_text = Text::new(format!("{current}/{max}"));
        }
    }
}

fn spawn_health_bar_children(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    entities: Query<(Entity, &Health, &Transform, &HealthBar), Added<HealthBar>>,
    camera_q: Query<(&Camera, &GlobalTransform), With<PrimaryCamera>>,
    orbit_camera: Query<&OrbitCamera>,
) {
    for (entity, health, transform, _hbar) in entities.iter() {
        let current = health.current();
        let max = health.max();
        let bartrans = get_sceen_transform_and_visibility(&camera_q, transform, &orbit_camera);

        commands.spawn(
            HealthBarBundle {
                healthbar: HealthBarAttach {
                    attached_to: entity,
                },
                text: Text::new(format!("{current}/{max}")),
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
        );
    }
}

pub fn get_sceen_transform_and_visibility(
    camera_q: &Query<(&Camera, &GlobalTransform), With<PrimaryCamera>>,
    transform: &Transform,
    _orbit_camera: &Query<&OrbitCamera>,
) -> (f32, f32) {
    let (camera, cam_gt) = camera_q.single().unwrap();
    let pos = camera.world_to_ndc(cam_gt, transform.translation);

    if let Some(pos) = pos {
        (pos.x, pos.y)
    } else {
        (0.0, 0.0)
    }
}

/// Coerce (x,y) from (-1, 1) range to (0, 100) range.
pub fn convert_ndc_to_percentage_values(val: f32) -> f32 {
    let absolute_val = val + 1.0;
    absolute_val / 2.0 * 100.0
}
