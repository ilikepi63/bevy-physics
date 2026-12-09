//! Server-side buffs/debuffs: the live state behind `common::StatusEffect`.
//! Every player and enemy owns a `Statuses`; the sim asks it for multipliers
//! (movement, damage taken per type, damage dealt), stun, absorb, and
//! per-second HoT/DoT ticks. Each status carries the parameters it was applied
//! with (a spell's bleed brings its own damage per second).

use bevy_physics_common::{PlayerId, PowerType, StatusEffect, StatusKind, StatusParam, StatusSnapshot};

/// One live status on an entity.
#[derive(Debug, Clone)]
pub struct ActiveStatus {
    pub kind: StatusKind,
    pub params: Vec<StatusParam>,
    /// Headline number for the status bar (`StatusEffect::magnitude`).
    magnitude: f32,
    /// Server time it ends at (replicated as-is, so it never churns diffs).
    pub expires_at: f64,
    pub stacks: u8,
    /// Absorb left (from `StatusParam::Absorb`), 0 if none.
    pub absorb: i32,
    /// Whole-second tick accumulator for HoT/DoT.
    tick_accum: f32,
    /// Who applied it (kill/heal credit) and with which spell (event label).
    pub source: Option<PlayerId>,
    pub spell_id: u8,
}

/// A HoT/DoT tick that fired this step.
#[derive(Debug, Clone, Copy)]
pub struct StatusTick {
    pub amount: i32,
    /// Damage type (`None` = healing).
    pub ty: Option<PowerType>,
    pub source: Option<PlayerId>,
    pub spell_id: u8,
}

#[derive(Debug, Default, Clone)]
pub struct Statuses(Vec<ActiveStatus>);

fn absorb_of(params: &[StatusParam]) -> i32 {
    params
        .iter()
        .map(|p| match p {
            StatusParam::Absorb(a) => *a,
            _ => 0,
        })
        .sum()
}

impl Statuses {
    /// Apply `effect` at server time `now`, or refresh the same kind (new
    /// parameters and duration, +1 stack up to its max, absorb topped up).
    pub fn apply(&mut self, effect: &StatusEffect, source: Option<PlayerId>, spell_id: u8, now: f64) {
        let def = effect.kind.def();
        let expires_at = now + effect.duration as f64;
        let absorb = absorb_of(&effect.params);
        if let Some(s) = self.0.iter_mut().find(|s| s.kind == effect.kind) {
            s.params = effect.params.clone();
            s.magnitude = effect.magnitude();
            s.expires_at = expires_at;
            s.stacks = (s.stacks + 1).min(def.max_stacks.max(1));
            s.absorb = s.absorb.max(absorb);
            s.source = source;
            s.spell_id = spell_id;
        } else {
            self.0.push(ActiveStatus {
                kind: effect.kind,
                params: effect.params.clone(),
                magnitude: effect.magnitude(),
                expires_at,
                stacks: 1,
                absorb,
                tick_accum: 0.0,
                source,
                spell_id,
            });
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(test)]
    pub fn has(&self, kind: StatusKind) -> bool {
        self.0.iter().any(|s| s.kind == kind)
    }

    fn product(&self, pick: impl Fn(&StatusParam) -> Option<f32>) -> f32 {
        self.0.iter().fold(1.0, |acc, s| {
            s.params
                .iter()
                .filter_map(&pick)
                .fold(acc, |a, m| a * m.powi(s.stacks.max(1) as i32))
        })
    }

    /// Movement speed multiplier (0 while stunned).
    pub fn move_mult(&self) -> f32 {
        if self.stunned() {
            return 0.0;
        }
        self.product(|p| match p {
            StatusParam::MoveSpeed(m) => Some(*m),
            _ => None,
        })
    }

    pub fn stunned(&self) -> bool {
        self.0.iter().any(|s| s.params.contains(&StatusParam::Stun))
    }

    /// Incoming damage multiplier for damage of type `ty`.
    pub fn damage_taken_mult(&self, ty: PowerType) -> f32 {
        self.product(|p| match p {
            StatusParam::DamageTaken { mult, types } if types & ty.bit() != 0 => Some(*mult),
            _ => None,
        })
    }

    pub fn damage_dealt_mult(&self) -> f32 {
        self.product(|p| match p {
            StatusParam::DamageDealt(m) => Some(*m),
            _ => None,
        })
    }

    /// Scale incoming damage of type `ty` by DamageTaken, then soak it with
    /// absorbs. Returns `(scaled, to_health)`; spent absorbs are removed.
    pub fn mitigate(&mut self, ty: PowerType, damage: i32) -> (i32, i32) {
        let scaled = (damage as f32 * self.damage_taken_mult(ty)).round() as i32;
        let mut left = scaled;
        for s in self.0.iter_mut().filter(|s| s.absorb > 0) {
            let soaked = left.min(s.absorb);
            s.absorb -= soaked;
            left -= soaked;
        }
        // A spent absorb (shield broken) ends the status.
        self.0.retain(|s| !(s.absorb == 0 && absorb_of(&s.params) > 0));
        (scaled, left)
    }

    /// Advance by `dt` to server time `now`; returns the HoT/DoT ticks that
    /// fired (one per whole second per status, × stacks). Expired statuses are
    /// removed.
    pub fn tick(&mut self, dt: f32, now: f64) -> Vec<StatusTick> {
        let mut ticks = Vec::new();
        for s in self.0.iter_mut() {
            s.tick_accum += dt;
            while s.tick_accum >= 1.0 {
                s.tick_accum -= 1.0;
                for p in &s.params {
                    let (amount, ty) = match p {
                        StatusParam::DamageOverTime { dps, ty } => (*dps, Some(*ty)),
                        StatusParam::HealOverTime(h) => (*h, None),
                        _ => continue,
                    };
                    ticks.push(StatusTick {
                        amount: amount * s.stacks.max(1) as i32,
                        ty,
                        source: s.source,
                        spell_id: s.spell_id,
                    });
                }
            }
        }
        // Small epsilon: a 3 s status ticks 3 times even with float drift.
        self.0.retain(|s| s.expires_at > now + 1e-6);
        ticks
    }

    /// The replicated view for snapshots.
    pub fn snapshot(&self) -> Vec<StatusSnapshot> {
        self.0
            .iter()
            .map(|s| StatusSnapshot {
                kind: s.kind,
                expires_at: s.expires_at,
                stacks: s.stacks,
                absorb: s.absorb,
                magnitude: s.magnitude,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(kind: StatusKind, duration: f32, params: Vec<StatusParam>) -> StatusEffect {
        StatusEffect { kind, duration, params }
    }

    #[test]
    fn absorb_soaks_then_breaks() {
        let mut s = Statuses::default();
        s.apply(&effect(StatusKind::Shielded, 10.0, vec![StatusParam::Absorb(80)]), Some(1), 9, 0.0);
        assert_eq!(s.mitigate(PowerType::Power, 50), (50, 0));
        assert_eq!(s.mitigate(PowerType::Power, 50), (50, 20), "30 absorb left, 20 through");
        assert!(!s.has(StatusKind::Shielded), "spent shield is removed");
    }

    #[test]
    fn dot_ticks_once_per_second_then_expires() {
        let mut s = Statuses::default();
        let burn = effect(StatusKind::Burn, 3.0, vec![StatusParam::DamageOverTime { dps: 5, ty: PowerType::Fire }]);
        s.apply(&burn, Some(1), 4, 0.0);
        let mut total = 0;
        for i in 1..=80 {
            total += s.tick(0.05, i as f64 * 0.05).iter().map(|t| t.amount).sum::<i32>();
        }
        assert_eq!(total, 15, "3 s of 5/s burn");
        assert!(!s.has(StatusKind::Burn));
    }

    #[test]
    fn stun_zeroes_movement_and_chill_slows() {
        let mut s = Statuses::default();
        s.apply(&effect(StatusKind::Chilled, 3.0, vec![StatusParam::MoveSpeed(0.5)]), None, 6, 0.0);
        assert!((s.move_mult() - 0.5).abs() < 1e-6);
        s.apply(&effect(StatusKind::Dazed, 1.0, vec![StatusParam::Stun]), None, 1, 0.0);
        assert_eq!(s.move_mult(), 0.0);
        assert!(s.stunned());
    }

    #[test]
    fn defense_is_per_damage_type() {
        let mut s = Statuses::default();
        let fire_ward = effect(
            StatusKind::Protected,
            8.0,
            vec![StatusParam::DamageTaken { mult: 0.5, types: PowerType::Fire.bit() }],
        );
        s.apply(&fire_ward, Some(1), 7, 0.0);
        assert_eq!(s.mitigate(PowerType::Fire, 40), (20, 20));
        assert_eq!(s.mitigate(PowerType::Frost, 40), (40, 40), "frost isn't covered");
    }
}
