//! On-screen touch controls for mobile (Android) play. These feed the *same*
//! messages the desktop input systems emit, so the rest of the game is unaware
//! of the input source:
//!   * left-half floating joystick  -> [`MovementAction::Move`]
//!   * right-half drag              -> [`CameraEvents::Orbit`] (camera look)
//!   * bottom-right buttons         -> [`CastSpellInit`] (abilities)
//!
//! On desktop the joystick stays hidden (no touches) and keyboard/mouse keep
//! working; the ability buttons render but only respond to touch, so they act as
//! a harmless HUD there.

use std::time::Duration;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::character_controller::CharacterDirection;
use crate::controller::MovementAction;
use crate::orbit_camera::CameraEvents;
use crate::spells::{CastSpellInit, CastTime};

/// Max joystick knob displacement (logical px) that maps to full-speed movement.
const JOYSTICK_RADIUS: f32 = 100.0;
/// Visual diameters.
const BASE_SIZE: f32 = 200.0;
const KNOB_SIZE: f32 = 80.0;
/// Ability button geometry (bottom-right anchored).
const BTN_SIZE: f32 = 90.0;
const BTN_BOTTOM: f32 = 60.0;
const BTN_R_RIGHT: f32 = 40.0; // primary/basic-attack button
const BTN_Q_RIGHT: f32 = 150.0; // spell button
/// Forgiving tap radius around each button centre.
const BTN_HIT_RADIUS: f32 = 55.0;

#[derive(Resource, Default)]
struct TouchState {
    /// Touch id currently driving the movement joystick, and its screen origin.
    move_id: Option<u64>,
    move_origin: Vec2,
    /// Touch id currently driving the camera look.
    look_id: Option<u64>,
}

#[derive(Component, Clone, Copy)]
enum JoystickPart {
    Base,
    Knob,
}

#[derive(Clone, Copy)]
enum TouchAbility {
    Spell, // Q
    Basic, // R
}

pub struct TouchControlsPlugin;

impl Plugin for TouchControlsPlugin {
    fn build(&self, app: &mut App) {
        // Touch controls (joystick + on-screen ability buttons) are only useful
        // on touch devices, so they're enabled on Android only. Set the
        // `BEVYMMO_TOUCH` env var to force them on for desktop testing.
        let enabled = cfg!(target_os = "android") || std::env::var("BEVYMMO_TOUCH").is_ok();
        if !enabled {
            return;
        }

        app.init_resource::<TouchState>()
            .add_systems(Startup, setup_touch_ui)
            .add_systems(Update, touch_input);
    }
}

/// Which ability button (if any) a screen point falls on, given the window size.
fn button_hit(p: Vec2, w: f32, h: f32) -> Option<TouchAbility> {
    let cy = h - BTN_BOTTOM - BTN_SIZE / 2.0;
    let q_center = Vec2::new(w - BTN_Q_RIGHT - BTN_SIZE / 2.0, cy);
    let r_center = Vec2::new(w - BTN_R_RIGHT - BTN_SIZE / 2.0, cy);
    if p.distance(q_center) <= BTN_HIT_RADIUS {
        Some(TouchAbility::Spell)
    } else if p.distance(r_center) <= BTN_HIT_RADIUS {
        Some(TouchAbility::Basic)
    } else {
        None
    }
}

fn setup_touch_ui(mut commands: Commands) {
    // Floating joystick (hidden until a touch begins on the left half).
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(BASE_SIZE),
            height: Val::Px(BASE_SIZE),
            border: UiRect::all(Val::Px(3.0)),
            ..default()
        },
        BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.35)),
        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.08)),
        Visibility::Hidden,
        JoystickPart::Base,
    ));
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(KNOB_SIZE),
            height: Val::Px(KNOB_SIZE),
            ..default()
        },
        BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.30)),
        Visibility::Hidden,
        JoystickPart::Knob,
    ));

    // Ability buttons (bottom-right). Purely visual anchors; hit-testing is done
    // against the matching centres in `button_hit`.
    spawn_ability_button(&mut commands, "Q", BTN_Q_RIGHT, Color::srgba(0.25, 0.4, 0.9, 0.55));
    spawn_ability_button(&mut commands, "R", BTN_R_RIGHT, Color::srgba(0.9, 0.35, 0.25, 0.55));
}

fn spawn_ability_button(commands: &mut Commands, label: &str, right: f32, color: Color) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(right),
                bottom: Val::Px(BTN_BOTTOM),
                width: Val::Px(BTN_SIZE),
                height: Val::Px(BTN_SIZE),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                border: UiRect::all(Val::Px(2.0)),
                ..default()
            },
            BorderColor::all(Color::srgba(1.0, 1.0, 1.0, 0.6)),
            BackgroundColor(color),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(34.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });
}

fn touch_input(
    touches: Res<Touches>,
    windows: Query<&Window, With<PrimaryWindow>>,
    direction: Query<&CharacterDirection>,
    mut move_writer: MessageWriter<MovementAction>,
    mut cam_writer: MessageWriter<CameraEvents>,
    mut spell_writer: MessageWriter<CastSpellInit>,
    mut state: ResMut<TouchState>,
    mut joystick: Query<(&mut Node, &mut Visibility, &JoystickPart)>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let (w, h) = (window.width(), window.height());

    // --- new touches: assign to abilities / movement / look, in that priority.
    for touch in touches.iter_just_pressed() {
        let p = touch.position();

        if let Some(ability) = button_hit(p, w, h) {
            emit_ability(&mut spell_writer, ability);
            continue;
        }

        if p.x < w * 0.5 && state.move_id.is_none() {
            state.move_id = Some(touch.id());
            state.move_origin = p;
            continue;
        }

        if state.look_id.is_none() {
            state.look_id = Some(touch.id());
        }
    }

    // --- released touches: free the slot they owned.
    for touch in touches.iter_just_released() {
        if state.move_id == Some(touch.id()) {
            state.move_id = None;
        }
        if state.look_id == Some(touch.id()) {
            state.look_id = None;
        }
    }

    // --- movement: convert the joystick vector into camera-relative movement,
    // mirroring the keyboard path (world x/z from CharacterDirection).
    let mut knob_center: Option<Vec2> = None;
    if let Some(id) = state.move_id {
        if let Some(touch) = touches.get_pressed(id) {
            let raw = (touch.position() - state.move_origin) / JOYSTICK_RADIUS;
            let stick = raw.clamp_length_max(1.0);
            knob_center = Some(state.move_origin + stick * JOYSTICK_RADIUS);

            if let Ok(dir) = direction.single() {
                // Screen up (negative y) == forward.
                let world = dir.right * stick.x + dir.forward * (-stick.y);
                let m = Vec2::new(world.x, world.z).clamp_length_max(1.0);
                if m != Vec2::ZERO {
                    move_writer.write(MovementAction::Move(m));
                }
            }
        } else {
            state.move_id = None;
        }
    }

    // --- look: feed per-frame drag delta into the orbit camera.
    if let Some(id) = state.look_id {
        if let Some(touch) = touches.get_pressed(id) {
            let delta = touch.delta();
            if delta != Vec2::ZERO {
                cam_writer.write(CameraEvents::Orbit(delta));
            }
        } else {
            state.look_id = None;
        }
    }

    // --- joystick visuals: show/position the base at the origin and the knob at
    // the clamped stick position; hide both when idle.
    for (mut node, mut vis, part) in &mut joystick {
        match part {
            JoystickPart::Base => {
                if state.move_id.is_some() {
                    *vis = Visibility::Visible;
                    node.left = Val::Px(state.move_origin.x - BASE_SIZE / 2.0);
                    node.top = Val::Px(state.move_origin.y - BASE_SIZE / 2.0);
                } else {
                    *vis = Visibility::Hidden;
                }
            }
            JoystickPart::Knob => {
                if let Some(center) = knob_center {
                    *vis = Visibility::Visible;
                    node.left = Val::Px(center.x - KNOB_SIZE / 2.0);
                    node.top = Val::Px(center.y - KNOB_SIZE / 2.0);
                } else {
                    *vis = Visibility::Hidden;
                }
            }
        }
    }
}

fn emit_ability(spell_writer: &mut MessageWriter<CastSpellInit>, ability: TouchAbility) {
    match ability {
        TouchAbility::Spell => spell_writer.write(CastSpellInit {
            spell_id: "s".to_string(),
            cast_time: CastTime::Duration(Duration::from_secs(2)),
            damage: 10,
            apply_auras: vec![],
        }),
        TouchAbility::Basic => spell_writer.write(CastSpellInit {
            spell_id: "a".to_string(),
            cast_time: CastTime::Instant,
            damage: 10,
            apply_auras: vec![],
        }),
    };
}
