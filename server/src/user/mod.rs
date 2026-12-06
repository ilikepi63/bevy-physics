use bevy_physics_common::*;
use std::collections::HashMap;

/// A live debuff on a player or enemy. `tick_accum` accrues dt and fires one
/// `kind.dps()` hit each whole second; `source` credits the applier.
pub struct ActiveDebuff {
    pub kind: DebuffKind,
    pub remaining: f32,
    pub tick_accum: f32,
    pub source: PlayerId,
}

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
    pub shield: i32,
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
    /// Basic-melee cooldown (seconds).
    pub melee_cd: f32,
    /// Was the MELEE button held last input? (edge-detect a fresh swing.)
    pub melee_held: bool,
    /// Respawn countdown while dead (0 = alive).
    pub respawn: f32,
    /// Active debuffs (DoTs etc.) currently affecting this player.
    pub debuffs: Vec<ActiveDebuff>,
    pub latest_input: InputCommand,
    pub last_processed_input: u32,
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
            shield: 0,
            xp: 0,
            level: 1,
            gold: 0,
            quest_kills: 0,
            quest_done: false,
            boss_mask: 0,
            dungeon_done: false,
            cooldowns: HashMap::new(),
            resource_accum: 0.0,
            melee_cd: 0.0,
            melee_held: false,
            respawn: 0.0,
            debuffs: Vec::new(),
            latest_input: InputCommand::default(),
            last_processed_input: 0,
        }
    }

    pub fn take_damage(&mut self, amount: i32) -> i32 {
        // Absorb with the shield first.
        let absorbed = amount.min(self.shield);
        self.shield -= absorbed;
        let to_health = amount - absorbed;
        self.health.apply_damage(to_health);
        amount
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
