//! Shared data types for the WoW-inspired TPS MMO.
//!
//! This crate is the single source of truth for everything that travels across
//! the wire between the Bevy client and the authoritative server: the world
//! primitives (positions, health), the class / ability model, the player input
//! commands and the two message enums (`ClientMessage` / `ServerMessage`).
//!
//! Everything is `serde`-serializable and encoded with `bincode` so the client
//! and server agree byte-for-byte.

use serde::{Deserialize, Serialize};

pub mod map;
pub mod obstacles;
pub mod terrain;

/// XP required to reach the *next* level from `level` (level starts at 1).
pub fn xp_for_next_level(level: u32) -> u32 {
    level * 100
}
/// Authoritative simulation rate (ticks per second).
pub const SERVER_TICK_HZ: u32 = 20;
/// Rate at which the client streams inputs to the server.
pub const CLIENT_INPUT_HZ: u32 = 30;
/// Default UDP port the server listens on.
pub const DEFAULT_PORT: u16 = 5555;

/// Player spawn point (X, Z) inside the map structure. The server is
/// authoritative for spawning; the client uses this for its offline/sandbox
/// drop-in so the two never drift. Ground height is resolved per-side.
pub const SPAWN_X: f32 = 60.0;
pub const SPAWN_Z: f32 = -75.0;

/// A network-assigned identifier for a connected player.
pub type PlayerId = u32;
/// The server's monotonically increasing simulation tick.
pub type Tick = u64;

// ---------------------------------------------------------------------------
// Math primitives (kept independent of bevy/glam so `common` stays tiny)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    pub fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    pub fn scale(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }

    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    pub fn distance(self, o: Vec3) -> f32 {
        self.sub(o).length()
    }

    pub fn normalized(self) -> Vec3 {
        let l = self.length();
        if l > f32::EPSILON {
            self.scale(1.0 / l)
        } else {
            Vec3::ZERO
        }
    }
}

/// A horizontal (XZ-plane) 2D vector, used for movement / aim input.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }

    /// Clamp to unit length so a maxed-out analogue stick can't exceed run speed.
    pub fn clamp_unit(self) -> Vec2 {
        let l = self.length();
        if l > 1.0 {
            Vec2::new(self.x / l, self.y / l)
        } else {
            self
        }
    }
}

// ---------------------------------------------------------------------------
// Core gameplay components
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    pub current: i32,
    pub max: i32,
}

impl Health {
    pub fn new(max: i32) -> Self {
        Self { current: max, max }
    }

    pub fn is_dead(&self) -> bool {
        self.current <= 0
    }

    pub fn apply_damage(&mut self, amount: i32) {
        self.current = (self.current - amount).clamp(0, self.max);
    }

    pub fn apply_heal(&mut self, amount: i32) {
        self.current = (self.current + amount).clamp(0, self.max);
    }
}

/// The three WoW-inspired classes from the plan.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Warrior,
    Mage,
    Priest,
}

impl Class {
    pub fn base_health(self) -> i32 {
        match self {
            Class::Warrior => 180,
            Class::Mage => 110,
            Class::Priest => 130,
        }
    }

    /// The secondary resource this class spends to use abilities.
    pub fn resource_kind(self) -> ResourceKind {
        match self {
            Class::Warrior => ResourceKind::Rage,
            Class::Mage => ResourceKind::Mana,
            Class::Priest => ResourceKind::Mana,
        }
    }

    pub fn resource_max(self) -> i32 {
        match self.resource_kind() {
            ResourceKind::Rage => 100,
            ResourceKind::Energy => 100,
            ResourceKind::Mana => 200,
        }
    }

    /// The ability loaded into each of the class's hotbar slots.
    pub fn abilities(self) -> [Ability; 3] {
        match self {
            Class::Warrior => [
                Ability::CHARGE,
                Ability::SHIELD_SLAM,
                Ability::WHIRLWIND,
            ],
            Class::Mage => [Ability::FIREBALL, Ability::BLINK, Ability::FROST_NOVA],
            Class::Priest => [Ability::SMITE, Ability::HEAL, Ability::SHIELD],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Rage,
    Mana,
    Energy,
}

/// How an ability resolves once the server accepts it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbilityKind {
    /// A travelling projectile (fireball, smite, ...).
    Projectile,
    /// An instant point-blank area effect (whirlwind, frost nova, ...).
    MeleeAoe,
    /// A cone in front of the caster (shield slam, ...).
    Cone,
    /// A dash toward the aim direction (charge, blink, ...).
    Dash,
    /// A targeted heal.
    Heal,
    /// A damage-absorbing shield.
    Shield,
}

/// A static ability definition shared by both sides so cooldowns / costs /
/// damage are validated identically on the client (prediction) and server
/// (authority).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Ability {
    pub id: u8,
    pub name: &'static str,
    pub kind: AbilityKind,
    pub cost: i32,
    /// Cooldown in seconds.
    pub cooldown: f32,
    /// Cast time in seconds (0.0 = instant).
    pub cast_time: f32,
    pub power: i32,
    /// Effective range / dash distance in metres.
    pub range: f32,
}

impl Ability {
    // --- Warrior ---
    pub const CHARGE: Ability = Ability {
        id: 1, name: "Charge", kind: AbilityKind::Dash,
        cost: 0, cooldown: 8.0, cast_time: 0.0, power: 15, range: 18.0,
    };
    pub const SHIELD_SLAM: Ability = Ability {
        id: 2, name: "Shield Slam", kind: AbilityKind::Cone,
        cost: 20, cooldown: 6.0, cast_time: 0.0, power: 35, range: 6.0,
    };
    pub const WHIRLWIND: Ability = Ability {
        id: 3, name: "Whirlwind", kind: AbilityKind::MeleeAoe,
        cost: 30, cooldown: 10.0, cast_time: 0.0, power: 28, range: 5.0,
    };
    // --- Mage ---
    pub const FIREBALL: Ability = Ability {
        id: 4, name: "Fireball", kind: AbilityKind::Projectile,
        cost: 30, cooldown: 0.0, cast_time: 2.0, power: 45, range: 40.0,
    };
    pub const BLINK: Ability = Ability {
        id: 5, name: "Blink", kind: AbilityKind::Dash,
        cost: 15, cooldown: 12.0, cast_time: 0.0, power: 0, range: 20.0,
    };
    pub const FROST_NOVA: Ability = Ability {
        id: 6, name: "Frost Nova", kind: AbilityKind::MeleeAoe,
        cost: 25, cooldown: 15.0, cast_time: 0.0, power: 20, range: 8.0,
    };
    // --- Priest ---
    pub const SMITE: Ability = Ability {
        id: 7, name: "Smite", kind: AbilityKind::Projectile,
        cost: 20, cooldown: 0.0, cast_time: 1.5, power: 30, range: 35.0,
    };
    pub const HEAL: Ability = Ability {
        id: 8, name: "Heal", kind: AbilityKind::Heal,
        cost: 40, cooldown: 0.0, cast_time: 2.5, power: 60, range: 30.0,
    };
    pub const SHIELD: Ability = Ability {
        id: 9, name: "Power Word: Shield", kind: AbilityKind::Shield,
        cost: 35, cooldown: 8.0, cast_time: 0.0, power: 80, range: 30.0,
    };
    /// A frontal melee strike — damages everything in a horizontal cone in front
    /// of the caster (aimed at the crosshair direction).
    pub const STRIKE: Ability = Ability {
        id: 10, name: "Strike", kind: AbilityKind::Cone,
        cost: 15, cooldown: 3.0, cast_time: 0.0, power: 30, range: 6.0,
    };
    /// A universal basic melee swing (bound to the MELEE button, not a hotbar
    /// slot) — a short frontal cone every class can throw for free.
    pub const BASIC_MELEE: Ability = Ability {
        id: 100, name: "Melee", kind: AbilityKind::Cone,
        cost: 0, cooldown: 0.5, cast_time: 0.0, power: 20, range: 3.5,
    };

    /// Every player-castable spell, in spellbook order. Excludes BASIC_MELEE
    /// (that's the free swing, not a hotbar-assignable spell). Both sides use
    /// this to resolve a hotbar's spell id → the shared ability definition, so
    /// any spell can sit in any slot without a class/slot lookup.
    pub const ALL: [Ability; 10] = [
        Self::CHARGE,
        Self::SHIELD_SLAM,
        Self::WHIRLWIND,
        Self::FIREBALL,
        Self::BLINK,
        Self::FROST_NOVA,
        Self::SMITE,
        Self::HEAL,
        Self::SHIELD,
        Self::STRIKE,
    ];

    /// Resolve a spell id to its definition (any of `ALL`, plus BASIC_MELEE).
    pub fn by_id(id: u8) -> Option<Ability> {
        if id == Self::BASIC_MELEE.id {
            return Some(Self::BASIC_MELEE);
        }
        Self::ALL.iter().copied().find(|a| a.id == id)
    }
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// Button flags packed into a single byte for a compact input command.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons(pub u8);

impl Buttons {
    pub const JUMP: u8 = 1 << 0;
    pub const DODGE: u8 = 1 << 1;
    pub const AIM: u8 = 1 << 2;
    pub const SPRINT: u8 = 1 << 3;
    /// Basic melee swing (server edge-triggers a frontal cone).
    pub const MELEE: u8 = 1 << 4;

    pub fn is_set(self, flag: u8) -> bool {
        self.0 & flag != 0
    }

    pub fn set(&mut self, flag: u8, on: bool) {
        if on {
            self.0 |= flag;
        } else {
            self.0 &= !flag;
        }
    }
}

/// One frame of player intent, streamed to the server. `seq` lets the server
/// acknowledge inputs so the client can reconcile predicted movement.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct InputCommand {
    pub seq: u32,
    /// Movement stick, in the camera's local frame; magnitude in `[0, 1]`.
    pub move_dir: Vec2,
    /// Facing yaw in radians.
    pub yaw: f32,
    pub buttons: Buttons,
    /// Spell id (see `Ability::by_id`) the player triggered this frame, if any.
    /// The client resolves its hotbar slot → the assigned spell id before
    /// sending, so the server never needs to know the client's hotbar layout.
    pub ability_id: Option<u8>,
    /// World-space aim point for ground-targeted / projectile abilities.
    pub aim_point: Option<Vec3>,
}

// ---------------------------------------------------------------------------
// Debuffs (status effects)
// ---------------------------------------------------------------------------

/// A negative status effect applied to an entity. Server-authoritative; the
/// active set is replicated per entity so the client can draw status icons.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebuffKind {
    /// Fireball's after-effect: fire damage-over-time.
    Burn,
}

impl DebuffKind {
    /// Damage applied per tick (one tick per second).
    pub fn dps(self) -> i32 {
        match self {
            DebuffKind::Burn => 5,
        }
    }
    /// Total duration in seconds.
    pub fn duration(self) -> f32 {
        match self {
            DebuffKind::Burn => 3.0,
        }
    }
    /// Icon colour (RGB) the client tints the status square with.
    pub fn color(self) -> (u8, u8, u8) {
        match self {
            DebuffKind::Burn => (255, 120, 30),
        }
    }
}

/// A replicated active debuff (kind + seconds remaining), for status icons.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Debuff {
    pub kind: DebuffKind,
    pub remaining: f32,
}

// ---------------------------------------------------------------------------
// Snapshots / world state
// ---------------------------------------------------------------------------

/// The replicated state of one player in a world snapshot.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PlayerSnapshot {
    pub id: PlayerId,
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub health: Health,
    pub class: Class,
    /// Current secondary resource (mana/rage/energy). Max is derived from
    /// `class.resource_max()`. Server-authoritative; used for the HUD bar and the
    /// client-side cost pre-check.
    pub resource: i32,
    /// Progression (server-authoritative): accumulated XP toward the next level,
    /// current level (starts at 1), and gold looted from kills.
    pub xp: u32,
    pub level: u32,
    pub gold: u32,
    /// The player's active kill-quest progress.
    pub quest: QuestSnapshot,
    /// Last input `seq` the server has processed for this player (for
    /// client-side reconciliation).
    pub last_processed_input: u32,
    /// Active debuffs (status effects) on this player, for the client's icons.
    pub debuffs: Vec<Debuff>,
}

/// A category of mob. Stats live here so client + server agree on one source of
/// truth (server uses them authoritatively; client uses scale/colour/name).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyKind {
    /// Baseline melee mob.
    Grunt,
    /// Fast + fragile.
    Runner,
    /// Slow + tanky + hits hard.
    Brute,
    /// Stationary, harmless practice target — high HP, regenerates when left
    /// alone. Used to test combat feedback (damage/heal numbers).
    Dummy,
    /// Dungeon boss 1 — guards the north side room off the first corridor.
    GateWarden,
    /// Dungeon boss 2 — lord of the great western hall. Enrages when low.
    BoneColossus,
    /// Dungeon boss 3 (final) — holds the arena. Enrages and summons adds.
    HollowKing,
}

/// A boss's periodic ground slam: every `interval` s it winds up for `windup` s
/// (telegraphed via `EnemySnapshot::winding_up`), then hits every living player
/// within `radius` m for `damage`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BossSlam {
    pub interval: f32,
    pub windup: f32,
    pub radius: f32,
    pub damage: i32,
}

impl EnemyKind {
    pub fn max_health(self) -> i32 {
        match self {
            EnemyKind::Grunt => 30,
            EnemyKind::Runner => 18,
            EnemyKind::Brute => 60,
            EnemyKind::Dummy => 2000,
            EnemyKind::GateWarden => 450,
            EnemyKind::BoneColossus => 800,
            EnemyKind::HollowKing => 1300,
        }
    }
    pub fn speed(self) -> f32 {
        match self {
            EnemyKind::Grunt => 3.5,
            EnemyKind::Runner => 5.5,
            EnemyKind::Brute => 2.4,
            EnemyKind::Dummy => 0.0,
            EnemyKind::GateWarden => 3.0,
            EnemyKind::BoneColossus => 2.6,
            EnemyKind::HollowKing => 3.4,
        }
    }
    pub fn damage(self) -> i32 {
        match self {
            EnemyKind::Grunt => 8,
            EnemyKind::Runner => 5,
            EnemyKind::Brute => 16,
            EnemyKind::Dummy => 0,
            EnemyKind::GateWarden => 18,
            EnemyKind::BoneColossus => 24,
            EnemyKind::HollowKing => 30,
        }
    }
    pub fn xp_reward(self) -> u32 {
        match self {
            EnemyKind::Grunt => 25,
            EnemyKind::Runner => 18,
            EnemyKind::Brute => 60,
            EnemyKind::Dummy => 0,
            EnemyKind::GateWarden => 300,
            EnemyKind::BoneColossus => 500,
            EnemyKind::HollowKing => 900,
        }
    }
    pub fn gold_reward(self) -> u32 {
        match self {
            EnemyKind::Grunt => 5,
            EnemyKind::Runner => 4,
            EnemyKind::Brute => 14,
            EnemyKind::Dummy => 0,
            EnemyKind::GateWarden => 80,
            EnemyKind::BoneColossus => 140,
            EnemyKind::HollowKing => 250,
        }
    }
    /// Body-size multiplier for rendering.
    pub fn scale(self) -> f32 {
        match self {
            EnemyKind::Grunt => 1.0,
            EnemyKind::Runner => 0.8,
            EnemyKind::Brute => 1.5,
            EnemyKind::Dummy => 1.2,
            EnemyKind::GateWarden => 2.2,
            EnemyKind::BoneColossus => 2.7,
            EnemyKind::HollowKing => 3.1,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            EnemyKind::Grunt => "Grunt",
            EnemyKind::Runner => "Runner",
            EnemyKind::Brute => "Brute",
            EnemyKind::Dummy => "Training Dummy",
            EnemyKind::GateWarden => "Gorrak the Gate Warden",
            EnemyKind::BoneColossus => "The Bone Colossus",
            EnemyKind::HollowKing => "Vael, the Hollow King",
        }
    }
    /// Diffuse colour (RGB) the client tints the body with.
    pub fn color(self) -> (u8, u8, u8) {
        match self {
            EnemyKind::Grunt => (185, 95, 85),
            EnemyKind::Runner => (90, 165, 95),
            EnemyKind::Brute => (150, 80, 175),
            EnemyKind::Dummy => (200, 190, 120),
            EnemyKind::GateWarden => (200, 120, 40),
            EnemyKind::BoneColossus => (225, 220, 200),
            EnemyKind::HollowKing => (70, 40, 120),
        }
    }
    /// The three dungeon bosses (in progression order) — the dungeon objective.
    pub const BOSSES: [EnemyKind; 3] =
        [EnemyKind::GateWarden, EnemyKind::BoneColossus, EnemyKind::HollowKing];
    pub fn is_boss(self) -> bool {
        Self::BOSSES.contains(&self)
    }
    /// Seconds before a slain enemy of this kind respawns at home.
    pub fn respawn_time(self) -> f32 {
        if self.is_boss() {
            90.0
        } else {
            20.0
        }
    }
    /// Distance at which this kind notices a player (line of sight required).
    /// Damage pulls it from any range regardless.
    pub fn aggro_range(self) -> f32 {
        if self.is_boss() {
            28.0
        } else {
            20.0
        }
    }
    /// How far it may be pulled from home (or chase a target) before evading
    /// back. It keeps its HP — evading never heals.
    pub fn leash_range(self) -> f32 {
        if self.is_boss() {
            50.0
        } else {
            40.0
        }
    }
    /// Boss ground slam, if this kind has one.
    pub fn slam(self) -> Option<BossSlam> {
        match self {
            EnemyKind::GateWarden => Some(BossSlam { interval: 9.0, windup: 1.2, radius: 6.0, damage: 22 }),
            EnemyKind::BoneColossus => Some(BossSlam { interval: 7.0, windup: 1.0, radius: 7.0, damage: 30 }),
            EnemyKind::HollowKing => Some(BossSlam { interval: 6.0, windup: 1.0, radius: 8.0, damage: 36 }),
            _ => None,
        }
    }
    /// HP fraction below which this kind enrages (faster moves, attacks and
    /// slams), if it does.
    pub fn enrage_below(self) -> Option<f32> {
        match self {
            EnemyKind::BoneColossus => Some(0.3),
            EnemyKind::HollowKing => Some(0.4),
            _ => None,
        }
    }
    /// HP fraction at which this kind summons adds (once per engagement).
    pub fn summon_below(self) -> Option<f32> {
        match self {
            EnemyKind::HollowKing => Some(0.6),
            _ => None,
        }
    }
}

/// The replicated state of one server-controlled enemy (mob). Enemies live in
/// their own id space, kept in a separate list from players so the two never
/// collide on the wire.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EnemySnapshot {
    pub id: u32,
    pub kind: EnemyKind,
    pub position: Vec3,
    pub yaw: f32,
    pub health: Health,
    /// True while the enemy is winding up a melee strike — the client uses this
    /// to telegraph the incoming hit (e.g. a lunge / scale pulse).
    pub winding_up: bool,
    /// Active debuffs (status effects) on this enemy, for the client's icons.
    pub debuffs: Vec<Debuff>,
}

/// A dropped, pick-up-able reward sitting in the world.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LootKind {
    /// A coin pile worth this much gold.
    Coins(u32),
    /// A potion that heals this much on pickup.
    Potion(i32),
}

/// The replicated state of one loot drop.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct LootSnapshot {
    pub id: u32,
    pub position: Vec3,
    pub kind: LootKind,
}

/// A player's single active kill-quest.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestSnapshot {
    /// Kills required.
    pub target: u32,
    /// Kills so far.
    pub progress: u32,
    /// True once the target has been reached (reward already granted).
    pub completed: bool,
    /// Dungeon objective: how many of the `EnemyKind::BOSSES` this player has
    /// helped slay (each counted once), out of `bosses_total`.
    pub bosses_slain: u32,
    pub bosses_total: u32,
}

/// The replicated state of one in-flight projectile.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ProjectileSnapshot {
    pub id: u32,
    pub owner: PlayerId,
    pub position: Vec3,
    pub velocity: Vec3,
    pub ability_id: u8,
}

// ---------------------------------------------------------------------------
// Wire messages
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ClientMessage {
    /// First packet a client sends; picks a name + class.
    Hello { name: String, class: Class },
    /// A streamed input frame.
    Input(InputCommand),
    /// Round-trip latency probe.
    Ping(u32),
    /// Clean disconnect.
    Goodbye,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ServerMessage {
    /// Accepts a `Hello`, assigns the player's id.
    Welcome { your_id: PlayerId, tick: Tick },
    /// Rejects a `Hello` (bad protocol / server full).
    Rejected { reason: String },
    /// The authoritative world state for a tick.
    Snapshot {
        tick: Tick,
        players: Vec<PlayerSnapshot>,
        enemies: Vec<EnemySnapshot>,
        projectiles: Vec<ProjectileSnapshot>,
        loot: Vec<LootSnapshot>,
    },
    /// Someone joined / left (so clients can spawn / despawn avatars promptly).
    PlayerJoined { id: PlayerId, name: String, class: Class },
    PlayerLeft { id: PlayerId },
    /// A resolved combat event, for hit feedback / floating combat text.
    CombatEvent {
        source: PlayerId,
        target: PlayerId,
        ability_id: u8,
        amount: i32,
        healing: bool,
    },
    /// A server-wide notice for the HUD banner (e.g. a boss kill).
    Announcement { text: String },
    Pong(u32),
}

// ---------------------------------------------------------------------------
// Encoding helpers
// ---------------------------------------------------------------------------

/// Serialize a message to bytes for sending over UDP.
pub fn encode<T: Serialize>(msg: &T) -> Vec<u8> {
    bincode::serialize(msg).expect("serializable message")
}

/// Deserialize a message from received bytes; `None` on malformed input.
pub fn decode<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Option<T> {
    bincode::deserialize(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_roundtrips() {
        let msg = ClientMessage::Hello {
            name: "Arthas".into(),
            class: Class::Warrior,
        };
        let bytes = encode(&msg);
        let back: ClientMessage = decode(&bytes).unwrap();
        assert_eq!(msg, back);
    }

    #[test]
    fn snapshot_roundtrips() {
        let msg = ServerMessage::Snapshot {
            tick: 42,
            players: vec![PlayerSnapshot {
                id: 1,
                position: Vec3::new(1.0, 2.0, 3.0),
                velocity: Vec3::ZERO,
                yaw: 0.5,
                health: Health::new(180),
                class: Class::Warrior,
                xp: 40,
                level: 2,
                gold: 15,
                resource: 60,
                quest: QuestSnapshot {
                    target: 5,
                    progress: 2,
                    completed: false,
                    bosses_slain: 1,
                    bosses_total: 3,
                },
                last_processed_input: 7,
                debuffs: vec![],
            }],
            enemies: vec![EnemySnapshot {
                id: 1,
                kind: EnemyKind::HollowKing,
                position: Vec3::new(4.0, 0.0, 5.0),
                yaw: 1.2,
                health: Health::new(30),
                winding_up: true,
                debuffs: vec![],
            }],
            projectiles: vec![],
            loot: vec![LootSnapshot {
                id: 1,
                position: Vec3::new(2.0, 0.0, 2.0),
                kind: LootKind::Coins(5),
            }],
        };
        let bytes = encode(&msg);
        let back: ServerMessage = decode(&bytes).unwrap();
        assert_eq!(msg, back);
    }

    #[test]
    fn health_clamps() {
        let mut h = Health::new(100);
        h.apply_damage(150);
        assert!(h.is_dead());
        h.apply_heal(30);
        assert_eq!(h.current, 30);
    }

    #[test]
    fn classes_have_three_abilities() {
        for class in [Class::Warrior, Class::Mage, Class::Priest] {
            assert_eq!(class.abilities().len(), 3);
            assert!(class.base_health() > 0);
        }
    }
}
