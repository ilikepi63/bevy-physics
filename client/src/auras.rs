//! Buff / debuff (aura) system.
//!
//! An [`Aura`] is a timed effect attached to an entity via the [`Auras`]
//! component. Auras cover periodic effects (damage/heal over time) and stat
//! modifiers (movement speed, incoming-damage multiplier). Each aura has its own
//! duration and stacks *by id* (re-applying refreshes the duration).
//!
//! Integration points elsewhere in the codebase read the aggregate modifiers:
//!   * `controller::movement` and `enemy::enemy_ai` scale speed by
//!     [`Auras::speed_multiplier`].
//!   * `projectile`, `spells` and `enemy` scale incoming damage by
//!     [`Auras::incoming_damage_multiplier`].

use bevy::prelude::*;

use crate::{
    character_controller::Player,
    damage::{apply_damage, apply_health},
    health::Health,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuraKind {
    /// `magnitude` = damage per tick.
    DamageOverTime,
    /// `magnitude` = healing per tick.
    HealOverTime,
    /// `magnitude` = speed multiplier (< 1 slows).
    Slow,
    /// `magnitude` = speed multiplier (> 1 hastens).
    Haste,
    /// `magnitude` = incoming-damage multiplier (> 1 = more damage taken).
    Vulnerability,
}

/// A single active effect.
#[derive(Clone)]
pub struct Aura {
    pub id: &'static str,
    /// Short text shown on the HUD icon.
    pub label: &'static str,
    pub kind: AuraKind,
    pub magnitude: f32,
    /// Buff (true) vs debuff (false) — drives icon colour.
    pub beneficial: bool,
    /// Total lifetime; when finished the aura is dropped.
    pub duration: Timer,
    /// Periodic trigger for DoT/HoT (None for pure stat modifiers).
    pub tick: Option<Timer>,
}

impl Aura {
    fn periodic(id: &'static str, label: &'static str, kind: AuraKind, per_tick: f32, secs: f32, beneficial: bool) -> Self {
        Self {
            id,
            label,
            kind,
            magnitude: per_tick,
            beneficial,
            duration: Timer::from_seconds(secs, TimerMode::Once),
            tick: Some(Timer::from_seconds(1.0, TimerMode::Repeating)),
        }
    }

    fn modifier(id: &'static str, label: &'static str, kind: AuraKind, magnitude: f32, secs: f32, beneficial: bool) -> Self {
        Self {
            id,
            label,
            kind,
            magnitude,
            beneficial,
            duration: Timer::from_seconds(secs, TimerMode::Once),
            tick: None,
        }
    }

    pub fn dot(id: &'static str, label: &'static str, per_sec: f32, secs: f32) -> Self {
        Self::periodic(id, label, AuraKind::DamageOverTime, per_sec, secs, false)
    }
    pub fn hot(id: &'static str, label: &'static str, per_sec: f32, secs: f32) -> Self {
        Self::periodic(id, label, AuraKind::HealOverTime, per_sec, secs, true)
    }
    pub fn slow(id: &'static str, label: &'static str, mult: f32, secs: f32) -> Self {
        Self::modifier(id, label, AuraKind::Slow, mult, secs, false)
    }
    pub fn haste(id: &'static str, label: &'static str, mult: f32, secs: f32) -> Self {
        Self::modifier(id, label, AuraKind::Haste, mult, secs, true)
    }
    pub fn vulnerability(id: &'static str, label: &'static str, mult: f32, secs: f32) -> Self {
        Self::modifier(id, label, AuraKind::Vulnerability, mult, secs, false)
    }
}

/// Active auras on an entity. Add this to anything that should be buff/debuffable.
#[derive(Component, Default)]
pub struct Auras {
    pub active: Vec<Aura>,
}

impl Auras {
    /// Add an aura, or refresh the existing one with the same id.
    pub fn add(&mut self, aura: Aura) {
        if let Some(existing) = self.active.iter_mut().find(|a| a.id == aura.id) {
            *existing = aura;
        } else {
            self.active.push(aura);
        }
    }

    /// Net movement-speed multiplier from all Slow/Haste auras.
    pub fn speed_multiplier(&self) -> f32 {
        self.active
            .iter()
            .filter(|a| matches!(a.kind, AuraKind::Slow | AuraKind::Haste))
            .map(|a| a.magnitude)
            .product()
    }

    /// Net incoming-damage multiplier from all Vulnerability auras.
    pub fn incoming_damage_multiplier(&self) -> f32 {
        self.active
            .iter()
            .filter(|a| a.kind == AuraKind::Vulnerability)
            .map(|a| a.magnitude)
            .product()
    }
}

/// Apply an aura to an entity that may or may not already have an [`Auras`]
/// component. `existing` is the optional component fetched from a query.
pub fn apply_aura(
    commands: &mut Commands,
    entity: Entity,
    aura: Aura,
    existing: &mut Option<Mut<Auras>>,
) {
    if let Some(auras) = existing {
        auras.add(aura);
    } else {
        let mut auras = Auras::default();
        auras.add(aura);
        commands.entity(entity).try_insert(auras);
    }
}

/// Advance aura timers, apply periodic effects, and drop expired auras.
fn tick_auras(
    time: Res<Time>,
    mut commands: Commands,
    mut query: Query<(Entity, &mut Health, &mut Auras)>,
) {
    let dt = time.delta();
    for (entity, mut health, mut auras) in &mut query {
        // Snapshot the vulnerability multiplier before the mutable iteration so
        // DoTs respect it.
        let vuln = auras.incoming_damage_multiplier();

        for aura in auras.active.iter_mut() {
            aura.duration.tick(dt);
            let Some(tick) = aura.tick.as_mut() else {
                continue;
            };
            tick.tick(dt);
            if !tick.just_finished() {
                continue;
            }
            match aura.kind {
                AuraKind::DamageOverTime => {
                    let dmg = (aura.magnitude * vuln).round() as u32;
                    apply_damage(&mut commands, entity, dmg, &mut health);
                }
                AuraKind::HealOverTime => {
                    apply_health(&mut commands, entity, aura.magnitude.round() as u32, &mut health);
                }
                _ => {}
            }
        }

        auras.active.retain(|a| !a.duration.is_finished());
    }
}

/// Debug/demo self-buff: press `B` for a Battle Shout (haste + regen).
fn buff_input(keys: Res<ButtonInput<KeyCode>>, mut players: Query<&mut Auras, With<Player>>) {
    if !keys.just_pressed(KeyCode::KeyB) {
        return;
    }
    if let Ok(mut auras) = players.single_mut() {
        auras.add(Aura::haste("battle_shout", "Haste", 1.4, 8.0));
        auras.add(Aura::hot("regen", "Regen", 5.0, 8.0));
    }
}

// --- HUD: a row of buff/debuff icons for the player --------------------------

const AURA_SLOTS: usize = 8;

#[derive(Component)]
struct AuraSlot(usize);

fn setup_aura_ui(mut commands: Commands, asset_server: Res<AssetServer>) {
    let font = asset_server.load("Rosela.ttf");
    commands
        .spawn((Node {
            position_type: PositionType::Absolute,
            top: Val::Px(60.0),
            left: Val::Percent(50.0),
            margin: UiRect::left(Val::Px(-((AURA_SLOTS as f32) * 46.0) / 2.0)),
            column_gap: Val::Px(6.0),
            ..default()
        },))
        .with_children(|row| {
            for i in 0..AURA_SLOTS {
                row.spawn((
                    Node {
                        width: Val::Px(40.0),
                        height: Val::Px(40.0),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        border: UiRect::all(Val::Px(2.0)),
                        ..default()
                    },
                    BorderColor::all(Color::srgba(0.0, 0.0, 0.0, 0.6)),
                    BackgroundColor(Color::NONE),
                    Visibility::Hidden,
                    Text::new(""),
                    TextFont {
                        font: font.clone().into(),
                        font_size: FontSize::Px(14.0),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                    AuraSlot(i),
                ));
            }
        });
}

fn update_aura_ui(
    players: Query<&Auras, With<Player>>,
    mut slots: Query<(&AuraSlot, &mut Text, &mut BackgroundColor, &mut Visibility)>,
) {
    let auras = match players.single() {
        Ok(a) => &a.active,
        Err(_) => return,
    };

    for (slot, mut text, mut bg, mut vis) in &mut slots {
        if let Some(aura) = auras.get(slot.0) {
            *vis = Visibility::Visible;
            *bg = BackgroundColor(if aura.beneficial {
                Color::srgba(0.15, 0.5, 0.2, 0.85)
            } else {
                Color::srgba(0.55, 0.13, 0.13, 0.85)
            });
            let secs = aura.duration.remaining_secs().ceil() as u32;
            *text = Text::new(format!("{}\n{}", aura.label, secs));
        } else {
            *vis = Visibility::Hidden;
        }
    }
}

pub struct AurasPlugin;

impl Plugin for AurasPlugin {
    fn build(&self, app: &mut bevy::prelude::App) {
        app.add_systems(Startup, setup_aura_ui)
            .add_systems(Update, (tick_auras, buff_input, update_aura_ui));
    }
}
