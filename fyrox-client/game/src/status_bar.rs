//! A row of buff/debuff chips (e.g. `BRN 2s`, `+SHD 54`), used under the local
//! player's HP bar and above every remote player / enemy. Each chip is a text
//! widget tinted with the status colour; buffs are prefixed `+`.

use fyrox::{
    core::{algebra::Vector2, color::Color, pool::Handle},
    gui::{
        brush::Brush,
        text::{TextBuilder, TextMessage},
        widget::{WidgetBuilder, WidgetMessage},
        UiNode, UserInterface,
    },
};

use bevy_physics_common::StatusSnapshot;

/// Most chips shown per bar.
const MAX_CHIPS: usize = 6;
/// Gap between chips (px); each chip's width is estimated from its label.
const CHIP_GAP: f32 = 10.0;

#[derive(Debug)]
pub struct StatusBar {
    chips: Vec<Handle<UiNode>>,
    font_size: f32,
}

/// Chip text: icon, stack count, then absorb left or seconds remaining (from
/// its expiry and the estimated server clock `now`).
fn chip_label(s: &StatusSnapshot, now: f64) -> String {
    let def = s.kind.def();
    let mut label = String::new();
    if def.buff {
        label.push('+');
    }
    label.push_str(def.icon);
    if s.stacks > 1 {
        label.push_str(&format!("x{}", s.stacks));
    }
    if s.absorb > 0 {
        label.push_str(&format!(" {}", s.absorb));
    } else {
        label.push_str(&format!(" {:.0}s", (s.expires_at - now).max(0.0).ceil()));
    }
    label
}

impl StatusBar {
    pub fn new(ui: &mut UserInterface, font_size: f32) -> Self {
        let chips = (0..MAX_CHIPS)
            .map(|_| {
                let mut ctx = ui.build_ctx();
                TextBuilder::new(WidgetBuilder::new())
                    .with_font_size(font_size.into())
                    .with_text("")
                    .build(&mut ctx)
                    .transmute()
            })
            .collect();
        Self { chips, font_size }
    }

    /// Lay the chips out left-to-right from `origin` (hidden when `None`, e.g.
    /// the entity is off-screen). Buffs first, then debuffs.
    pub fn update(
        &self,
        ui: &mut UserInterface,
        origin: Option<Vector2<f32>>,
        statuses: &[StatusSnapshot],
        now: f64,
    ) {
        let mut sorted: Vec<&StatusSnapshot> = statuses.iter().collect();
        sorted.sort_by_key(|s| !s.kind.def().buff);
        let mut x = 0.0;
        for (i, &chip) in self.chips.iter().enumerate() {
            match (origin, sorted.get(i)) {
                (Some(o), Some(s)) => {
                    let (r, g, b) = s.kind.def().color;
                    let label = chip_label(s, now);
                    ui.send(chip, WidgetMessage::DesiredPosition(o + Vector2::new(x, 0.0)));
                    ui.send(chip, WidgetMessage::Foreground(Brush::Solid(Color::opaque(r, g, b)).into()));
                    x += label.chars().count() as f32 * self.font_size * 0.6 + CHIP_GAP;
                    ui.send(chip, TextMessage::Text(label));
                }
                _ => ui.send(chip, TextMessage::Text(String::new())),
            }
        }
    }

    pub fn remove(&self, ui: &mut UserInterface) {
        for &chip in &self.chips {
            ui.send(chip, WidgetMessage::Remove);
        }
    }
}
