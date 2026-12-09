//! Player-built spells (see `SPELLCRAFT.md`): a spell is a **kind** (shape) +
//! one or more **power types** + **tuning** bought with a point budget, scaled
//! by the caster's **specialization**. `resolve` turns a design into concrete
//! stats; client (builder preview) and server (authority) both call it, so the
//! numbers always agree.

use serde::{Deserialize, Serialize};

use crate::{StatusEffect, StatusKind, StatusParam};

// ---------------------------------------------------------------------------
// Power types, kinds, specialization
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PowerType {
    /// Raw instant damage — the most instant damage of any type.
    Power,
    /// Less instant damage, plus a bleed (damage over time).
    Bleeding,
    /// Instant damage plus a burn (damage over time).
    Fire,
    /// Instant damage plus a slow.
    Frost,
    /// Instant healing on allies.
    Holy,
    /// Reduces damage taken (a buff on allies).
    Defense,
}

impl PowerType {
    pub const ALL: [PowerType; 6] = [
        PowerType::Power,
        PowerType::Bleeding,
        PowerType::Fire,
        PowerType::Frost,
        PowerType::Holy,
        PowerType::Defense,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// Bit for a type mask (e.g. which damage types a Defense buff covers).
    pub fn bit(self) -> u8 {
        1 << self.index()
    }

    pub fn name(self) -> &'static str {
        match self {
            PowerType::Power => "Power",
            PowerType::Bleeding => "Bleeding",
            PowerType::Fire => "Fire",
            PowerType::Frost => "Frost",
            PowerType::Holy => "Holy",
            PowerType::Defense => "Defense",
        }
    }

    pub fn color(self) -> (u8, u8, u8) {
        match self {
            PowerType::Power => (230, 230, 240),
            PowerType::Bleeding => (200, 40, 50),
            PowerType::Fire => (255, 130, 30),
            PowerType::Frost => (120, 190, 255),
            PowerType::Holy => (255, 235, 140),
            PowerType::Defense => (170, 170, 255),
        }
    }

    /// Deals damage (vs. Holy healing / Defense protecting).
    pub fn is_damage(self) -> bool {
        !matches!(self, PowerType::Holy | PowerType::Defense)
    }

    /// Instant-effect factor relative to the kind's base power.
    fn instant_factor(self) -> f32 {
        match self {
            PowerType::Power => 1.3,
            PowerType::Bleeding => 0.6,
            PowerType::Fire => 1.0,
            PowerType::Frost => 0.9,
            PowerType::Holy => 1.2,
            PowerType::Defense => 0.0,
        }
    }
}

/// Mask with every damage type set (a Defense spell with no damage type mixed
/// in protects against all of them).
pub const ALL_DAMAGE_TYPES: u8 = 0b0000_1111;

/// The shape of a spell.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpellKind {
    /// A travelling projectile toward the aim point.
    Projectile,
    /// A frontal cone toward the aim point.
    Cone,
    /// A point-blank area around the caster.
    Area,
    /// Move toward the aim point (dash/charge/blink), effect on landing.
    Movement,
}

impl SpellKind {
    pub const ALL: [SpellKind; 4] = [
        SpellKind::Projectile,
        SpellKind::Cone,
        SpellKind::Area,
        SpellKind::Movement,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SpellKind::Projectile => "Projectile",
            SpellKind::Cone => "Cone",
            SpellKind::Area => "Area",
            SpellKind::Movement => "Movement",
        }
    }

    /// Baseline before tuning: (power, cost, cast time, range/radius/reach/distance).
    fn base(self) -> (f32, i32, f32, f32) {
        match self {
            SpellKind::Projectile => (40.0, 30, 1.0, 40.0),
            SpellKind::Cone => (30.0, 15, 0.0, 6.0),
            SpellKind::Area => (22.0, 25, 0.0, 6.0),
            SpellKind::Movement => (15.0, 15, 0.0, 18.0),
        }
    }

    /// Metres per `range` tuning step, and the minimum.
    fn range_step(self) -> (f32, f32) {
        match self {
            SpellKind::Projectile => (5.0, 10.0),
            SpellKind::Cone => (0.5, 1.5),
            SpellKind::Area => (1.0, 2.0),
            SpellKind::Movement => (3.0, 4.0),
        }
    }

    pub fn range_label(self) -> &'static str {
        match self {
            SpellKind::Projectile => "Range",
            SpellKind::Cone => "Reach",
            SpellKind::Area => "Radius",
            SpellKind::Movement => "Distance",
        }
    }
}

/// Specialization points everyone is given (fixed; doesn't grow for now).
pub const SPEC_POOL: u8 = 10;
/// Each point in a type: +10% to that type's effects (linear, so spreading
/// points is exactly as strong as stacking them).
pub const SPEC_BONUS_PER_POINT: f32 = 0.10;
/// Points every spell may spend on tuning (net of refunds). Placeholder.
pub const SPELL_BUDGET: i32 = 10;
/// Max tuning steps on one stat, either way.
pub const MAX_STEPS: i8 = 10;
/// Most power types one spell can mix.
pub const MAX_TYPES: usize = 3;
/// Longest spell name.
pub const MAX_NAME: usize = 24;

/// Points spent per power type (indexed by `PowerType::index`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Specialization {
    pub points: [u8; 6],
}

impl Specialization {
    /// What a new character starts with: a bit of everything.
    pub fn starter() -> Self {
        // Power, Bleeding, Fire, Frost, Holy, Defense
        Self { points: [2, 1, 2, 2, 2, 1] }
    }

    pub fn get(&self, t: PowerType) -> u8 {
        self.points[t.index()]
    }

    pub fn total(&self) -> u32 {
        self.points.iter().map(|&p| p as u32).sum()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.total() > SPEC_POOL as u32 {
            return Err(format!("only {SPEC_POOL} specialization points"));
        }
        Ok(())
    }

    /// Effect scale for type `t` making up `share` of a spell (1/n of an
    /// n-type mix): the base is split by share, but every specialization point
    /// counts in full. So a spell's total scale is `1 + 0.1 × (points in its
    /// types)` however they're spread — a 4-point Fire specialist's Fireball
    /// and a 2 Fire + 2 Power generalist's Fire–Power mix both total 1.4.
    pub fn scale(&self, t: PowerType, share: f32) -> f32 {
        share + SPEC_BONUS_PER_POINT * self.get(t) as f32
    }
}

// ---------------------------------------------------------------------------
// Tuning
// ---------------------------------------------------------------------------

/// A tunable stat. Each step spends a point (beneficial) or refunds one
/// (negative steps = drawbacks).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TuneStat {
    /// +step = 0.25 s faster.
    CastTime,
    /// +step = +10% instant damage / healing.
    Instant,
    /// +step = +15% bleed/burn damage per second.
    OverTime,
    /// +step = +10% slow strength.
    Slow,
    /// +step = +5% damage reduction.
    Defense,
    /// +step = +1 s on bleed/burn/slow/defense durations.
    Duration,
    /// +step = 5 cheaper.
    Cost,
    /// Only drawbacks: −step = +1 s cooldown.
    Cooldown,
    /// +step = longer range / bigger radius / longer reach / further dash.
    Range,
    /// Cone only: +step = 15° wider.
    Width,
}

impl TuneStat {
    pub const ALL: [TuneStat; 10] = [
        TuneStat::CastTime,
        TuneStat::Instant,
        TuneStat::OverTime,
        TuneStat::Slow,
        TuneStat::Defense,
        TuneStat::Duration,
        TuneStat::Cost,
        TuneStat::Cooldown,
        TuneStat::Range,
        TuneStat::Width,
    ];

    pub fn label(self, kind: SpellKind) -> &'static str {
        match self {
            TuneStat::CastTime => "Cast time",
            TuneStat::Instant => "Instant",
            TuneStat::OverTime => "Over time",
            TuneStat::Slow => "Slow",
            TuneStat::Defense => "Defense",
            TuneStat::Duration => "Duration",
            TuneStat::Cost => "Cost",
            TuneStat::Cooldown => "Cooldown",
            TuneStat::Range => kind.range_label(),
            TuneStat::Width => "Width",
        }
    }

    /// Whether this stat means anything for a spell of `kind` with `types`.
    pub fn applies(self, kind: SpellKind, types: &[PowerType]) -> bool {
        let has = |t: PowerType| types.contains(&t);
        match self {
            TuneStat::Instant => types.iter().any(|t| t.is_damage() || *t == PowerType::Holy),
            TuneStat::OverTime => has(PowerType::Bleeding) || has(PowerType::Fire),
            TuneStat::Slow => has(PowerType::Frost),
            TuneStat::Defense => has(PowerType::Defense),
            TuneStat::Duration => {
                has(PowerType::Bleeding) || has(PowerType::Fire) || has(PowerType::Frost) || has(PowerType::Defense)
            }
            TuneStat::Width => kind == SpellKind::Cone,
            TuneStat::CastTime | TuneStat::Cost | TuneStat::Cooldown | TuneStat::Range => true,
        }
    }
}

/// Points spent per stat (negative = refunded by a drawback).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tuning {
    pub steps: [i8; 10],
}

impl Tuning {
    pub fn get(&self, s: TuneStat) -> i8 {
        self.steps[s as usize]
    }

    pub fn set(&mut self, s: TuneStat, v: i8) {
        self.steps[s as usize] = v;
    }

    /// Net points spent.
    pub fn points(&self) -> i32 {
        self.steps.iter().map(|&s| s as i32).sum()
    }
}

// ---------------------------------------------------------------------------
// Designs and resolved stats
// ---------------------------------------------------------------------------

/// What the player builds (and what the server stores).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SpellDesign {
    pub name: String,
    pub kind: SpellKind,
    /// 1..=MAX_TYPES distinct power types, each an equal share.
    pub types: Vec<PowerType>,
    pub tuning: Tuning,
}

impl SpellDesign {
    pub fn new(kind: SpellKind, types: &[PowerType]) -> Self {
        Self {
            name: default_name(kind, types),
            kind,
            types: types.to_vec(),
            tuning: Tuning::default(),
        }
    }
}

/// A spell's concrete stats, as cast.
#[derive(Clone, Debug, PartialEq)]
pub struct SpellStats {
    pub name: String,
    pub kind: SpellKind,
    pub types: Vec<PowerType>,
    pub cost: i32,
    pub cooldown: f32,
    pub cast_time: f32,
    /// Projectile range / area radius / cone reach / movement distance (m).
    pub range: f32,
    /// Cone half-width (radians); π for areas.
    pub half_angle: f32,
    /// Instant damage per type, dealt to enemies.
    pub damage: Vec<(PowerType, i32)>,
    /// Instant healing, given to allies.
    pub heal: i32,
    /// Debuffs left on enemies hit (bleed, burn, slow).
    pub enemy_effects: Vec<StatusEffect>,
    /// Buffs given to allies hit (defense).
    pub ally_effects: Vec<StatusEffect>,
}

impl SpellStats {
    /// Has anything for enemies.
    pub fn hits_enemies(&self) -> bool {
        !self.damage.is_empty() || !self.enemy_effects.is_empty()
    }

    /// Has anything for allies.
    pub fn hits_allies(&self) -> bool {
        self.heal > 0 || !self.ally_effects.is_empty()
    }

    /// Total instant damage (all types).
    pub fn total_damage(&self) -> i32 {
        self.damage.iter().map(|(_, d)| d).sum()
    }

    /// The type that colours the spell (projectile tint, etc.).
    pub fn primary(&self) -> PowerType {
        self.types.first().copied().unwrap_or(PowerType::Power)
    }

    /// One-line summary for the builder preview / tooltips.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.total_damage() > 0 {
            parts.push(format!("{} dmg", self.total_damage()));
        }
        if self.heal > 0 {
            parts.push(format!("heals {}", self.heal));
        }
        for e in self.enemy_effects.iter().chain(&self.ally_effects) {
            parts.push(e.describe());
        }
        parts.push(if self.cast_time > 0.0 {
            format!("{:.2}s cast", self.cast_time)
        } else {
            "instant".into()
        });
        parts.push(format!("{} cost", self.cost));
        if self.cooldown > 0.0 {
            parts.push(format!("{:.0}s cd", self.cooldown));
        }
        parts.push(format!("{:.1}m", self.range));
        if self.kind == SpellKind::Cone {
            parts.push(format!("{:.0}°", (self.half_angle * 2.0).to_degrees()));
        }
        parts.join(" · ")
    }
}

/// An auto-generated name for a kind + types (e.g. Projectile + Fire →
/// "Fireball").
pub fn default_name(kind: SpellKind, types: &[PowerType]) -> String {
    use PowerType::*;
    use SpellKind::*;
    let Some(&first) = types.first() else {
        return kind.name().into();
    };
    if types.len() > 1 {
        let prefix: Vec<&str> = types.iter().map(|t| t.name()).collect();
        return format!("{} {}", prefix.join("-"), kind.name());
    }
    match (kind, first) {
        (Projectile, Power) => "Power Arrow",
        (Projectile, Bleeding) => "Bleeding Arrow",
        (Projectile, Fire) => "Fireball",
        (Projectile, Frost) => "Frostbolt",
        (Projectile, Holy) => "Healing Bolt",
        (Projectile, Defense) => "Ward Bolt",
        (Cone, Power) => "Cleave",
        (Cone, Bleeding) => "Rend",
        (Cone, Fire) => "Flame Breath",
        (Cone, Frost) => "Cone of Cold",
        (Cone, Holy) => "Holy Wave",
        (Cone, Defense) => "Shield Wall",
        (Area, Power) => "Whirlwind",
        (Area, Bleeding) => "Blade Storm",
        (Area, Fire) => "Flame Nova",
        (Area, Frost) => "Frost Nova",
        (Area, Holy) => "Holy Nova",
        (Area, Defense) => "Guardian Aura",
        (Movement, Power) => "Charge",
        (Movement, Bleeding) => "Lacerating Leap",
        (Movement, Fire) => "Fire Dash",
        (Movement, Frost) => "Frost Blink",
        (Movement, Holy) => "Holy Leap",
        (Movement, Defense) => "Guarded Dash",
    }
    .into()
}

/// The bleed/burn/slow/defense status a type leaves, given its scale and the
/// shared tuning.
fn type_effect(t: PowerType, scale: f32, tuning: &Tuning, damage_mask: u8) -> Option<StatusEffect> {
    let dur = |base: f32| (base + tuning.get(TuneStat::Duration) as f32).max(1.0);
    let ot = 1.0 + 0.15 * tuning.get(TuneStat::OverTime) as f32;
    match t {
        PowerType::Bleeding => {
            let dps = (6.0 * scale * ot).round().max(1.0) as i32;
            Some(StatusEffect {
                kind: StatusKind::Bleed,
                duration: dur(5.0),
                params: vec![StatusParam::DamageOverTime { dps, ty: PowerType::Bleeding }],
            })
        }
        PowerType::Fire => {
            let dps = (4.0 * scale * ot).round().max(1.0) as i32;
            Some(StatusEffect {
                kind: StatusKind::Burn,
                duration: dur(3.0),
                params: vec![StatusParam::DamageOverTime { dps, ty: PowerType::Fire }],
            })
        }
        PowerType::Frost => {
            let strength = (0.4 * scale + 0.1 * tuning.get(TuneStat::Slow) as f32).clamp(0.05, 0.8);
            Some(StatusEffect {
                kind: StatusKind::Chilled,
                duration: dur(3.0),
                params: vec![StatusParam::MoveSpeed(1.0 - strength)],
            })
        }
        PowerType::Defense => {
            let reduction = (0.25 * scale + 0.05 * tuning.get(TuneStat::Defense) as f32).clamp(0.05, 0.6);
            Some(StatusEffect {
                kind: StatusKind::Protected,
                duration: dur(8.0),
                params: vec![StatusParam::DamageTaken {
                    mult: 1.0 - reduction,
                    types: if damage_mask == 0 { ALL_DAMAGE_TYPES } else { damage_mask },
                }],
            })
        }
        PowerType::Power | PowerType::Holy => None,
    }
}

/// Validate a design against the caster's specialization and turn it into
/// stats. Errors are human-readable (shown in the builder).
pub fn resolve(design: &SpellDesign, spec: &Specialization) -> Result<SpellStats, String> {
    build(design, spec, true)
}

/// Like `resolve` but ignores the point budget — for the builder's live
/// preview while the player is over budget (the server always uses `resolve`).
pub fn resolve_preview(design: &SpellDesign, spec: &Specialization) -> Result<SpellStats, String> {
    build(design, spec, false)
}

fn build(design: &SpellDesign, spec: &Specialization, check_budget: bool) -> Result<SpellStats, String> {
    let types = &design.types;
    if types.is_empty() {
        return Err("pick at least one power type".into());
    }
    if types.len() > MAX_TYPES {
        return Err(format!("at most {MAX_TYPES} power types"));
    }
    for (i, t) in types.iter().enumerate() {
        if types[..i].contains(t) {
            return Err(format!("{} picked twice", t.name()));
        }
        if spec.get(*t) == 0 {
            return Err(format!("not specialized in {}", t.name()));
        }
    }
    if design.name.trim().is_empty() || design.name.chars().count() > MAX_NAME {
        return Err(format!("name must be 1–{MAX_NAME} characters"));
    }
    let tuning = &design.tuning;
    for s in TuneStat::ALL {
        let v = tuning.get(s);
        if v.abs() > MAX_STEPS {
            return Err(format!("{} out of range", s.label(design.kind)));
        }
        if v != 0 && !s.applies(design.kind, types) {
            return Err(format!("{} doesn't apply to this spell", s.label(design.kind)));
        }
    }
    if tuning.get(TuneStat::Cooldown) > 0 {
        return Err("cooldown can only be added (it starts at 0)".into());
    }
    if check_budget && tuning.points() > SPELL_BUDGET {
        return Err(format!("over budget ({}/{SPELL_BUDGET} points)", tuning.points()));
    }

    let kind = design.kind;
    let (power, base_cost, base_cast, base_range) = kind.base();
    let share = 1.0 / types.len() as f32;
    let instant = (1.0 + 0.1 * tuning.get(TuneStat::Instant) as f32).max(0.0);
    let damage_mask = types.iter().filter(|t| t.is_damage()).fold(0u8, |m, t| m | t.bit());

    let mut damage = Vec::new();
    let mut heal = 0;
    let mut enemy_effects = Vec::new();
    let mut ally_effects = Vec::new();
    for &t in types {
        let scale = spec.scale(t, share);
        let amount = (power * t.instant_factor() * scale * instant).round() as i32;
        if t.is_damage() && amount > 0 {
            damage.push((t, amount));
        }
        if t == PowerType::Holy {
            heal += amount;
        }
        if let Some(effect) = type_effect(t, scale, tuning, damage_mask) {
            if t == PowerType::Defense {
                ally_effects.push(effect);
            } else {
                enemy_effects.push(effect);
            }
        }
    }

    let (step, min_range) = kind.range_step();
    let range = (base_range + step * tuning.get(TuneStat::Range) as f32).max(min_range);
    let half_angle = match kind {
        SpellKind::Cone => (70.0 + 7.5 * tuning.get(TuneStat::Width) as f32)
            .clamp(15.0, 90.0)
            .to_radians(),
        _ => std::f32::consts::PI,
    };

    Ok(SpellStats {
        name: design.name.trim().to_string(),
        kind,
        types: types.clone(),
        cost: (base_cost - 5 * tuning.get(TuneStat::Cost) as i32).max(0),
        cooldown: (-(tuning.get(TuneStat::Cooldown) as f32)).max(0.0),
        cast_time: (base_cast - 0.25 * tuning.get(TuneStat::CastTime) as f32).clamp(0.0, 4.0),
        range,
        half_angle,
        damage,
        heal,
        enemy_effects,
        ally_effects,
    })
}

/// Spell id reserved for the built-in basic melee swing (R).
pub const MELEE_SPELL_ID: u8 = 0;

/// The free basic melee swing: a short Power cone, half-second cooldown.
pub fn basic_melee() -> SpellStats {
    SpellStats {
        name: "Melee".into(),
        kind: SpellKind::Cone,
        types: vec![PowerType::Power],
        cost: 0,
        cooldown: 0.5,
        cast_time: 0.0,
        range: 3.5,
        half_angle: 70f32.to_radians(),
        damage: vec![(PowerType::Power, 20)],
        heal: 0,
        enemy_effects: vec![],
        ally_effects: vec![],
    }
}

/// The spellbook a new character starts with (all valid with
/// `Specialization::starter`), roughly today's spells rebuilt in the new system.
pub fn starter_spells() -> Vec<SpellDesign> {
    use PowerType::*;
    use SpellKind::*;
    vec![
        SpellDesign::new(Projectile, &[Fire]),
        SpellDesign::new(Area, &[Frost]),
        SpellDesign::new(Cone, &[Power]),
        SpellDesign::new(Area, &[Holy]),
        SpellDesign::new(Movement, &[Power]),
        SpellDesign::new(Projectile, &[Bleeding]),
        SpellDesign::new(Area, &[Defense]),
        SpellDesign::new(Area, &[Power]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_spells_are_valid() {
        let spec = Specialization::starter();
        assert!(spec.validate().is_ok());
        for d in starter_spells() {
            resolve(&d, &spec).unwrap_or_else(|e| panic!("{}: {e}", d.name));
        }
    }

    #[test]
    fn power_hits_hardest_and_bleed_adds_a_dot() {
        let spec = Specialization { points: [1; 6] };
        let p = resolve(&SpellDesign::new(SpellKind::Projectile, &[PowerType::Power]), &spec).unwrap();
        let b = resolve(&SpellDesign::new(SpellKind::Projectile, &[PowerType::Bleeding]), &spec).unwrap();
        assert!(p.total_damage() > b.total_damage());
        assert!(p.enemy_effects.is_empty());
        assert_eq!(b.enemy_effects[0].kind, StatusKind::Bleed);
    }

    #[test]
    fn spreading_specialization_is_as_strong_as_stacking() {
        // Specialist: 4 points in Fire, pure Fire. Generalist: 2+2 in Fire and
        // Power, a 50/50 mix. Linear returns → the same total scale.
        let specialist = Specialization { points: [0, 0, 4, 0, 0, 0] };
        let generalist = Specialization { points: [2, 0, 2, 0, 0, 0] };
        let total = |s: &Specialization, types: &[PowerType]| -> f32 {
            types.iter().map(|&t| s.scale(t, 1.0 / types.len() as f32)).sum()
        };
        let a = total(&specialist, &[PowerType::Fire]);
        let b = total(&generalist, &[PowerType::Fire, PowerType::Power]);
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    }

    #[test]
    fn budget_spends_and_refunds() {
        let spec = Specialization::starter();
        let mut d = SpellDesign::new(SpellKind::Projectile, &[PowerType::Fire]);
        d.tuning.set(TuneStat::Instant, 10);
        d.tuning.set(TuneStat::CastTime, 2);
        assert!(resolve(&d, &spec).is_err(), "12 points is over the 10 budget");
        d.tuning.set(TuneStat::Cost, -2); // drawback refunds 2
        let s = resolve(&d, &spec).unwrap();
        assert_eq!(s.cost, 40);
        assert!((s.cast_time - 0.5).abs() < 1e-6);
    }

    #[test]
    fn needs_specialization_and_applicable_stats() {
        let spec = Specialization { points: [10, 0, 0, 0, 0, 0] };
        assert!(resolve(&SpellDesign::new(SpellKind::Cone, &[PowerType::Fire]), &spec).is_err());
        let mut d = SpellDesign::new(SpellKind::Area, &[PowerType::Power]);
        d.tuning.set(TuneStat::Width, 1);
        assert!(resolve(&d, &spec).is_err(), "width is cone-only");
    }

    #[test]
    fn cone_width_and_reach_tune() {
        let spec = Specialization::starter();
        let mut d = SpellDesign::new(SpellKind::Cone, &[PowerType::Power]);
        d.tuning.set(TuneStat::Width, -4); // narrower refunds
        d.tuning.set(TuneStat::Range, 2);
        let s = resolve(&d, &spec).unwrap();
        assert!((s.half_angle.to_degrees() - 40.0).abs() < 1e-3);
        assert!((s.range - 7.0).abs() < 1e-6);
    }
}
