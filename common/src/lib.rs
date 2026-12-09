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
pub mod replication;
pub mod spells;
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
/// netcode.io protocol id shared by client and server (a fixed constant
/// netcode requires to match — not a version number).
pub const NETCODE_PROTOCOL_ID: u64 = 0x4245_564D_4D4F; // "BEVMMO"

/// Player spawn point (X, Z) inside the map structure. The server is
/// authoritative for spawning; the client uses this for its offline/sandbox
/// drop-in so the two never drift. Ground height is resolved per-side.
pub const SPAWN_X: f32 = 60.0;
pub const SPAWN_Z: f32 = -75.0;

/// A network-assigned identifier for a connected player.
pub type PlayerId = u32;
pub use replication::{ClientFeed, EntityDiff, Replica, ReplicaUpdate, WorldDiff, WorldState};
pub use spells::*;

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

    /// Rounded to centimetres, so replicated positions only count as changed
    /// when they move visibly (keeps idle entities out of diffs).
    pub fn quantized(self) -> Vec3 {
        let q = |v: f32| (v * 100.0).round() / 100.0;
        Vec3::new(q(self.x), q(self.y), q(self.z))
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
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Rage,
    Mana,
    Energy,
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// One frame of movement intent, streamed unreliably (latest wins). Actions
/// (casts) are separate reliable messages — see `ClientMessage`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct InputCommand {
    pub seq: u32,
    /// World-space movement direction (x, z); magnitude in `[0, 1]`.
    pub move_dir: Vec2,
}

// ---------------------------------------------------------------------------
// Status effects (buffs + debuffs)
// ---------------------------------------------------------------------------

/// One parameter of a status effect. A status is a bag of these, sized per
/// application (a spell's bleed carries its own damage per second), so a new
/// effect is a new combination rather than new server code.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum StatusParam {
    /// Damage per second of a damage type (ticks once a second), × stacks.
    DamageOverTime { dps: i32, ty: PowerType },
    /// Healing per second (ticks once a second), × stacks.
    HealOverTime(i32),
    /// Movement speed multiplier (0.5 = half speed), compounding per stack.
    MoveSpeed(f32),
    /// Incoming damage multiplier for the damage types in `types` (a
    /// `PowerType::bit` mask), compounding per stack.
    DamageTaken { mult: f32, types: u8 },
    /// Outgoing damage multiplier, compounding per stack.
    DamageDealt(f32),
    /// Soaks this much damage before health (consumed; the status ends when
    /// it's used up).
    Absorb(i32),
    /// Can't move, attack or cast.
    Stun,
}

/// One status to apply: what it is (for the status bar), how long, and its
/// parameters.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StatusEffect {
    pub kind: StatusKind,
    pub duration: f32,
    pub params: Vec<StatusParam>,
}

impl StatusEffect {
    /// The number the status bar shows (see `StatusSnapshot::magnitude`).
    pub fn magnitude(&self) -> f32 {
        self.params
            .iter()
            .map(|p| match p {
                StatusParam::DamageOverTime { dps, .. } => *dps as f32,
                StatusParam::HealOverTime(h) => *h as f32,
                StatusParam::MoveSpeed(m) => 1.0 - m,
                StatusParam::DamageTaken { mult, .. } => 1.0 - mult,
                StatusParam::DamageDealt(m) => m - 1.0,
                StatusParam::Absorb(a) => *a as f32,
                StatusParam::Stun => 0.0,
            })
            .fold(0.0, f32::max)
    }

    /// e.g. "bleeds 6/s for 5s", "slows 40% for 3s".
    pub fn describe(&self) -> String {
        let m = self.magnitude();
        let d = self.duration;
        match self.kind {
            StatusKind::Bleed => format!("bleeds {m:.0}/s for {d:.0}s"),
            StatusKind::Burn => format!("burns {m:.0}/s for {d:.0}s"),
            StatusKind::Chilled => format!("slows {:.0}% for {d:.0}s", m * 100.0),
            StatusKind::Protected => format!("-{:.0}% damage taken for {d:.0}s", m * 100.0),
            StatusKind::Shielded => format!("absorbs {m:.0} for {d:.0}s"),
            StatusKind::Dazed => format!("stuns for {d:.0}s"),
        }
    }
}

/// Static identity of a status effect: label, colour, buff/debuff, stacking.
#[derive(Clone, Copy, Debug)]
pub struct StatusDef {
    pub name: &'static str,
    /// Short label for the status bar (2–3 chars).
    pub icon: &'static str,
    /// Buff (beneficial) vs debuff.
    pub buff: bool,
    /// Re-applying adds a stack up to this many.
    pub max_stacks: u8,
    /// Status-bar colour (RGB).
    pub color: (u8, u8, u8),
}

/// What a status *is* (its parameters come with each application).
/// Server-authoritative; replicated per entity for the status bars.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusKind {
    /// Bleeding damage over time.
    Bleed,
    /// Fire damage over time.
    Burn,
    /// Frost slow.
    Chilled,
    /// Defense: reduced damage taken from some damage types.
    Protected,
    /// Absorbs damage.
    Shielded,
    /// Stunned.
    Dazed,
}

impl StatusKind {
    pub fn def(self) -> StatusDef {
        match self {
            StatusKind::Bleed => StatusDef { name: "Bleed", icon: "BLD", buff: false, max_stacks: 1, color: (200, 40, 50) },
            StatusKind::Burn => StatusDef { name: "Burn", icon: "BRN", buff: false, max_stacks: 1, color: (255, 120, 30) },
            StatusKind::Chilled => StatusDef { name: "Chilled", icon: "CHL", buff: false, max_stacks: 1, color: (120, 190, 255) },
            StatusKind::Protected => StatusDef { name: "Protected", icon: "DEF", buff: true, max_stacks: 1, color: (170, 170, 255) },
            StatusKind::Shielded => StatusDef { name: "Shielded", icon: "SHD", buff: true, max_stacks: 1, color: (230, 230, 255) },
            StatusKind::Dazed => StatusDef { name: "Dazed", icon: "DZD", buff: false, max_stacks: 1, color: (240, 230, 120) },
        }
    }
}

/// A replicated active status: kind, server time it expires at, stacks, any
/// absorb left, and its headline number (`StatusEffect::magnitude`: dps, slow
/// or reduction fraction, ...). An expiry rather than a countdown, so it
/// doesn't change every tick.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct StatusSnapshot {
    pub kind: StatusKind,
    pub expires_at: f64,
    pub stacks: u8,
    pub absorb: i32,
    pub magnitude: f32,
}

/// Movement multiplier from replicated statuses (client prediction; mirrors the
/// server's `Statuses::move_mult` for the statuses spells apply: Chilled's
/// magnitude is its slow, Dazed stops movement).
pub fn snapshot_move_mult(statuses: &[StatusSnapshot]) -> f32 {
    statuses.iter().fold(1.0, |acc, s| match s.kind {
        StatusKind::Dazed => 0.0,
        StatusKind::Chilled => acc * (1.0 - s.magnitude).powi(s.stacks.max(1) as i32),
        _ => acc,
    })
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
    /// Active buffs/debuffs on this player, for status bars + prediction.
    pub statuses: Vec<StatusSnapshot>,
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
    /// Damage multiplier for incoming damage of type `t` (1.0 = none, 0.8 =
    /// resists 20%). Holy/Defense never damage, so they're always 1.0.
    pub fn resistance(self, t: PowerType) -> f32 {
        match (self, t) {
            (EnemyKind::GateWarden, PowerType::Power) => 0.8,
            (EnemyKind::BoneColossus, PowerType::Bleeding) => 0.8, // no blood to spill
            (EnemyKind::HollowKing, PowerType::Frost) => 0.8,
            _ => 1.0,
        }
    }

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
    /// Active buffs/debuffs on this enemy, for its status bar.
    pub statuses: Vec<StatusSnapshot>,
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

/// The replicated state of one in-flight projectile. Projectiles fly in a
/// straight line, so this never changes after spawn: clients compute the
/// position as `origin + velocity * (server_time - spawn_time)`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ProjectileSnapshot {
    pub id: u32,
    pub owner: PlayerId,
    pub origin: Vec3,
    pub velocity: Vec3,
    pub spawn_time: f64,
    /// The spell's main power type (for its colour).
    pub power: PowerType,
}

impl ProjectileSnapshot {
    pub fn position_at(&self, server_time: f64) -> Vec3 {
        self.origin
            .add(self.velocity.scale((server_time - self.spawn_time).max(0.0) as f32))
    }
}

// ---------------------------------------------------------------------------
// Wire messages
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ClientMessage {
    /// First message after connecting; picks a name + class. (Reliable.)
    Hello { name: String, class: Class },
    /// Movement, streamed at `CLIENT_INPUT_HZ`. (Unreliable — latest wins.)
    Input(InputCommand),
    /// Start casting a cast-time spell. (Reliable.)
    BeginCast { spell_id: u8 },
    /// The spell goes off: immediately for an instant spell, or when the cast
    /// bar completes after a `BeginCast`. `aim` is the world point under the
    /// crosshair at release. (Reliable.)
    ReleaseCast { spell_id: u8, aim: Vec3 },
    /// Catch-up: resend world diffs `from..=to` (inclusive). (Reliable.)
    RequestDiffs { from: u64, to: u64 },
    /// Reassign specialization points. (Reliable.)
    SetSpecialization(Specialization),
    /// Create (`id: None`) or overwrite a spell. (Reliable.)
    SaveSpell { id: Option<u8>, design: SpellDesign },
    /// Remove a spell from the spellbook. (Reliable.)
    DeleteSpell { id: u8 },
    /// Move a spell one place up or down the spellbook. The first five
    /// spells are the action bar. (Reliable.)
    MoveSpell { id: u8, up: bool },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ServerMessage {
    /// Accepts a `Hello`, assigns the player's id.
    Welcome { your_id: PlayerId },
    /// The whole visible world at `version` (on join, or when a catch-up
    /// request is too old for the diff history).
    FullState {
        version: u64,
        server_time: f64,
        state: WorldState,
    },
    /// What changed from `version - 1` to `version`. Sent only when something
    /// visible changed.
    Diff {
        version: u64,
        server_time: f64,
        diff: WorldDiff,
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
    /// The player's specialization and spells, in spellbook order (on join
    /// and after any change). The first five are the action bar. Ids are what
    /// `BeginCast`/`ReleaseCast` use; `MELEE_SPELL_ID` is the built-in swing.
    Spellbook {
        specialization: Specialization,
        spells: Vec<(u8, SpellDesign)>,
    },
    /// A spellbook change was refused (shown in the builder).
    SpellRejected { reason: String },
}

/// Serialize a message to bytes for sending.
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
    fn full_state_roundtrips() {
        let msg = ServerMessage::FullState {
            version: 42,
            server_time: 12.5,
            state: WorldState {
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
                    statuses: vec![StatusSnapshot {
                        kind: StatusKind::Burn,
                        expires_at: 14.0,
                        stacks: 1,
                        absorb: 0,
                        magnitude: 4.0,
                    }],
                }],
                enemies: vec![EnemySnapshot {
                    id: 1,
                    kind: EnemyKind::HollowKing,
                    position: Vec3::new(4.0, 0.0, 5.0),
                    yaw: 1.2,
                    health: Health::new(30),
                    winding_up: true,
                    statuses: vec![],
                }],
                projectiles: vec![ProjectileSnapshot {
                    id: 3,
                    owner: 1,
                    origin: Vec3::new(0.0, 1.0, 0.0),
                    velocity: Vec3::new(0.0, 0.0, 28.0),
                    spawn_time: 12.0,
                    power: PowerType::Fire,
                }],
                loot: vec![LootSnapshot {
                    id: 1,
                    position: Vec3::new(2.0, 0.0, 2.0),
                    kind: LootKind::Coins(5),
                }],
            },
        };
        let bytes = encode(&msg);
        let back: ServerMessage = decode(&bytes).unwrap();
        assert_eq!(msg, back);
    }

    #[test]
    fn cast_messages_roundtrip() {
        for msg in [
            ClientMessage::BeginCast { spell_id: 4 },
            ClientMessage::ReleaseCast { spell_id: 4, aim: Vec3::new(1.0, 2.0, 3.0) },
            ClientMessage::RequestDiffs { from: 5, to: 6 },
            ClientMessage::MoveSpell { id: 3, up: true },
        ] {
            let back: ClientMessage = decode(&encode(&msg)).unwrap();
            assert_eq!(msg, back);
        }
    }

    #[test]
    fn projectile_position_is_extrapolated() {
        let p = ProjectileSnapshot {
            id: 1,
            owner: 1,
            origin: Vec3::new(0.0, 1.0, 0.0),
            velocity: Vec3::new(0.0, 0.0, 10.0),
            spawn_time: 2.0,
            power: PowerType::Fire,
        };
        assert_eq!(p.position_at(2.5), Vec3::new(0.0, 1.0, 5.0));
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
    fn classes_have_health_and_resource() {
        for class in [Class::Warrior, Class::Mage, Class::Priest] {
            assert!(class.base_health() > 0);
            assert!(class.resource_max() > 0);
        }
    }

    #[test]
    fn spellbook_messages_roundtrip() {
        let msg = ServerMessage::Spellbook {
            specialization: Specialization::starter(),
            spells: starter_spells().into_iter().enumerate().map(|(i, d)| (i as u8 + 1, d)).collect(),
        };
        let back: ServerMessage = decode(&encode(&msg)).unwrap();
        assert_eq!(msg, back);
    }
}
