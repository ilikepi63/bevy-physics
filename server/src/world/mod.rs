use std::collections::HashMap;

use bevy_physics_common::*;

pub(crate) mod dungeon;
mod physics;
pub mod status;

use crate::user::ServerPlayer;
use status::Statuses;
use crate::ServerProjectile;

const MOVE_SPEED: f32 = 7.0;
const WORLD_BOUND: f32 = 195.0;
const PROJECTILE_SPEED: f32 = 28.0;
const PLAYER_HIT_RADIUS: f32 = 1.0;

// --- Enemies (server-authoritative mobs) ---
// Per-kind stats (health/speed/damage/xp/gold) live in `EnemyKind`; these are
// shared across all kinds.
const ENEMY_STOP: f32 = 2.2;
const ENEMY_ATTACK_RANGE: f32 = 2.8;
const ENEMY_ATTACK_INTERVAL: f32 = 1.6;
const ENEMY_WINDUP: f32 = 0.45;
const ENEMY_HIT_RADIUS: f32 = 1.2;
// Aggro radius, leash distance and respawn delay are per-kind (`EnemyKind`):
// mobs notice players within ~20 m *with line of sight* (no aggro through
// dungeon walls), always turn on whoever damages them, and evade home once
// pulled ~40 m. They do NOT heal on the way back — damage sticks until death.
/// Capsule radius enemies navigate the map with. Deliberately the player's
/// size, not the (bigger) rendered body, so bosses still fit through doorways.
const ENEMY_NAV_RADIUS: f32 = 0.4;
/// Enraged bosses: movement ×, attack/slam interval ×.
const ENRAGE_SPEED: f32 = 1.4;
const ENRAGE_INTERVAL: f32 = 0.65;
/// Adds the Hollow King summons (once per engagement).
const SUMMON_COUNT: usize = 3;
/// Players within this distance of a boss when it dies share the boss credit.
const BOSS_CREDIT_RADIUS: f32 = 40.0;
/// Dungeon-clear bonus (all three bosses).
const DUNGEON_BONUS_XP: u32 = 1000;
const DUNGEON_BONUS_GOLD: u32 = 500;
/// Delay before a slain player respawns at their home.
const PLAYER_RESPAWN_TIME: f32 = 4.0;

// --- Quests + loot ---
/// Kills needed to complete the (single) slayer quest, and its bonus reward.
const QUEST_TARGET: u32 = 8;
const QUEST_BONUS_XP: u32 = 120;
const QUEST_BONUS_GOLD: u32 = 60;
/// How long a loot drop lingers before despawning.
const LOOT_LIFE: f32 = 45.0;
/// How close a living player must be to vacuum up a loot drop.
const LOOT_PICKUP_RADIUS: f32 = 1.8;
/// How much a potion heals on pickup.
const POTION_HEAL: i32 = 40;

/// A server-controlled melee mob: chases the nearest living player and strikes
/// after a short wind-up. Fully authoritative — the client only renders it.
struct ServerEnemy {
    id: u32,
    kind: EnemyKind,
    position: Vec3,
    home: Vec3,
    yaw: f32,
    health: Health,
    /// Time until the next attack may begin.
    attack_cd: f32,
    /// Wind-up countdown before a queued strike lands (0 = not winding up).
    windup: f32,
    /// The player who most recently damaged this enemy — gets the kill reward.
    last_attacker: Option<PlayerId>,
    /// Active buffs/debuffs (DoTs, slows, stuns, ...).
    statuses: Statuses,
    /// The player it's fighting (sticky until death / leash).
    target: Option<PlayerId>,
    /// Damaged since the last AI tick by this player: pulls the enemy onto
    /// them regardless of aggro range / line of sight.
    provoked_by: Option<PlayerId>,
    /// Pulled past its leash: walking home, ignoring players (keeps its HP).
    evading: bool,
    /// Boss slam: time until the next one, and its wind-up countdown (0 = idle).
    slam_cd: f32,
    slam_windup: f32,
    /// Boss has already summoned its adds this engagement.
    summoned: bool,
    /// A summoned add (boss summons only while none are alive).
    transient: bool,
}

impl ServerEnemy {
    fn new(id: u32, kind: EnemyKind, position: Vec3) -> Self {
        Self {
            id,
            kind,
            position,
            home: position,
            yaw: 0.0,
            health: Health::new(kind.max_health()),
            attack_cd: 0.0,
            windup: 0.0,
            last_attacker: None,
            statuses: Statuses::default(),
            target: None,
            provoked_by: None,
            evading: false,
            slam_cd: kind.slam().map_or(0.0, |s| s.interval * 0.5),
            slam_windup: 0.0,
            summoned: false,
            transient: false,
        }
    }

    /// Fresh spawn: full health and no fight state.
    fn reset_encounter(&mut self) {
        self.health = Health::new(self.kind.max_health());
        self.end_fight();
    }

    /// Forget the fight (back home after evading) but keep current HP:
    /// pulling a mob out of range must not heal it.
    fn end_fight(&mut self) {
        self.attack_cd = 0.0;
        self.windup = 0.0;
        self.slam_windup = 0.0;
        self.slam_cd = self.kind.slam().map_or(0.0, |s| s.interval * 0.5);
        self.summoned = false;
        self.evading = false;
        self.target = None;
        self.provoked_by = None;
        self.statuses.clear();
    }

    /// Take a hit from `source`: credits them for the kill and pulls the enemy
    /// onto them.
    fn take_hit(&mut self, ty: PowerType, damage: i32, source: PlayerId) {
        let damage = (damage as f32 * self.kind.resistance(ty)).round() as i32;
        let (_, to_health) = self.statuses.mitigate(ty, damage);
        self.health.apply_damage(to_health);
        self.last_attacker = Some(source);
        self.provoked_by = Some(source);
    }

    fn enraged(&self) -> bool {
        self.kind
            .enrage_below()
            .is_some_and(|f| (self.health.current as f32) < f * self.health.max as f32)
    }

    /// Extra reach from a big body (bosses), on top of the base melee/hit radii.
    fn body_reach(&self) -> f32 {
        (self.kind.scale() - 1.0).max(0.0) * 0.5
    }
}

/// XZ-plane distance (enemy logic ignores height differences on a floor).
fn dist_xz(a: Vec3, b: Vec3) -> f32 {
    ((a.x - b.x).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

/// Walk an enemy toward `dir` (XZ unit vector) by `step` metres against the real
/// map — the same controller + floor seating the players use, so mobs slide
/// along walls and climb steps instead of gliding through geometry.
fn walk_enemy(pos: Vec3, dir: Vec3, step: f32) -> Vec3 {
    let (mut moved, _) =
        physics::move_character(pos, dir.scale(step), ENEMY_NAV_RADIUS, 0.5);
    clamp_to_world(&mut moved);
    moved.y = ground_below(moved.x, moved.z, moved.y + STEP_UP);
    moved
}

/// A loot drop sitting in the world, waiting to be picked up (or to despawn).
struct ServerLoot {
    id: u32,
    position: Vec3,
    kind: LootKind,
    /// Seconds until it despawns if nobody grabs it.
    life: f32,
}

/// Authoritative ground height for a standing player at `(x, z)` — the shared
/// terrain surface plus the capsule offset, matching the client's controller.
/// Max height a moving character climbs in one step before a face reads as a
/// wall — matches the client's `STEP_UP`.
const STEP_UP: f32 = 0.6;

/// Seat height for a *spawn/reseat* at `(x, z)` — the topmost surface (ray from
/// high above), for placing a character that isn't already on the map.
fn ground_at(x: f32, z: f32) -> f32 {
    ground_below(x, z, 1_000.0)
}

/// Seat height beneath `(x, z)`, cast down from `from_y`. Prefers the real map
/// mesh; falls back to the flat terrain field when the map asset isn't loaded
/// (tests / missing asset). This map is a 3D level, so a *moving* character must
/// seat relative to its current height (`current_y + STEP_UP`) rather than the
/// topmost surface, or it snaps onto ceilings/arches/pillar tops.
fn ground_below(x: f32, z: f32, from_y: f32) -> f32 {
    physics::ground_height(x, z, from_y).unwrap_or_else(|| terrain::height(x, z))
        + terrain::PLAYER_FEET_OFFSET
}


/// A cast spell on its way to its targets (carried by projectiles).
#[derive(Debug, Clone)]
pub struct Payload {
    pub caster: PlayerId,
    pub spell_id: u8,
    pub spell: SpellStats,
    /// The caster's outgoing damage multiplier at release.
    pub dealt_mult: f32,
}

/// Radius of a Movement spell's effect where it lands.
const MOVEMENT_IMPACT_RADIUS: f32 = 3.0;

/// Damage (per type, through resistances/defense) + debuffs from `payload` on
/// an enemy, crediting the caster.
fn land_on_enemy(payload: &Payload, enemy: &mut ServerEnemy, now: f64) {
    for &(ty, amount) in &payload.spell.damage {
        let dealt = (amount as f32 * payload.dealt_mult).round() as i32;
        enemy.take_hit(ty, dealt, payload.caster);
    }
    for effect in &payload.spell.enemy_effects {
        enemy.statuses.apply(effect, Some(payload.caster), payload.spell_id, now);
    }
    if payload.spell.hits_enemies() {
        enemy.provoked_by = Some(payload.caster);
        enemy.last_attacker = Some(payload.caster);
    }
}

/// A queued player action, applied at the start of the next tick (actions
/// from every client are batched and applied in arrival order).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    BeginCast { spell_id: u8 },
    ReleaseCast { spell_id: u8, aim: Vec3 },
}

/// Slack on the cast-time check, so network jitter between `BeginCast` and
/// `ReleaseCast` doesn't reject a legitimate cast.
const CAST_TOLERANCE: f32 = 0.2;

pub struct World {
    pub tick: u64,
    /// Server clock (seconds of simulated time).
    pub time: f64,
    /// Actions queued since the last tick, in arrival order.
    actions: Vec<(PlayerId, Action)>,
    players: HashMap<PlayerId, ServerPlayer>,
    enemies: Vec<ServerEnemy>,
    loot: Vec<ServerLoot>,
    next_loot_id: u32,
    projectiles: Vec<ServerProjectile>,
    next_projectile_id: u32,
    /// Combat events produced during the last `step`, drained by the transport.
    events: Vec<ServerMessage>,
    /// Static prop collision footprints (buildings, trees, rocks), shared with
    /// the client via `common::obstacles`. Built once at startup.
    obstacles: Vec<obstacles::Footprint>,
    /// Next id for a runtime-spawned enemy (boss adds).
    next_enemy_id: u32,
}

/// The live dungeon population (see `dungeon.rs` for the layout): the training
/// dummy by the spawn, every mob pack along the route, and the three bosses.
/// Seated on the floor beneath each spot (cast from just above floor level, so
/// tall pillars/towers overhead never catch the ray).
fn spawn_enemies() -> Vec<ServerEnemy> {
    let seat = |(x, z): (f32, f32)| Vec3::new(x, ground_below(x, z, 5.0), z);
    let mut out = vec![ServerEnemy::new(1, EnemyKind::Dummy, seat(dungeon::DUMMY))];
    for &(x, z, kind) in dungeon::MOBS {
        let id = out.len() as u32 + 1;
        let mut e = ServerEnemy::new(id, kind, seat((x, z)));
        // Stagger so a pack doesn't strike in perfect unison.
        e.attack_cd = 0.4 * (id % 3) as f32;
        out.push(e);
    }
    for (kind, at) in dungeon::BOSSES {
        let id = out.len() as u32 + 1;
        out.push(ServerEnemy::new(id, kind, seat(at)));
    }
    out
}

/// A few flat-terrain camps for the enemy behaviour tests (the live game uses
/// the dungeon population in `spawn_enemies`).
#[cfg(test)]
fn enemy_camps() -> Vec<ServerEnemy> {
    use EnemyKind::*;
    // (x, z, kind) — a few grouped camps.
    let placements: &[(f32, f32, EnemyKind)] = &[
        (-18.0, 0.0, Grunt),
        (-15.0, 6.0, Grunt),
        (-15.0, -6.0, Runner),
        (22.0, -10.0, Brute),
        (26.0, -6.0, Grunt),
        (25.0, -14.0, Grunt),
        (2.0, 40.0, Runner),
        (6.0, 44.0, Runner),
        (-2.0, 45.0, Runner),
    ];
    placements
        .iter()
        .enumerate()
        .map(|(i, &(x, z, kind))| {
            let pos = Vec3::new(x, ground_at(x, z), z);
            let mut e = ServerEnemy::new(i as u32 + 1, kind, pos);
            // Stagger so a camp doesn't strike in perfect unison.
            e.attack_cd = 0.4 * (i % 3) as f32;
            e
        })
        .collect()
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        Self {
            tick: 0,
            time: 0.0,
            actions: Vec::new(),
            players: HashMap::new(),
            enemies: spawn_enemies(),
            next_enemy_id: 10_000,
            loot: Vec::new(),
            next_loot_id: 1,
            projectiles: Vec::new(),
            next_projectile_id: 1,
            events: Vec::new(),
            // Procedural props disabled on the real map (they floated at the old
            // terrain height); no footprints, so nothing invisible blocks players.
            obstacles: Vec::new(),
        }
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    pub fn player(&self, id: PlayerId) -> Option<&ServerPlayer> {
        self.players.get(&id)
    }

    /// Spawn a player inside the map structure and return their starting
    /// position. Players fan out slightly around the interior spawn so they
    /// don't stack; `ground_at` seats them on the floor.
    pub fn add_player(&mut self, id: PlayerId, name: String, class: Class) -> Vec3 {
        let angle = id as f32 * 1.7;
        let (sx, sz) = (SPAWN_X + angle.cos() * 2.0, SPAWN_Z + angle.sin() * 2.0);
        let pos = Vec3::new(sx, ground_at(sx, sz), sz);
        self.players
            .insert(id, ServerPlayer::new(id, name, class, pos));
        pos
    }

    pub fn remove_player(&mut self, id: PlayerId) {
        self.players.remove(&id);
    }

    /// Record the latest movement input for a player (applied on `step`).
    pub fn set_input(&mut self, id: PlayerId, input: InputCommand) {
        if let Some(player) = self.players.get_mut(&id) {
            player.latest_input = input;
        }
    }

    /// Queue an action; it's applied at the start of the next `step`.
    pub fn queue_action(&mut self, id: PlayerId, action: Action) {
        self.actions.push((id, action));
    }

    /// Apply queued actions in arrival order, each validated against the state
    /// at that moment (so e.g. a cast from a player killed earlier in the batch
    /// is rejected).
    pub fn apply_actions(&mut self) {
        for (id, action) in std::mem::take(&mut self.actions) {
            match action {
                Action::BeginCast { spell_id } => self.begin_cast(id, spell_id),
                Action::ReleaseCast { spell_id, aim } => self.release_cast(id, spell_id, aim),
            }
        }
    }

    /// Start a cast-time spell: checked now (alive, not stunned, off cooldown,
    /// affordable); cost is paid on release.
    fn begin_cast(&mut self, id: PlayerId, spell_id: u8) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let Some(spell) = p.spell(spell_id) else {
            return;
        };
        if spell.cast_time <= 0.0
            || p.health.is_dead()
            || p.statuses.stunned()
            || p.cooldowns.get(&spell_id).copied().unwrap_or(0.0) > 0.0
            || p.resource < spell.cost
        {
            return;
        }
        p.casting = Some((spell_id, 0.0));
    }

    /// The spell goes off toward `aim`. Instant spells fire right away; a
    /// cast-time spell needs a matching `BeginCast` that has run its cast time.
    fn release_cast(&mut self, id: PlayerId, spell_id: u8, aim: Vec3) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let Some(spell) = p.spell(spell_id) else {
            return;
        };
        if p.health.is_dead() || p.statuses.stunned() {
            return;
        }
        if spell.cast_time > 0.0 {
            match p.casting {
                Some((s, elapsed)) if s == spell_id && elapsed + CAST_TOLERANCE >= spell.cast_time => {
                    p.casting = None;
                }
                _ => return, // no cast started, wrong spell, or released too early
            }
        }
        self.try_cast(id, spell_id, spell, aim);
    }

    /// Spellbook changes from the client. Returns the reply to send it (the
    /// updated spellbook, or why the change was refused).
    pub fn set_specialization(&mut self, id: PlayerId, spec: Specialization) -> Option<ServerMessage> {
        let p = self.players.get_mut(&id)?;
        Some(match p.set_specialization(spec) {
            Ok(()) => p.spellbook(),
            Err(reason) => ServerMessage::SpellRejected { reason },
        })
    }

    pub fn save_spell(&mut self, id: PlayerId, spell_id: Option<u8>, design: SpellDesign) -> Option<ServerMessage> {
        let p = self.players.get_mut(&id)?;
        Some(match p.save_spell(spell_id, design) {
            Ok(_) => p.spellbook(),
            Err(reason) => ServerMessage::SpellRejected { reason },
        })
    }

    pub fn delete_spell(&mut self, id: PlayerId, spell_id: u8) -> Option<ServerMessage> {
        let p = self.players.get_mut(&id)?;
        p.delete_spell(spell_id);
        Some(p.spellbook())
    }

    pub fn move_spell(&mut self, id: PlayerId, spell_id: u8, up: bool) -> Option<ServerMessage> {
        let p = self.players.get_mut(&id)?;
        p.move_spell(spell_id, up);
        Some(p.spellbook())
    }

    pub fn spellbook(&self, id: PlayerId) -> Option<ServerMessage> {
        self.players.get(&id).map(|p| p.spellbook())
    }

    fn try_cast(&mut self, caster_id: PlayerId, spell_id: u8, spell: SpellStats, aim: Vec3) {
        let (pos, ready, resource, dealt_mult) = {
            let Some(p) = self.players.get(&caster_id) else {
                return;
            };
            (
                p.position,
                p.cooldowns.get(&spell_id).copied().unwrap_or(0.0) <= 0.0,
                p.resource,
                p.statuses.damage_dealt_mult(),
            )
        };
        if !ready || resource < spell.cost {
            return; // on cooldown or not enough resource — server rejects it
        }
        if let Some(p) = self.players.get_mut(&caster_id) {
            p.resource -= spell.cost;
            p.cooldowns.insert(spell_id, spell.cooldown);
        }

        // Horizontal direction toward the aim point (cones, movement); +Z if
        // the aim is right on top of us.
        let flat = Vec3::new(aim.x - pos.x, 0.0, aim.z - pos.z);
        let aim_dir = if flat.length() > 0.001 {
            flat.normalized()
        } else {
            Vec3::new(0.0, 0.0, 1.0)
        };
        let payload = Payload {
            caster: caster_id,
            spell_id,
            spell,
            dealt_mult,
        };

        match payload.spell.kind {
            SpellKind::Projectile => {
                let origin = pos.add(Vec3::new(0.0, 1.2, 0.0));
                let to_aim = aim.sub(origin);
                let dir = if to_aim.length() > 0.001 { to_aim.normalized() } else { aim_dir };
                let id = self.next_projectile_id;
                self.next_projectile_id += 1;
                let life = payload.spell.range / PROJECTILE_SPEED;
                self.projectiles.push(ServerProjectile {
                    id,
                    owner: caster_id,
                    origin,
                    spawn_time: self.time,
                    position: origin,
                    velocity: dir.scale(PROJECTILE_SPEED),
                    payload,
                    life,
                });
            }
            SpellKind::Area => {
                let r = payload.spell.range;
                self.apply_payload_area(&payload, pos, r, None, true);
            }
            SpellKind::Cone => {
                let r = payload.spell.range;
                let half = payload.spell.half_angle;
                self.apply_payload_area(&payload, pos, r, Some((aim_dir, half)), false);
            }
            SpellKind::Movement => {
                // Sweep the character capsule toward the aim so it stops at
                // walls, then the spell lands around where we end up.
                let delta = aim_dir.scale(payload.spell.range);
                let (landing, _) = physics::move_character(pos, delta, obstacles::PLAYER_RADIUS, 0.5);
                let landing = {
                    let p = self.players.get_mut(&caster_id).expect("caster exists");
                    p.position = landing;
                    clamp_to_world(&mut p.position);
                    p.position
                };
                self.apply_payload_area(&payload, landing, MOVEMENT_IMPACT_RADIUS, None, true);
            }
        }
    }

    /// Land a spell on everything in a circle (or cone, `(dir, half_angle)`)
    /// around `origin`: damage + debuffs on enemies, healing + buffs on allies
    /// (the caster included when `include_caster`).
    fn apply_payload_area(
        &mut self,
        payload: &Payload,
        origin: Vec3,
        range: f32,
        cone: Option<(Vec3, f32)>,
        include_caster: bool,
    ) {
        let in_shape = |pos: Vec3, reach: f32| -> bool {
            let to = Vec3::new(pos.x - origin.x, 0.0, pos.z - origin.z);
            if to.length() > range + reach {
                return false;
            }
            match cone {
                Some((dir, half)) if to.length() > 0.01 => {
                    let d = to.normalized();
                    d.x * dir.x + d.z * dir.z >= half.cos()
                }
                _ => true,
            }
        };
        if payload.spell.hits_allies() {
            let allies: Vec<PlayerId> = self
                .players
                .values()
                .filter(|p| !p.health.is_dead())
                .filter(|p| p.id != payload.caster || include_caster)
                .filter(|p| p.id == payload.caster || in_shape(p.position, 0.0))
                .map(|p| p.id)
                .collect();
            for id in allies {
                self.land_on_player(payload, id);
            }
        }
        if payload.spell.hits_enemies() {
            let now = self.time;
            for enemy in self.enemies.iter_mut().filter(|e| !e.health.is_dead()) {
                if in_shape(enemy.position, enemy.body_reach()) {
                    land_on_enemy(payload, enemy, now);
                }
            }
        }
    }

    /// Healing + buffs from `payload` on ally `id`.
    fn land_on_player(&mut self, payload: &Payload, id: PlayerId) {
        let now = self.time;
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        if payload.spell.heal > 0 {
            p.health.apply_heal(payload.spell.heal);
            self.events.push(ServerMessage::CombatEvent {
                source: payload.caster,
                target: id,
                ability_id: payload.spell_id,
                amount: payload.spell.heal,
                healing: true,
            });
        }
        for effect in &payload.spell.ally_effects {
            p.statuses.apply(effect, Some(payload.caster), payload.spell_id, now);
        }
    }

    /// A boss died: everyone nearby (and the killer) shares the dungeon credit,
    /// clearing all three grants the dungeon bonus, and the kill is announced
    /// server-wide.
    fn credit_boss_kill(&mut self, killer: PlayerId, kind: EnemyKind, pos: Vec3) {
        let Some(idx) = EnemyKind::BOSSES.iter().position(|&b| b == kind) else {
            return;
        };
        let bit = 1u8 << idx;
        let all = (1u8 << EnemyKind::BOSSES.len()) - 1;
        for p in self.players.values_mut() {
            if p.id != killer && p.position.distance(pos) > BOSS_CREDIT_RADIUS {
                continue;
            }
            p.boss_mask |= bit;
            if p.boss_mask == all && !p.dungeon_done {
                p.dungeon_done = true;
                p.grant_reward(DUNGEON_BONUS_XP, DUNGEON_BONUS_GOLD);
            }
        }
        let by = self
            .players
            .get(&killer)
            .map_or_else(|| "an adventurer".to_string(), |p| p.name.clone());
        self.events.push(ServerMessage::Announcement {
            text: format!("{} has been slain by {by}!", kind.name()),
        });
    }


    /// Advance the whole simulation by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        self.tick += 1;
        self.time += dt as f64;
        let now = self.time;
        // Batched actions from every client, in arrival order.
        self.apply_actions();

        // Movement + cooldown/resource regen. (Disjoint field borrow: `obstacles`
        // and `players` are separate fields, so this is fine.)
        let obstacles = &self.obstacles;
        for player in self.players.values_mut() {
            // Death → respawn: a dead player is frozen until the timer elapses,
            // then returns home at full health. Authoritative, so every client
            // sees the same death and respawn.
            if player.health.is_dead() {
                if player.respawn <= 0.0 {
                    player.respawn = PLAYER_RESPAWN_TIME;
                }
                player.respawn -= dt;
                player.velocity = Vec3::ZERO;
                player.statuses.clear();
                player.casting = None;
                if player.respawn <= 0.0 {
                    player.position = player.home;
                    player.position.y = ground_at(player.position.x, player.position.z);
                    player.health = Health::new(player.class.base_health());
                    player.resource = player.class.resource_max();
                    player.respawn = 0.0;
                }
                continue;
            }

            // World-space movement direction (the client resolves the camera).
            let m = player.latest_input.move_dir.clamp_unit();
            let world = Vec3::new(m.x, 0.0, m.y);
            player.velocity = world.scale(MOVE_SPEED * player.statuses.move_mult());
            // Resolve horizontal intent against the real map (walls/slopes/steps
            // slide the capsule); Y is re-snapped below while movement is still
            // kinematic and gravity-free (see plan: drop the manual snap once the
            // controller owns vertical motion).
            let desired = player.velocity.scale(dt);
            let (moved, _grounded) =
                physics::move_character(player.position, desired, obstacles::PLAYER_RADIUS, 0.5);
            player.position = moved;
            clamp_to_world(&mut player.position);
            // Push out of any static prop the player overlaps (buildings, trees,
            // rocks) — the authoritative counterpart to the client's colliders.
            player.position =
                obstacles::resolve(player.position, obstacles::PLAYER_RADIUS, obstacles);
            // Seat on the floor beneath the character (relative to its current
            // height, so 3D geometry overhead never snaps it up) — the same rule
            // the client predicts with, so the two agree on Y.
            player.position.y =
                ground_below(player.position.x, player.position.z, player.position.y + STEP_UP);

            for cd in player.cooldowns.values_mut() {
                if *cd > 0.0 {
                    *cd = (*cd - dt).max(0.0);
                }
            }
            // An active cast runs its timer; a stun interrupts it.
            if player.statuses.stunned() {
                player.casting = None;
            } else if let Some((_, elapsed)) = &mut player.casting {
                *elapsed += dt;
            }
            let regen = match player.class.resource_kind() {
                ResourceKind::Mana => 12.0,
                ResourceKind::Energy => 20.0,
                ResourceKind::Rage => -4.0, // rage decays out of combat
            };
            // Accumulate fractional regen and apply whole points, so sub-1.0
            // per-tick regen (e.g. mana 12/s * 0.05s = 0.6) isn't truncated away.
            player.resource_accum += regen * dt;
            let step = player.resource_accum as i32; // truncates toward zero
            if step != 0 {
                player.resource_accum -= step as f32;
                player.resource =
                    (player.resource + step).clamp(0, player.class.resource_max());
            }
        }

        // Enemy AI: notice a player in line of sight, chase them through the map
        // (walls/steps via the character controller), melee after a wind-up,
        // and evade home past the leash. Bosses add a telegraphed ground slam,
        // enrage when low, and (the Hollow King) summon adds.
        // Snapshot targetable player positions first so the enemy loop can borrow
        // `self.enemies` mutably without tangling with `self.players`.
        let targets: Vec<(PlayerId, Vec3)> = self
            .players
            .iter()
            .filter(|(_, p)| !p.health.is_dead())
            .map(|(&id, p)| (id, p.position))
            .collect();
        let mut enemy_hits: Vec<(PlayerId, i32)> = Vec::new();
        // (killer, slain kind, death position) — for XP/quest/loot after the loop.
        let mut kills: Vec<(PlayerId, EnemyKind, Vec3)> = Vec::new();
        // Positions of bosses that summon adds this tick.
        let mut summons: Vec<Vec3> = Vec::new();
        let adds_alive = self
            .enemies
            .iter()
            .any(|e| e.transient && !e.health.is_dead());
        let eye = Vec3::new(0.0, 1.0, 0.0);
        for enemy in self.enemies.iter_mut() {
            // Dead → credit the killer; the corpse is removed after the loop
            // (enemies don't respawn — a cleared dungeon stays cleared).
            if enemy.health.is_dead() {
                if let Some(killer) = enemy.last_attacker.take() {
                    kills.push((killer, enemy.kind, enemy.position));
                }
                continue;
            }
            // Stunned: frozen in place, any telegraphed attack interrupted.
            if enemy.statuses.stunned() {
                enemy.windup = 0.0;
                enemy.slam_windup = 0.0;
                continue;
            }

            let home_dist = dist_xz(enemy.position, enemy.home);
            if home_dist > enemy.kind.leash_range() {
                enemy.evading = true;
            }
            // Getting hit pulls the enemy onto its attacker (from any range,
            // even unseen) unless it's already busy with a living target.
            // Evading enemies ignore it until they're home.
            let provoked = enemy.provoked_by.take();
            let has_target = enemy.target.is_some_and(|t| targets.iter().any(|&(id, _)| id == t));
            if let Some(attacker) = provoked {
                if !enemy.evading && !has_target && targets.iter().any(|&(id, _)| id == attacker) {
                    enemy.target = Some(attacker);
                }
            }
            // Keep fighting the current target while it lives; otherwise pick
            // the nearest player we can actually see within aggro range.
            if enemy.evading {
                enemy.target = None;
            } else if !enemy.target.is_some_and(|t| targets.iter().any(|&(id, _)| id == t)) {
                enemy.target = targets
                    .iter()
                    .map(|&(id, pos)| (id, pos, dist_xz(pos, enemy.position)))
                    .filter(|&(_, pos, d)| {
                        d < enemy.kind.aggro_range()
                            && physics::line_of_sight(enemy.position.add(eye), pos.add(eye))
                    })
                    .min_by(|a, b| a.2.total_cmp(&b.2))
                    .map(|(id, _, _)| id);
            }
            let mut engaged = enemy
                .target
                .and_then(|t| targets.iter().find(|&&(id, _)| id == t))
                .map(|&(id, pos)| (id, pos, dist_xz(pos, enemy.position)));
            // Lost them: beyond the leash distance, or out of aggro range behind
            // a wall (we'd only grind against it) → give up and evade home.
            // (A ranged puller is out of aggro range but in sight, so it holds.)
            if let Some((_, tpos, d)) = engaged {
                let aggro = enemy.kind.aggro_range();
                if d > enemy.kind.leash_range()
                    || (d > aggro
                        && !physics::line_of_sight(enemy.position.add(eye), tpos.add(eye)))
                {
                    enemy.target = None;
                    enemy.evading = true;
                    engaged = None;
                }
            }

            let enraged = enemy.enraged();
            let speed = enemy.kind.speed()
                * if enraged { ENRAGE_SPEED } else { 1.0 }
                * enemy.statuses.move_mult();
            let dealt_mult = enemy.statuses.damage_dealt_mult();
            let scale = |d: i32| (d as f32 * dealt_mult).round() as i32;
            let interval_mul = if enraged { ENRAGE_INTERVAL } else { 1.0 };
            let reach = enemy.body_reach();
            enemy.attack_cd -= dt;
            if let Some((tid, tpos, d)) = engaged {
                enemy.yaw = (tpos.x - enemy.position.x).atan2(tpos.z - enemy.position.z);

                // Summon adds once per engagement when crossing the threshold.
                if let Some(f) = enemy.kind.summon_below() {
                    let low = (enemy.health.current as f32) < f * enemy.health.max as f32;
                    if low && !enemy.summoned && !adds_alive {
                        enemy.summoned = true;
                        summons.push(enemy.position);
                    }
                }

                // Boss slam: rooted during the (telegraphed) wind-up, then hits
                // every living player in the radius.
                if let Some(slam) = enemy.kind.slam() {
                    if enemy.slam_windup > 0.0 {
                        enemy.slam_windup -= dt;
                        if enemy.slam_windup <= 0.0 {
                            for &(pid, ppos) in &targets {
                                if dist_xz(ppos, enemy.position) <= slam.radius {
                                    enemy_hits.push((pid, scale(slam.damage)));
                                }
                            }
                        }
                        continue;
                    }
                    enemy.slam_cd -= dt;
                    if enemy.slam_cd <= 0.0 && d <= slam.radius + 4.0 {
                        enemy.slam_windup = slam.windup;
                        enemy.slam_cd = slam.interval * interval_mul;
                        enemy.windup = 0.0;
                        continue;
                    }
                }

                // Chase until within stopping distance.
                if d > ENEMY_STOP + reach {
                    let dir = Vec3::new(tpos.x - enemy.position.x, 0.0, tpos.z - enemy.position.z)
                        .normalized();
                    enemy.position = walk_enemy(enemy.position, dir, speed * dt);
                }
                // Melee: wind up (telegraph), then land the hit if still in range.
                // The training dummy is passive — it never winds up.
                if d <= ENEMY_ATTACK_RANGE + reach && enemy.kind != EnemyKind::Dummy {
                    if enemy.windup > 0.0 {
                        enemy.windup -= dt;
                        if enemy.windup <= 0.0 {
                            enemy_hits.push((tid, scale(enemy.kind.damage())));
                        }
                    } else if enemy.attack_cd <= 0.0 {
                        enemy.windup = ENEMY_WINDUP;
                        enemy.attack_cd = ENEMY_ATTACK_INTERVAL * interval_mul;
                    }
                } else {
                    enemy.windup = 0.0; // target stepped out — drop the telegraph
                }
            } else {
                // Evading / idle: walk back home, then forget the fight (resets
                // boss timers + summons) — keeping HP, so pulls never heal.
                enemy.windup = 0.0;
                enemy.slam_windup = 0.0;
                if home_dist > 0.6 {
                    let (hx, hz) = (enemy.home.x - enemy.position.x, enemy.home.z - enemy.position.z);
                    enemy.yaw = hx.atan2(hz);
                    let dir = Vec3::new(hx, 0.0, hz).normalized();
                    let step = (speed * dt).min(home_dist);
                    let before = enemy.position;
                    enemy.position = walk_enemy(enemy.position, dir, step);
                    // Wedged on geometry on the way home: snap back rather than
                    // grinding against a wall forever.
                    if enemy.evading && dist_xz(before, enemy.position) < step * 0.1 {
                        enemy.position = enemy.home;
                    }
                } else if enemy.evading {
                    enemy.end_fight();
                } else if enemy.kind == EnemyKind::Dummy && enemy.health.current < enemy.health.max {
                    // The training dummy alone resets itself when left alone.
                    enemy.reset_encounter();
                }
            }
        }
        // Enemies die for good: drop dead ones (their kill was credited
        // above), then spawn any new summons around their boss.
        self.enemies.retain(|e| !e.health.is_dead());
        for at in summons {
            for i in 0..SUMMON_COUNT {
                let a = i as f32 * std::f32::consts::TAU / SUMMON_COUNT as f32;
                let pos = walk_enemy(at, Vec3::new(a.cos(), 0.0, a.sin()), 3.0);
                let mut add = ServerEnemy::new(self.next_enemy_id, EnemyKind::Runner, pos);
                add.transient = true;
                self.next_enemy_id += 1;
                self.enemies.push(add);
            }
        }
        // Apply accumulated enemy melee damage to players.
        for (tid, dmg) in enemy_hits {
            if let Some(p) = self.players.get_mut(&tid) {
                if !p.health.is_dead() {
                    p.take_damage(PowerType::Power, dmg); // enemy melee/slams are Power
                }
            }
        }
        // Award kills: XP + quest progress to the killer, and drop loot at the
        // body (gold comes from picking that up, not directly from the kill).
        for (killer, kind, pos) in kills {
            if kind.is_boss() {
                self.credit_boss_kill(killer, kind, pos);
            }
            if let Some(p) = self.players.get_mut(&killer) {
                p.grant_reward(kind.xp_reward(), 0);
                if !p.quest_done {
                    p.quest_kills += 1;
                    if p.quest_kills >= QUEST_TARGET {
                        p.quest_done = true;
                        p.grant_reward(QUEST_BONUS_XP, QUEST_BONUS_GOLD);
                    }
                }
            }
            let coin_id = self.next_loot_id;
            self.next_loot_id += 1;
            self.loot.push(ServerLoot {
                id: coin_id,
                position: pos,
                kind: LootKind::Coins(kind.gold_reward()),
                life: LOOT_LIFE,
            });
            // Brutes drop a healing potion and bosses three, offset so drops
            // don't overlap.
            let potions = match kind {
                EnemyKind::Brute => 1,
                k if k.is_boss() => 3,
                _ => 0,
            };
            for i in 0..potions {
                let pot_id = self.next_loot_id;
                self.next_loot_id += 1;
                self.loot.push(ServerLoot {
                    id: pot_id,
                    position: Vec3::new(pos.x + 0.9 * (i + 1) as f32, pos.y, pos.z),
                    kind: LootKind::Potion(POTION_HEAL),
                    life: LOOT_LIFE,
                });
            }
        }

        // Loot: tick lifetime + vacuum up any drop a living player is standing on.
        let existing = std::mem::take(&mut self.loot);
        let mut kept = Vec::with_capacity(existing.len());
        for mut drop in existing {
            drop.life -= dt;
            if drop.life <= 0.0 {
                continue; // despawned
            }
            let taker = self
                .players
                .values()
                .find(|p| {
                    !p.health.is_dead()
                        && p.position.distance(drop.position) <= LOOT_PICKUP_RADIUS
                })
                .map(|p| p.id);
            if let Some(tid) = taker {
                if let Some(p) = self.players.get_mut(&tid) {
                    match drop.kind {
                        LootKind::Coins(g) => p.gold += g,
                        LootKind::Potion(h) => {
                            p.health.apply_heal(h);
                        }
                    }
                }
                // consumed — don't keep it
            } else {
                kept.push(drop);
            }
        }
        self.loot = kept;

        // Status effects: advance timers and apply HoT/DoT ticks. Player ticks
        // emit a CombatEvent so the client shows a floating number; enemy ticks
        // show via the HP diff.
        let mut tick_events = Vec::new();
        for player in self.players.values_mut() {
            if player.health.is_dead() {
                player.statuses.clear();
                continue;
            }
            for t in player.statuses.tick(dt, now) {
                let amount = match t.ty {
                    None => {
                        player.health.apply_heal(t.amount);
                        t.amount
                    }
                    Some(ty) => player.take_damage(ty, t.amount),
                };
                tick_events.push(ServerMessage::CombatEvent {
                    source: t.source.unwrap_or(player.id),
                    target: player.id,
                    ability_id: t.spell_id,
                    amount,
                    healing: t.ty.is_none(),
                });
            }
        }
        self.events.extend(tick_events);
        for enemy in self.enemies.iter_mut() {
            if enemy.health.is_dead() {
                enemy.statuses.clear();
                continue;
            }
            for t in enemy.statuses.tick(dt, now) {
                match (t.ty, t.source) {
                    (None, _) => enemy.health.apply_heal(t.amount),
                    (Some(ty), Some(src)) => enemy.take_hit(ty, t.amount, src),
                    (Some(_), None) => enemy.health.apply_damage(t.amount),
                }
            }
        }

        // Projectiles: integrate, expire, and resolve hits.
        let mut survivors = Vec::with_capacity(self.projectiles.len());
        let mut projectiles = std::mem::take(&mut self.projectiles);
        for mut proj in projectiles.drain(..) {
            proj.position = proj.position.add(proj.velocity.scale(dt));
            proj.life -= dt;

            // Allies (other players) only stop a projectile that has
            // something for them (healing/buffs); enemies only one that has
            // damage/debuffs. The first thing it hits consumes it.
            let ally_hit = if proj.payload.spell.hits_allies() {
                self.players
                    .values()
                    .filter(|p| p.id != proj.owner && !p.health.is_dead())
                    .find(|p| {
                        p.position.add(Vec3::new(0.0, 1.0, 0.0)).distance(proj.position)
                            <= PLAYER_HIT_RADIUS + 0.4
                    })
                    .map(|p| p.id)
            } else {
                None
            };
            if let Some(id) = ally_hit {
                self.land_on_player(&proj.payload, id);
                continue;
            }
            if proj.payload.spell.hits_enemies() {
                let enemy_hit = self.enemies.iter_mut().filter(|e| !e.health.is_dead()).find(|e| {
                    e.position.add(Vec3::new(0.0, 1.0, 0.0)).distance(proj.position)
                        <= ENEMY_HIT_RADIUS + 0.4 + e.body_reach()
                });
                if let Some(enemy) = enemy_hit {
                    land_on_enemy(&proj.payload, enemy, now);
                    continue;
                }
            }

            if proj.life > 0.0 {
                survivors.push(proj);
            }
        }
        self.projectiles = survivors;
    }

    /// The replicated view of the world. Positions/angles are quantized so
    /// sub-centimetre jitter doesn't count as a change in the diffs.
    pub fn world_state(&self) -> WorldState {
        let qa = |a: f32| (a * 100.0).round() / 100.0;
        let mut state = WorldState {
            players: self
                .players
                .values()
                .map(|p| PlayerSnapshot {
                    id: p.id,
                    position: p.position.quantized(),
                    velocity: p.velocity.quantized(),
                    yaw: qa(p.yaw),
                    health: p.health,
                    class: p.class,
                    resource: p.resource,
                    xp: p.xp,
                    level: p.level,
                    gold: p.gold,
                    quest: QuestSnapshot {
                        target: QUEST_TARGET,
                        progress: p.quest_kills,
                        completed: p.quest_done,
                        bosses_slain: p.boss_mask.count_ones(),
                        bosses_total: EnemyKind::BOSSES.len() as u32,
                    },
                    statuses: p.statuses.snapshot(),
                })
                .collect(),
            enemies: self
                .enemies
                .iter()
                .filter(|e| !e.health.is_dead())
                .map(|e| EnemySnapshot {
                    id: e.id,
                    kind: e.kind,
                    position: e.position.quantized(),
                    yaw: qa(e.yaw),
                    health: e.health,
                    winding_up: e.windup > 0.0 || e.slam_windup > 0.0,
                    statuses: e.statuses.snapshot(),
                })
                .collect(),
            loot: self
                .loot
                .iter()
                .map(|l| LootSnapshot {
                    id: l.id,
                    position: l.position.quantized(),
                    kind: l.kind,
                })
                .collect(),
            projectiles: self
                .projectiles
                .iter()
                .map(|p| ProjectileSnapshot {
                    id: p.id,
                    owner: p.owner,
                    origin: p.origin,
                    velocity: p.velocity,
                    spawn_time: p.spawn_time,
                    power: p.payload.spell.primary(),
                })
                .collect(),
        };
        state.players.sort_by_key(|p| p.id); // HashMap order isn't stable
        state
    }

    /// Take the combat events accumulated since the last drain.
    pub fn drain_events(&mut self) -> Vec<ServerMessage> {
        std::mem::take(&mut self.events)
    }
}

fn clamp_to_world(p: &mut Vec3) {
    p.x = p.x.clamp(-WORLD_BOUND, WORLD_BOUND);
    p.z = p.z.clamp(-WORLD_BOUND, WORLD_BOUND);
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / SERVER_TICK_HZ as f32;

    // Starter spellbook ids (`starter_spells` order).
    const FIREBALL: u8 = 1; // Projectile + Fire
    const FROST_NOVA: u8 = 2; // Area + Frost
    const CLEAVE: u8 = 3; // Cone + Power
    const HOLY_NOVA: u8 = 4; // Area + Holy
    const CHARGE: u8 = 5; // Movement + Power
    const GUARDIAN: u8 = 7; // Area + Defense
    const WHIRLWIND: u8 = 8; // Area + Power

    /// Cast spell `spell_id` at `aim` the way a client does: `BeginCast`, wait
    /// out the cast time, then `ReleaseCast` (instants just release).
    fn cast(world: &mut World, id: PlayerId, spell_id: u8, aim: Vec3) {
        let cast_time = world.player(id).unwrap().spell(spell_id).map_or(0.0, |s| s.cast_time);
        if cast_time > 0.0 {
            world.queue_action(id, Action::BeginCast { spell_id });
            world.apply_actions();
            for _ in 0..(cast_time / DT).ceil() as usize {
                world.step(DT);
            }
        }
        world.queue_action(id, Action::ReleaseCast { spell_id, aim });
        world.apply_actions();
    }

    /// A flat test world with no dungeon population and one player at the
    /// origin; returns it and the origin.
    fn arena(class: Class) -> (World, Vec3) {
        let mut world = World::new();
        world.enemies.clear();
        world.add_player(1, "Caster".into(), class);
        let o = Vec3::new(0.0, ground_at(0.0, 0.0), 0.0);
        world.players.get_mut(&1).unwrap().position = o;
        (world, o)
    }

    /// A passive target dummy of `kind` at (x, z); returns its index.
    fn target_at(world: &mut World, kind: EnemyKind, x: f32, z: f32) -> usize {
        let id = 900 + world.enemies.len() as u32;
        world.enemies.push(ServerEnemy::new(id, kind, Vec3::new(x, ground_at(x, z), z)));
        world.enemies.len() - 1
    }

    /// An aim point 5 m ahead (+Z) of a player.
    fn ahead(world: &World, id: PlayerId) -> Vec3 {
        world.player(id).unwrap().position.add(Vec3::new(0.0, 0.0, 5.0))
    }

    /// A world seeded with the enemy camps (live spawning is disabled — see
    /// `spawn_enemies`), for the enemy-behaviour tests.
    fn world_with_enemies() -> World {
        let mut world = World::new();
        world.enemies = enemy_camps();
        world
    }

    #[test]
    fn player_moves_forward() {
        let mut world = World::new();
        world.add_player(1, "A".into(), Class::Warrior);
        let start = world.player(1).unwrap().position;

        let mut input = InputCommand::default();
        input.move_dir = Vec2::new(0.0, 1.0); // full forward (+Z)
        world.set_input(1, input);

        for _ in 0..20 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        let end = world.player(1).unwrap().position;
        assert!(end.distance(start) > 5.0, "player should have moved ~7 m/s");
    }

    #[test]
    fn player_pushed_out_of_building() {
        let mut world = World::new();
        // Props are disabled live (they floated on the real map); seed them here
        // so this still exercises the step→resolve integration.
        world.obstacles = obstacles::static_footprints();
        world.add_player(1, "A".into(), Class::Warrior);
        // Drop the player at the centre of the first house (world -14, 6).
        world.players.get_mut(&1).unwrap().position =
            Vec3::new(-14.0, ground_at(-14.0, 6.0), 6.0);

        world.step(1.0 / SERVER_TICK_HZ as f32);
        let pos = world.player(1).unwrap().position;

        // Pushed clear of the house centre...
        let d = ((pos.x + 14.0).powi(2) + (pos.z - 6.0).powi(2)).sqrt();
        assert!(d > 1.0, "player was not pushed out of the house: d={d}");
        // ...and no longer overlapping any static footprint (resolve is a no-op).
        let fps = obstacles::static_footprints();
        let cleared = obstacles::resolve(pos, obstacles::PLAYER_RADIUS, &fps);
        let residual = ((cleared.x - pos.x).powi(2) + (cleared.z - pos.z).powi(2)).sqrt();
        assert!(residual < 1e-2, "player still overlapping after step (residual={residual})");
    }

    #[test]
    fn cleave_hits_cone_in_front_only() {
        let (mut world, o) = arena(Class::Warrior);
        let front = target_at(&mut world, EnemyKind::Dummy, 4.0, 0.0);
        let back = target_at(&mut world, EnemyKind::Dummy, -4.0, 0.0);
        let hp = world.enemies[front].health.current;
        cast(&mut world, 1, CLEAVE, Vec3::new(10.0, o.y, 0.0)); // aim +X
        assert!(world.enemies[front].health.current < hp, "in front of the cone: hit");
        assert_eq!(world.enemies[back].health.current, hp, "behind the caster: untouched");
    }

    #[test]
    fn cone_width_is_tunable() {
        let (mut world, o) = arena(Class::Warrior);
        // 45° off the aim line, 4 m out: inside the default ±70° cone.
        let side = target_at(&mut world, EnemyKind::Dummy, 2.83, 2.83);
        let hp = world.enemies[side].health.current;
        let mut narrow = SpellDesign::new(SpellKind::Cone, &[PowerType::Power]);
        narrow.tuning.set(TuneStat::Width, -6); // ±25°, refunds 6 points
        narrow.tuning.set(TuneStat::Instant, 6);
        assert!(matches!(world.save_spell(1, None, narrow), Some(ServerMessage::Spellbook { .. })));
        let narrow_id = *world.player(1).unwrap().spells.keys().last().unwrap();
        cast(&mut world, 1, narrow_id, Vec3::new(10.0, o.y, 0.0));
        assert_eq!(world.enemies[side].health.current, hp, "outside the narrow cone");
        cast(&mut world, 1, CLEAVE, Vec3::new(10.0, o.y, 0.0));
        assert!(world.enemies[side].health.current < hp, "inside the default cone");
    }

    #[test]
    fn charge_moves_toward_aim() {
        let (mut world, o) = arena(Class::Warrior);
        let range = world.player(1).unwrap().spell(CHARGE).unwrap().range;
        cast(&mut world, 1, CHARGE, Vec3::new(10.0, o.y, 0.0)); // aim +X
        let p = world.player(1).unwrap().position;
        assert!(p.x > 0.5 && p.x <= range + 0.01, "moved toward the aim, bounded by range (x={})", p.x);
    }

    #[test]
    fn fireball_burns_enemy() {
        let (mut world, o) = arena(Class::Mage);
        let t = target_at(&mut world, EnemyKind::Dummy, 0.0, 10.0);
        let start = world.enemies[t].health.current;
        let instant = world.player(1).unwrap().spell(FIREBALL).unwrap().total_damage();
        cast(&mut world, 1, FIREBALL, Vec3::new(0.0, o.y + 1.0, 10.0));
        let mut burned = false;
        for _ in 0..100 {
            world.step(DT);
            burned |= world.enemies[t].statuses.has(StatusKind::Burn);
        }
        assert!(burned, "fireball should leave a burn");
        let lost = start - world.enemies[t].health.current;
        assert!(lost > instant, "burn adds damage beyond the hit (lost {lost}, hit {instant})");
        assert!(!world.enemies[t].statuses.has(StatusKind::Burn), "burn expired");
    }

    #[test]
    fn frost_nova_slows_enemies() {
        let (mut world, _) = arena(Class::Mage);
        let t = target_at(&mut world, EnemyKind::Grunt, 2.0, 0.0);
        cast(&mut world, 1, FROST_NOVA, Vec3::new(0.0, 0.0, 5.0));
        assert!(world.enemies[t].statuses.has(StatusKind::Chilled));
        assert!(world.enemies[t].statuses.move_mult() < 0.8, "chilled enemies are slowed");
    }

    #[test]
    fn holy_nova_heals_nearby_allies_not_far_ones() {
        let (mut world, o) = arena(Class::Priest);
        world.add_player(2, "Near".into(), Class::Warrior);
        world.add_player(3, "Far".into(), Class::Warrior);
        world.players.get_mut(&2).unwrap().position = o.add(Vec3::new(2.0, 0.0, 0.0));
        world.players.get_mut(&3).unwrap().position = o.add(Vec3::new(40.0, 0.0, 0.0));
        for id in 1..=3 {
            world.players.get_mut(&id).unwrap().health.apply_damage(50);
        }
        let hp = |w: &World, id| w.player(id).unwrap().health.current;
        let (h1, h2, h3) = (hp(&world, 1), hp(&world, 2), hp(&world, 3));
        cast(&mut world, 1, HOLY_NOVA, Vec3::new(0.0, 0.0, 5.0));
        assert!(hp(&world, 1) > h1, "heals the caster");
        assert!(hp(&world, 2) > h2, "heals an ally in the area");
        assert_eq!(hp(&world, 3), h3, "doesn't reach a far ally");
    }

    #[test]
    fn players_are_allies_damage_never_hits_them() {
        let (mut world, o) = arena(Class::Warrior);
        world.add_player(2, "Ally".into(), Class::Warrior);
        world.players.get_mut(&2).unwrap().position = o.add(Vec3::new(2.0, 0.0, 0.0));
        let hp = world.player(2).unwrap().health.current;
        cast(&mut world, 1, WHIRLWIND, Vec3::new(0.0, 0.0, 5.0));
        assert_eq!(world.player(2).unwrap().health.current, hp);
    }

    #[test]
    fn guardian_aura_reduces_damage_taken() {
        let (mut world, _) = arena(Class::Warrior);
        cast(&mut world, 1, GUARDIAN, Vec3::new(0.0, 0.0, 5.0));
        let p = world.players.get_mut(&1).unwrap();
        assert!(p.statuses.has(StatusKind::Protected));
        assert!(p.take_damage(PowerType::Fire, 100) < 100, "defense with no damage type covers all");
    }

    #[test]
    fn enemy_resistances_are_per_type() {
        let (mut world, _) = arena(Class::Warrior);
        let t = target_at(&mut world, EnemyKind::BoneColossus, 30.0, 0.0);
        let hp = world.enemies[t].health.current;
        world.enemies[t].take_hit(PowerType::Bleeding, 100, 1);
        assert_eq!(hp - world.enemies[t].health.current, 80, "resists bleeding");
        let hp = world.enemies[t].health.current;
        world.enemies[t].take_hit(PowerType::Fire, 100, 1);
        assert_eq!(hp - world.enemies[t].health.current, 100, "fire hits in full");
    }

    #[test]
    fn spellbook_validates_designs_and_specialization() {
        let (mut world, _) = arena(Class::Mage);
        let mut greedy = SpellDesign::new(SpellKind::Projectile, &[PowerType::Fire]);
        greedy.tuning.set(TuneStat::Instant, 10);
        greedy.tuning.set(TuneStat::CastTime, 4);
        assert!(matches!(world.save_spell(1, None, greedy), Some(ServerMessage::SpellRejected { .. })));
        // Move every point into Power: the Fire spells stop being castable.
        let all_power = Specialization { points: [10, 0, 0, 0, 0, 0] };
        assert!(matches!(world.set_specialization(1, all_power), Some(ServerMessage::Spellbook { .. })));
        assert!(world.player(1).unwrap().spell(FIREBALL).is_none());
        assert!(world.player(1).unwrap().spell(CLEAVE).is_some());
        let too_many = Specialization { points: [10, 1, 0, 0, 0, 0] };
        assert!(matches!(world.set_specialization(1, too_many), Some(ServerMessage::SpellRejected { .. })));
    }

    #[test]
    fn spells_reorder_and_new_ones_go_last() {
        let (mut world, _) = arena(Class::Mage);
        let order = |w: &World| match w.spellbook(1) {
            Some(ServerMessage::Spellbook { spells, .. }) => spells.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            _ => vec![],
        };
        assert_eq!(&order(&world)[..3], &[1, 2, 3]);
        world.move_spell(1, 3, true); // up: swaps with 2
        assert_eq!(&order(&world)[..3], &[1, 3, 2]);
        world.move_spell(1, 1, true); // already first: no-op
        assert_eq!(order(&world)[0], 1);
        world.save_spell(1, None, SpellDesign::new(SpellKind::Cone, &[PowerType::Fire]));
        assert_eq!(*order(&world).last().unwrap(), 9, "new spell appended");
        world.delete_spell(1, 3);
        assert!(!order(&world).contains(&3));
    }

    #[test]
    fn cast_time_spell_needs_begin_and_full_cast() {
        let (mut world, o) = arena(Class::Mage);
        let aim = Vec3::new(0.0, o.y + 1.0, 10.0);
        let release = Action::ReleaseCast { spell_id: FIREBALL, aim };
        world.queue_action(1, release);
        world.step(DT);
        assert!(world.projectiles.is_empty(), "no release without a begin");
        world.queue_action(1, Action::BeginCast { spell_id: FIREBALL });
        for _ in 0..10 {
            world.step(DT);
        }
        world.queue_action(1, release);
        world.step(DT);
        assert!(world.projectiles.is_empty(), "released too early");
        world.queue_action(1, Action::BeginCast { spell_id: FIREBALL });
        for _ in 0..20 {
            world.step(DT);
        }
        world.queue_action(1, release);
        world.step(DT);
        assert_eq!(world.projectiles.len(), 1, "full cast fires");
    }

    #[test]
    fn stun_interrupts_a_cast() {
        let (mut world, o) = arena(Class::Mage);
        world.queue_action(1, Action::BeginCast { spell_id: FIREBALL });
        world.step(DT);
        let daze = StatusEffect { kind: StatusKind::Dazed, duration: 1.0, params: vec![StatusParam::Stun] };
        let now = world.time;
        world.players.get_mut(&1).unwrap().statuses.apply(&daze, None, 0, now);
        for _ in 0..30 {
            world.step(DT);
        }
        world.queue_action(1, Action::ReleaseCast { spell_id: FIREBALL, aim: Vec3::new(0.0, o.y, 10.0) });
        world.step(DT);
        assert!(world.projectiles.is_empty(), "the stun cancelled the cast");
    }

    #[test]
    fn actions_wait_for_the_next_tick() {
        let (mut world, o) = arena(Class::Mage);
        world.queue_action(1, Action::ReleaseCast { spell_id: FROST_NOVA, aim: Vec3::new(0.0, o.y, 5.0) });
        let mana = world.player(1).unwrap().resource;
        assert_eq!(world.player(1).unwrap().resource, mana, "queued, not applied yet");
        world.step(DT);
        assert!(world.player(1).unwrap().resource < mana, "applied at the tick");
    }

    #[test]
    fn spells_recast_without_cooldown() {
        let (mut world, _) = arena(Class::Mage);
        let t = target_at(&mut world, EnemyKind::Dummy, 1.5, 0.0);
        let hp = world.enemies[t].health.current;
        cast(&mut world, 1, WHIRLWIND, Vec3::new(0.0, 0.0, 5.0));
        let after_first = world.enemies[t].health.current;
        cast(&mut world, 1, WHIRLWIND, Vec3::new(0.0, 0.0, 5.0));
        assert!(after_first < hp, "first cast lands");
        assert!(world.enemies[t].health.current < after_first, "immediate recast lands too");
    }

    #[test]
    fn slain_enemy_does_not_respawn() {
        let mut world = world_with_enemies();
        world.add_player(1, "Slayer".into(), Class::Warrior);
        let id = world.enemies[0].id;
        {
            let e = &mut world.enemies[0];
            e.health.apply_damage(e.health.max);
            e.last_attacker = Some(1);
        }
        // Well past every kind's old respawn delay (bosses were 90 s).
        for _ in 0..(120 * SERVER_TICK_HZ) {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        assert!(
            world.enemies.iter().all(|e| e.id != id),
            "a slain enemy must stay gone"
        );
    }

    #[test]
    fn enemy_attacks_player() {
        let mut world = world_with_enemies();
        world.add_player(1, "Victim".into(), Class::Warrior);
        // Stand right next to the first enemy so it engages immediately.
        let epos = world.enemies[0].position;
        {
            let p = world.players.get_mut(&1).unwrap();
            p.position = Vec3::new(epos.x + 1.2, epos.y, epos.z);
            p.home = p.position;
        }
        let start_hp = world.player(1).unwrap().health.current;

        // ~4 s — enough for the wind-up + at least one strike to land.
        for _ in 0..80 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        assert!(
            world.player(1).unwrap().health.current < start_hp,
            "an adjacent enemy should have damaged the player"
        );
    }

    #[test]
    fn ability_damages_enemy() {
        let mut world = world_with_enemies();
        world.add_player(1, "Warrior".into(), Class::Warrior);
        let epos = world.enemies[0].position;
        let start_hp = world.enemies[0].health.current;
        world.players.get_mut(&1).unwrap().position =
            Vec3::new(epos.x + 1.0, epos.y, epos.z);

        // Whirlwind (Area + Power) resolves when the release is applied.
        let aim = ahead(&world, 1);
        cast(&mut world, 1, WHIRLWIND, aim);

        assert!(
            world.enemies[0].health.current < start_hp,
            "whirlwind should have damaged the nearby enemy"
        );
    }

    #[test]
    fn killing_enemy_grants_xp_quest_and_loot() {
        let mut world = world_with_enemies();
        world.add_player(1, "Slayer".into(), Class::Warrior);
        let kind = world.enemies[0].kind;
        // Credit player 1 and drop the enemy to 0 HP.
        {
            let e = &mut world.enemies[0];
            e.health.apply_damage(e.health.max);
            e.last_attacker = Some(1);
        }
        let before_xp = world.player(1).unwrap().xp;
        world.step(1.0 / SERVER_TICK_HZ as f32); // death frame credits the kill
        let p = world.player(1).unwrap();
        assert_eq!(p.xp, before_xp + kind.xp_reward(), "kill should grant XP");
        assert_eq!(p.quest_kills, 1, "kill should advance the quest");
        assert!(
            world
                .loot
                .iter()
                .any(|l| matches!(l.kind, LootKind::Coins(_))),
            "kill should drop coins"
        );
    }

    #[test]
    fn loot_pickup_awards_gold() {
        let mut world = World::new();
        world.add_player(1, "Looter".into(), Class::Mage);
        let ppos = world.player(1).unwrap().position;
        world.loot.push(ServerLoot {
            id: 999,
            position: ppos,
            kind: LootKind::Coins(7),
            life: 10.0,
        });
        let before = world.player(1).unwrap().gold;
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert_eq!(world.player(1).unwrap().gold, before + 7, "coins picked up");
        assert!(world.loot.is_empty(), "loot should be consumed");
    }

    #[test]
    fn basic_melee_hits_enemy_in_front() {
        let mut world = world_with_enemies();
        world.add_player(1, "Puncher".into(), Class::Warrior);
        let epos = world.enemies[0].position;
        let before = world.enemies[0].health.current;
        // Stand 2 m in front of the enemy (−Z) and aim at it.
        world.players.get_mut(&1).unwrap().position =
            Vec3::new(epos.x, epos.y, epos.z - 2.0);
        cast(&mut world, 1, MELEE_SPELL_ID, epos);
        assert!(
            world.enemies[0].health.current < before,
            "melee should damage the enemy in the cone"
        );
    }

    #[test]
    fn xp_rolls_into_levels() {
        let mut world = World::new();
        world.add_player(1, "Leveler".into(), Class::Mage);
        let base_max = world.player(1).unwrap().health.max;
        let p = world.players.get_mut(&1).unwrap();
        let leveled = p.grant_reward(xp_for_next_level(1), 0);
        assert!(leveled, "exactly one level's XP should level us up");
        assert_eq!(p.level, 2);
        assert_eq!(p.xp, 0, "overflow XP should roll into the level");
        assert!(p.health.max > base_max, "level-up should raise max HP");
    }

    #[test]
    fn enemy_leashes_home_without_healing() {
        let mut world = world_with_enemies();
        // Hurt the first enemy and shove it away from home; no players exist,
        // so it should walk back — still hurt.
        let home = world.enemies[0].home;
        {
            let e = &mut world.enemies[0];
            e.health.apply_damage(20);
            e.position = Vec3::new(home.x + 10.0, home.y, home.z);
        }
        for _ in 0..200 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        let e = &world.enemies[0];
        assert!(
            e.position.distance(home) < 1.0,
            "enemy should have leashed back home, at {:?}",
            e.position
        );
        assert!(
            e.health.current < e.health.max,
            "pulling an enemy home must not heal it"
        );
    }

    #[test]
    fn attacked_enemy_pulls_onto_attacker_from_beyond_aggro() {
        let mut world = world_with(EnemyKind::Grunt);
        let far = EnemyKind::Grunt.aggro_range() + 8.0;
        place(&mut world, 1, far, 0.0);
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert!(world.enemies[0].target.is_none(), "too far to notice unprovoked");
        world.enemies[0].take_hit(PowerType::Power, 5, 1);
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert_eq!(world.enemies[0].target, Some(1), "getting hit should pull it");
        let start = world.enemies[0].position;
        for _ in 0..20 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        assert!(
            world.enemies[0].position.distance(start) > 1.0,
            "a pulled enemy should run at its attacker"
        );
    }

    /// A world with a single enemy of `kind` at the origin (flat terrain).
    fn world_with(kind: EnemyKind) -> World {
        let mut world = World::new();
        let pos = Vec3::new(0.0, ground_at(0.0, 0.0), 0.0);
        world.enemies = vec![ServerEnemy::new(1, kind, pos)];
        world
    }

    fn place(world: &mut World, id: PlayerId, x: f32, z: f32) {
        world.add_player(id, format!("P{id}"), Class::Warrior);
        let p = world.players.get_mut(&id).unwrap();
        p.position = Vec3::new(x, ground_at(x, z), z);
        p.home = p.position;
    }

    #[test]
    fn dungeon_population_has_three_bosses_and_mobs() {
        let enemies = spawn_enemies();
        assert_eq!(enemies.len(), 1 + dungeon::MOBS.len() + 3);
        for boss in EnemyKind::BOSSES {
            assert_eq!(enemies.iter().filter(|e| e.kind == boss).count(), 1, "{boss:?}");
        }
        assert!(dungeon::MOBS.len() >= 30, "the dungeon should be well populated");
        let mut ids: Vec<u32> = enemies.iter().map(|e| e.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), enemies.len(), "enemy ids must be unique");
    }

    #[test]
    fn enemy_ignores_player_outside_aggro_range() {
        let mut world = world_with(EnemyKind::Grunt);
        place(&mut world, 1, EnemyKind::Grunt.aggro_range() + 3.0, 0.0);
        let start = world.enemies[0].position;
        for _ in 0..40 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        assert!(world.enemies[0].target.is_none(), "should not have noticed the player");
        assert!(world.enemies[0].position.distance(start) < 0.01, "should not have moved");
    }

    #[test]
    fn boss_slam_hits_players_in_radius_only() {
        let mut world = world_with(EnemyKind::GateWarden);
        let slam = EnemyKind::GateWarden.slam().unwrap();
        place(&mut world, 1, slam.radius - 2.0, 0.0); // inside the slam
        place(&mut world, 2, slam.radius + 3.0, 0.0); // outside it
        world.enemies[0].slam_cd = 0.0;
        let (hp1, hp2) = (world.player(1).unwrap().health.current, world.player(2).unwrap().health.current);
        // Wind-up (telegraphed), then the slam lands.
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert!(world.enemies[0].slam_windup > 0.0, "boss should start winding up a slam");
        let ticks = (slam.windup * SERVER_TICK_HZ as f32).ceil() as usize + 1;
        for _ in 0..ticks {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        assert!(world.player(1).unwrap().health.current < hp1, "slam should hit the near player");
        assert_eq!(world.player(2).unwrap().health.current, hp2, "slam must not reach the far player");
    }

    #[test]
    fn boss_kill_credits_nearby_players_and_announces() {
        let mut world = world_with(EnemyKind::GateWarden);
        place(&mut world, 1, 3.0, 0.0);
        place(&mut world, 2, 20.0, 0.0); // within the credit radius
        place(&mut world, 3, 150.0, 0.0); // far away
        {
            let e = &mut world.enemies[0];
            e.health.apply_damage(e.health.max);
            e.last_attacker = Some(1);
        }
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert_eq!(world.player(1).unwrap().boss_mask, 0b001);
        assert_eq!(world.player(2).unwrap().boss_mask, 0b001, "nearby ally shares credit");
        assert_eq!(world.player(3).unwrap().boss_mask, 0, "far player gets no credit");
        assert!(
            world.drain_events().iter().any(|e| matches!(e,
                ServerMessage::Announcement { text } if text.contains("Gate Warden"))),
            "boss kill should be announced"
        );
        let state = world.world_state();
        let q = state.players.iter().find(|p| p.id == 1).unwrap().quest;
        assert_eq!((q.bosses_slain, q.bosses_total), (1, 3));
    }

    #[test]
    fn clearing_all_bosses_grants_dungeon_bonus() {
        let mut world = world_with(EnemyKind::HollowKing);
        place(&mut world, 1, 3.0, 0.0);
        world.players.get_mut(&1).unwrap().boss_mask = 0b011;
        let gold = world.player(1).unwrap().gold;
        {
            let e = &mut world.enemies[0];
            e.health.apply_damage(e.health.max);
            e.last_attacker = Some(1);
        }
        world.step(1.0 / SERVER_TICK_HZ as f32);
        let p = world.player(1).unwrap();
        assert!(p.dungeon_done, "all three bosses → dungeon cleared");
        assert!(p.gold >= gold + DUNGEON_BONUS_GOLD, "clear bonus gold");
    }

    #[test]
    fn hollow_king_summons_adds_once_and_they_stay_dead() {
        let mut world = world_with(EnemyKind::HollowKing);
        place(&mut world, 1, 3.0, 0.0);
        {
            let e = &mut world.enemies[0];
            e.slam_cd = 999.0; // keep the slam out of the way
            e.health.apply_damage(e.health.max / 2); // below the 60% threshold
        }
        world.step(1.0 / SERVER_TICK_HZ as f32);
        let adds = |w: &World| w.enemies.iter().filter(|e| e.transient).count();
        assert_eq!(adds(&world), SUMMON_COUNT, "should summon its adds");
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert_eq!(adds(&world), SUMMON_COUNT, "only once per engagement");
        // Kill the adds: removed rather than respawned.
        for e in world.enemies.iter_mut().filter(|e| e.transient) {
            e.health.apply_damage(e.health.max);
        }
        world.step(1.0 / SERVER_TICK_HZ as f32);
        assert_eq!(adds(&world), 0, "dead adds are removed");
    }

    #[test]
    fn bone_colossus_enrages_when_low() {
        let mut world = world_with(EnemyKind::BoneColossus);
        assert!(!world.enemies[0].enraged());
        let e = &mut world.enemies[0];
        e.health.apply_damage(e.health.max * 3 / 4);
        assert!(world.enemies[0].enraged(), "below 30% HP it should enrage");
    }

    #[test]
    fn evading_enemy_resets_encounter_at_home() {
        let mut world = world_with(EnemyKind::HollowKing);
        let home = world.enemies[0].home;
        {
            let e = &mut world.enemies[0];
            e.summoned = true;
            e.health.apply_damage(100);
            // Dragged past its leash.
            e.position = Vec3::new(home.x + EnemyKind::HollowKing.leash_range() + 1.0, home.y, home.z);
        }
        for _ in 0..400 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        let e = &world.enemies[0];
        assert!(e.position.distance(home) < 1.0, "should have evaded home");
        assert!(e.health.current < e.health.max, "evading must not heal");
        assert!(!e.summoned && !e.evading, "encounter state reset");
    }

    /// Real-map smoke test (ignored: needs the workspace asset, and switches the
    /// process cwd so the global map loads — run alone with `--ignored`): a
    /// corridor mob notices a player in sight and chases them across the actual
    /// floor, staying seated on it.
    #[test]
    #[ignore]
    fn dungeon_mob_chases_on_real_map() {
        std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/..")).unwrap();
        assert!(physics::ground_height(0.0, 0.0, 5.0).is_some(), "real map should load");
        let mut world = World::new();
        let (gx, gz, _) = dungeon::MOBS[0];
        let idx = world.enemies.iter().position(|e| e.home.x == gx && e.home.z == gz).unwrap();
        let start = world.enemies[idx].position;
        world.add_player(1, "Bait".into(), Class::Warrior);
        let bait = Vec3::new(gx + 8.0, ground_below(gx + 8.0, gz, 5.0), gz);
        world.players.get_mut(&1).unwrap().position = bait;
        for _ in 0..40 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
            // Keep the bait still (no input → no movement anyway).
        }
        let e = &world.enemies[idx];
        let floor = physics::ground_height(e.position.x, e.position.z, e.position.y).unwrap();
        println!("mob {start:?} -> {:?}, floor {floor}", e.position);
        assert!(dist_xz(e.position, bait) < dist_xz(start, bait) - 3.0, "mob should close in");
        assert!((e.position.y - (floor + terrain::PLAYER_FEET_OFFSET)).abs() < 0.3, "seated on floor");
    }

    #[test]
    fn dead_player_respawns_at_home() {
        let mut world = World::new();
        let home = world.add_player(1, "Doomed".into(), Class::Mage);
        // Kill the player outright, then move the corpse away from home.
        {
            let p = world.players.get_mut(&1).unwrap();
            p.health.apply_damage(p.health.max);
            p.position = Vec3::new(50.0, 0.0, 50.0);
        }
        assert!(world.player(1).unwrap().health.is_dead());

        // Wait out the respawn timer.
        for _ in 0..(PLAYER_RESPAWN_TIME as u32 * SERVER_TICK_HZ + 10) {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        let p = world.player(1).unwrap();
        assert!(!p.health.is_dead(), "player should have respawned alive");
        assert!(
            p.position.distance(home) < 1.0,
            "player should respawn at home ({home:?}), got {:?}",
            p.position
        );
    }
}
