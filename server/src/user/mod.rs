use bevy_physics_common::*;
use std::collections::{BTreeMap, HashMap};

use crate::world::status::Statuses;

pub struct ServerPlayer {
    pub id: PlayerId,
    pub name: String,
    pub class: Class,
    pub position: Vec3,
    /// Spawn point — the player is returned here on respawn.
    pub home: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub health: Health,
    pub resource: i32,
    /// Progression: XP toward next level, current level (starts 1), looted gold.
    pub xp: u32,
    pub level: u32,
    pub gold: u32,
    /// Kill-quest progress + whether it has been completed (reward granted).
    pub quest_kills: u32,
    pub quest_done: bool,
    /// Dungeon objective: bit `i` set once this player has shared in killing
    /// `EnemyKind::BOSSES[i]`; `dungeon_done` once all three (bonus granted).
    pub boss_mask: u8,
    pub dungeon_done: bool,
    /// Remaining cooldown per spell id, in seconds. Any spell can be cast from
    /// any hotbar slot, so cooldowns are keyed by spell, not slot.
    pub cooldowns: HashMap<u8, f32>,
    /// Fractional resource regen carried between ticks (per-tick regen is < 1
    /// at 20 Hz, so truncating to i32 each tick would regen nothing).
    pub resource_accum: f32,
    /// Specialization points per power type.
    pub specialization: Specialization,
    /// The spellbook: spell id → design + its resolved stats (re-resolved when
    /// the specialization changes; `None` = no longer valid, can't be cast).
    pub spells: BTreeMap<u8, (SpellDesign, Option<SpellStats>)>,
    /// Spellbook order (spell ids); the first five are the action bar.
    pub spell_order: Vec<u8>,
    /// Active cast: spell id + seconds since its `BeginCast`.
    pub casting: Option<(u8, f32)>,
    /// Respawn countdown while dead (0 = alive).
    pub respawn: f32,
    /// Active buffs/debuffs (DoTs, slows, shields, ...).
    pub statuses: Statuses,
    pub latest_input: InputCommand,
}

impl ServerPlayer {
    pub fn new(id: PlayerId, name: String, class: Class, position: Vec3) -> Self {
        Self {
            id,
            name,
            class,
            position,
            home: position,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            health: Health::new(class.base_health()),
            resource: class.resource_max(),
            xp: 0,
            level: 1,
            gold: 0,
            quest_kills: 0,
            quest_done: false,
            boss_mask: 0,
            dungeon_done: false,
            cooldowns: HashMap::new(),
            resource_accum: 0.0,
            casting: None,
            specialization: Specialization::starter(),
            spells: starter_spells()
                .into_iter()
                .enumerate()
                .map(|(i, d)| {
                    let stats = resolve(&d, &Specialization::starter()).ok();
                    (i as u8 + 1, (d, stats))
                })
                .collect(),
            spell_order: (1..=starter_spells().len() as u8).collect(),
            respawn: 0.0,
            statuses: Statuses::default(),
            latest_input: InputCommand::default(),
        }
    }

    /// Take a hit: scaled by DamageTaken statuses, soaked by absorbs first.
    /// Returns the (scaled) damage dealt, including the absorbed part.
    /// Take `amount` damage of type `ty`: scaled by Defense statuses for that
    /// type, soaked by absorbs. Returns the (scaled) damage dealt.
    pub fn take_damage(&mut self, ty: PowerType, amount: i32) -> i32 {
        let (scaled, to_health) = self.statuses.mitigate(ty, amount);
        self.health.apply_damage(to_health);
        scaled
    }

    /// Resolved stats of a castable spell (`MELEE_SPELL_ID` = basic melee).
    pub fn spell(&self, id: u8) -> Option<SpellStats> {
        if id == MELEE_SPELL_ID {
            return Some(basic_melee());
        }
        self.spells.get(&id).and_then(|(_, stats)| stats.clone())
    }

    /// Reassign specialization; spells re-resolve (some may become invalid).
    pub fn set_specialization(&mut self, spec: Specialization) -> Result<(), String> {
        spec.validate()?;
        self.specialization = spec;
        for (design, stats) in self.spells.values_mut() {
            *stats = resolve(design, &spec).ok();
        }
        Ok(())
    }

    /// Create (`id: None`) or overwrite a spell; returns its id.
    pub fn save_spell(&mut self, id: Option<u8>, design: SpellDesign) -> Result<u8, String> {
        let stats = resolve(&design, &self.specialization)?;
        let id = match id {
            Some(id) if self.spells.contains_key(&id) => id,
            Some(_) => return Err("no such spell".into()),
            None => (1..=u8::MAX)
                .find(|i| !self.spells.contains_key(i))
                .ok_or("spellbook is full")?,
        };
        if !self.spells.contains_key(&id) {
            self.spell_order.push(id); // new spells go to the end
        }
        self.spells.insert(id, (design, Some(stats)));
        Ok(id)
    }

    pub fn delete_spell(&mut self, id: u8) {
        self.spells.remove(&id);
        self.spell_order.retain(|&s| s != id);
        self.cooldowns.remove(&id);
    }

    /// Swap a spell with its neighbour above (`up`) or below.
    pub fn move_spell(&mut self, id: u8, up: bool) {
        let Some(i) = self.spell_order.iter().position(|&s| s == id) else {
            return;
        };
        let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|&j| j < self.spell_order.len()) };
        if let Some(j) = j {
            self.spell_order.swap(i, j);
        }
    }

    /// The spellbook message for this player's client (in spellbook order).
    pub fn spellbook(&self) -> ServerMessage {
        ServerMessage::Spellbook {
            specialization: self.specialization,
            spells: self
                .spell_order
                .iter()
                .filter_map(|id| self.spells.get(id).map(|(d, _)| (*id, d.clone())))
                .collect(),
        }
    }

    /// Grant XP + gold for a kill and roll over any level-ups. Each level adds
    /// max HP and full-heals (a small, readable reward). Returns true if we
    /// gained at least one level.
    pub fn grant_reward(&mut self, xp: u32, gold: u32) -> bool {
        self.gold += gold;
        self.xp += xp;
        let mut leveled = false;
        while self.xp >= xp_for_next_level(self.level) {
            self.xp -= xp_for_next_level(self.level);
            self.level += 1;
            self.health.max += 15;
            self.health.current = self.health.max;
            leveled = true;
        }
        leveled
    }
}
