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

pub mod obstacles;
pub mod terrain;

/// Bumped whenever the wire format changes so mismatched builds fail fast.
/// v2 added server-authoritative enemies to the world snapshot.
pub const PROTOCOL_VERSION: u32 = 2;
/// Authoritative simulation rate (ticks per second).
pub const SERVER_TICK_HZ: u32 = 20;
/// Rate at which the client streams inputs to the server.
pub const CLIENT_INPUT_HZ: u32 = 30;
/// Default UDP port the server listens on.
pub const DEFAULT_PORT: u16 = 5555;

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
    /// Hotbar slot (0..3) the player triggered this frame, if any.
    pub ability_slot: Option<u8>,
    /// World-space aim point for ground-targeted / projectile abilities.
    pub aim_point: Option<Vec3>,
}

// ---------------------------------------------------------------------------
// Snapshots / world state
// ---------------------------------------------------------------------------

/// The replicated state of one player in a world snapshot.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct PlayerSnapshot {
    pub id: PlayerId,
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub health: Health,
    pub class: Class,
    /// Last input `seq` the server has processed for this player (for
    /// client-side reconciliation).
    pub last_processed_input: u32,
}

/// The replicated state of one server-controlled enemy (mob). Enemies live in
/// their own id space, kept in a separate list from players so the two never
/// collide on the wire.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct EnemySnapshot {
    pub id: u32,
    pub position: Vec3,
    pub yaw: f32,
    pub health: Health,
    /// True while the enemy is winding up a melee strike — the client uses this
    /// to telegraph the incoming hit (e.g. a lunge / scale pulse).
    pub winding_up: bool,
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
    /// First packet a client sends; negotiates protocol + picks a class.
    Hello { protocol: u32, name: String, class: Class },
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
            protocol: PROTOCOL_VERSION,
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
                last_processed_input: 7,
            }],
            enemies: vec![EnemySnapshot {
                id: 1,
                position: Vec3::new(4.0, 0.0, 5.0),
                yaw: 1.2,
                health: Health::new(30),
                winding_up: true,
            }],
            projectiles: vec![],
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
