//! On-screen touch controls (phones/tablets).
//!
//! - Left half of the screen: a floating virtual joystick (appears where the
//!   finger lands) drives movement.
//! - Right half: drag to orbit the camera (same as mouse-look).
//! - A 2-wide x 4-tall action grid in the bottom-right: the 5 hotbar slots + Spells
//!   (spellbook), Attack (melee) and Jump. Replaces the bottom-centre hotbar
//!   while touch is active. Menu (keybinds) sits top-right.
//!
//! Touches that land on a UI button are left to the UI and never move/look.
//! Shown automatically on Android, on the first touch anywhere, or on desktop
//! with `BEVYMMO_TOUCH=1` (for testing the layout with a mouse-less view).

use std::collections::HashMap;

use fyrox::{
    core::{algebra::Vector2, color::Color, pool::Handle},
    event::TouchPhase,
    graph::SceneGraph,
    gui::{
        border::BorderBuilder,
        brush::Brush,
        button::{Button, ButtonBuilder},
        text::{TextBuilder, TextMessage},
        widget::{WidgetBuilder, WidgetMessage},
        window::Window,
        BuildContext, HorizontalAlignment, UiNode, UserInterface, VerticalAlignment,
    },
};

/// Joystick travel radius (px): the knob at this distance = full speed.
const STICK_RADIUS: f32 = 90.0;
/// Below this fraction of the radius the stick reads as centred.
const DEADZONE: f32 = 0.15;
/// Camera radians per pixel of right-side drag.
pub const LOOK_SENS: f32 = 0.006;
/// Side length of the square action buttons, in logical px — multiplied by
/// the UI scale (`layout`), so they take the same share of any screen
/// (75 × 2.4 = 180 px on a 1080 px-tall phone).
const BUTTON: f32 = 75.0;
/// Gap between grid cells (logical px).
const GAP: f32 = 5.0;
/// Distance from the screen edge (logical px).
const MARGIN: f32 = 10.0;
/// Button label size (logical px).
const FONT: f32 = 14.0;
/// Number of hotbar slots mirrored into the grid.
pub const SLOTS: usize = 5;

/// What a touch is doing, decided when it starts.
#[derive(Debug, Clone, Copy)]
enum Role {
    Stick { origin: Vector2<f32> },
    Look { last: Vector2<f32> },
    /// Landed on a UI widget — the UI handles it, we ignore it.
    Ui,
}

/// A button the game must react to (returned from `button_for`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchButton {
    /// Hotbar slot `i` (casts whatever spell is assigned there).
    Slot(usize),
    Jump,
    Attack,
    Spells,
    Menu,
}

#[derive(Debug, Default)]
pub struct TouchControls {
    pub enabled: bool,
    touches: HashMap<u64, Role>,
    /// Current stick deflection: x = right, y = forward, length 0..=1.
    pub stick: Vector2<f32>,
    base: Handle<UiNode>,
    knob: Handle<UiNode>,
    buttons: Vec<(Handle<UiNode>, TouchButton)>,
    /// Every button's label (for scaling the font).
    labels: Vec<Handle<UiNode>>,
    /// Text of each slot button, kept in sync with the hotbar labels.
    pub slot_labels: [Handle<UiNode>; SLOTS],
}

impl TouchControls {
    /// Build the (initially hidden) widgets into the HUD canvas.
    pub fn build(&mut self, ctx: &mut BuildContext) {
        let ring = |size: f32, alpha: u8, ctx: &mut BuildContext| -> Handle<UiNode> {
            BorderBuilder::new(
                WidgetBuilder::new()
                    .with_width(size)
                    .with_height(size)
                    .with_visibility(false)
                    .with_hit_test_visibility(false)
                    .with_background(Brush::Solid(Color::from_rgba(255, 255, 255, alpha)).into())
                    .with_foreground(Brush::Solid(Color::from_rgba(255, 255, 255, 140)).into()),
            )
            .with_corner_radius((size * 0.5).into())
            .build(ctx)
            .transmute()
        };
        self.base = ring(STICK_RADIUS * 2.0, 40, ctx);
        self.knob = ring(70.0, 110, ctx);

        let kinds = (0..SLOTS)
            .map(|i| ("", TouchButton::Slot(i)))
            .chain([
                ("Spells", TouchButton::Spells),
                ("Attack", TouchButton::Attack),
                ("Jump", TouchButton::Jump),
                ("Menu", TouchButton::Menu),
            ]);
        for (label, kind) in kinds {
            let small = kind == TouchButton::Menu;
            let text = TextBuilder::new(WidgetBuilder::new())
                .with_horizontal_text_alignment(HorizontalAlignment::Center)
                .with_vertical_text_alignment(VerticalAlignment::Center)
                .with_text(label)
                .build(ctx);
            if let TouchButton::Slot(i) = kind {
                self.slot_labels[i] = text.transmute();
            }
            self.labels.push(text.transmute());
            let btn = ButtonBuilder::new(
                WidgetBuilder::new()
                    .with_width(if small { BUTTON * 0.8 } else { BUTTON })
                    .with_height(if small { BUTTON * 0.45 } else { BUTTON })
                    .with_visibility(false),
            )
            .with_content(text)
            .build(ctx);
            self.buttons.push((btn.transmute(), kind));
        }
    }

    pub fn button_for(&self, h: Handle<UiNode>) -> Option<TouchButton> {
        self.buttons.iter().find(|(b, _)| *b == h).map(|(_, k)| *k)
    }

    /// Feed one raw touch event (`pos` in UI pixels). Returns the camera
    /// (yaw, pitch) delta to apply, if this touch is a look-drag.
    pub fn on_touch(
        &mut self,
        id: u64,
        phase: TouchPhase,
        pos: Vector2<f32>,
        ui: &mut UserInterface,
    ) -> Option<(f32, f32)> {
        if !self.enabled {
            self.enabled = true;
            self.set_visible(ui, true);
        }
        match phase {
            TouchPhase::Started => {
                let screen = ui.screen_size();
                let role = if over_interactive(ui, pos) {
                    Role::Ui
                } else if pos.x < screen.x * 0.5 && !self.has_stick() {
                    self.show_stick(ui, pos, pos);
                    Role::Stick { origin: pos }
                } else {
                    Role::Look { last: pos }
                };
                self.touches.insert(id, role);
                None
            }
            TouchPhase::Moved => match self.touches.get_mut(&id)? {
                Role::Stick { origin } => {
                    let origin = *origin;
                    let mut off = pos - origin;
                    if off.norm() > STICK_RADIUS {
                        off = off.normalize() * STICK_RADIUS;
                    }
                    let v = off / STICK_RADIUS;
                    // Screen y grows downward; push up = forward.
                    self.stick = if v.norm() < DEADZONE {
                        Vector2::zeros()
                    } else {
                        Vector2::new(v.x, -v.y)
                    };
                    self.show_stick(ui, origin, origin + off);
                    None
                }
                Role::Look { last } => {
                    let d = pos - *last;
                    *last = pos;
                    Some((-d.x * LOOK_SENS, d.y * LOOK_SENS))
                }
                Role::Ui => None,
            },
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if let Some(Role::Stick { .. }) = self.touches.remove(&id) {
                    self.stick = Vector2::zeros();
                    ui.send(self.base, WidgetMessage::Visibility(false));
                    ui.send(self.knob, WidgetMessage::Visibility(false));
                }
                None
            }
        }
    }

    /// Size the action buttons by the UI `scale` and anchor them to the
    /// screen corners (the UI root is a Canvas, so this runs every frame from
    /// the live screen size).
    pub fn layout(&self, ui: &mut UserInterface, scale: f32) {
        if !self.enabled {
            return;
        }
        let s = ui.screen_size();
        let (button, gap, m) = (BUTTON * scale, GAP * scale, MARGIN * scale);
        for (h, kind) in &self.buttons {
            let small = *kind == TouchButton::Menu;
            ui.send(*h, WidgetMessage::Width(if small { button * 0.8 } else { button }));
            ui.send(*h, WidgetMessage::Height(if small { button * 0.45 } else { button }));
        }
        for &label in &self.labels {
            ui.send(label, TextMessage::FontSize((FONT * scale).into()));
        }
        // Grid cell (col 0..2, row 0..4) anchored to the bottom-right corner.
        let cell = |col: f32, row: f32| {
            Vector2::new(
                s.x - m - (2.0 - col) * (button + gap) + gap,
                s.y - m - (4.0 - row) * (button + gap) + gap,
            )
        };
        for (h, kind) in &self.buttons {
            let p = match kind {
                // [1][2] / [3][4] / [5][Spells] / [Attack][Jump]
                TouchButton::Slot(i) => cell((*i % 2) as f32, (*i / 2) as f32),
                TouchButton::Spells => cell(1.0, 2.0),
                TouchButton::Attack => cell(0.0, 3.0),
                TouchButton::Jump => cell(1.0, 3.0),
                TouchButton::Menu => Vector2::new(s.x - button * 0.8 - m, m + 16.0 * scale),
            };
            ui.send(*h, WidgetMessage::DesiredPosition(p));
        }
    }

    fn has_stick(&self) -> bool {
        self.touches.values().any(|r| matches!(r, Role::Stick { .. }))
    }

    fn show_stick(&self, ui: &mut UserInterface, origin: Vector2<f32>, knob: Vector2<f32>) {
        let half = Vector2::new(STICK_RADIUS, STICK_RADIUS);
        ui.send(self.base, WidgetMessage::DesiredPosition(origin - half));
        ui.send(self.knob, WidgetMessage::DesiredPosition(knob - Vector2::new(35.0, 35.0)));
        ui.send(self.base, WidgetMessage::Visibility(true));
        ui.send(self.knob, WidgetMessage::Visibility(true));
    }

    pub fn set_visible(&self, ui: &mut UserInterface, visible: bool) {
        for (h, _) in &self.buttons {
            ui.send(*h, WidgetMessage::Visibility(visible));
        }
    }
}

/// Whether `pos` lands on a button or an open window (so the touch belongs to
/// the UI, not to movement/look).
fn over_interactive(ui: &UserInterface, pos: Vector2<f32>) -> bool {
    let mut h = ui.hit_test(pos);
    while let Some(node) = ui.try_get(h).ok() {
        if node.has_component::<Button>() || node.has_component::<Window>() {
            return true;
        }
        h = node.parent();
    }
    false
}
