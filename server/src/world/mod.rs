use std::collections::HashMap;

use bevy_physics_common::*;

use crate::user::ServerPlayer;
use crate::ServerProjectile;

const MOVE_SPEED: f32 = 7.0;
const WORLD_BOUND: f32 = 195.0;
const PROJECTILE_SPEED: f32 = 28.0;
const PLAYER_HIT_RADIUS: f32 = 1.0;

// --- Enemies (server-authoritative mobs) ---
const ENEMY_HEALTH: i32 = 30;
const ENEMY_SPEED: f32 = 3.5;
const ENEMY_AGGRO: f32 = 26.0;
const ENEMY_STOP: f32 = 2.2;
const ENEMY_ATTACK_RANGE: f32 = 2.8;
const ENEMY_DAMAGE: i32 = 8;
const ENEMY_ATTACK_INTERVAL: f32 = 1.6;
const ENEMY_WINDUP: f32 = 0.45;
const ENEMY_HIT_RADIUS: f32 = 1.2;
/// Delay before a slain enemy respawns at its home.
const ENEMY_RESPAWN_TIME: f32 = 6.0;
/// Delay before a slain player respawns at their home.
const PLAYER_RESPAWN_TIME: f32 = 4.0;

/// A server-controlled melee mob: chases the nearest living player and strikes
/// after a short wind-up. Fully authoritative — the client only renders it.
struct ServerEnemy {
    id: u32,
    position: Vec3,
    home: Vec3,
    yaw: f32,
    health: Health,
    /// Time until the next attack may begin.
    attack_cd: f32,
    /// Wind-up countdown before a queued strike lands (0 = not winding up).
    windup: f32,
    /// Respawn countdown while dead (0 = alive).
    respawn: f32,
}

/// Authoritative ground height for a standing player at `(x, z)` — the shared
/// terrain surface plus the capsule offset, matching the client's controller.
fn ground_at(x: f32, z: f32) -> f32 {
    terrain::height(x, z) + terrain::PLAYER_FEET_OFFSET
}

pub struct World {
    pub tick: Tick,
    players: HashMap<PlayerId, ServerPlayer>,
    enemies: Vec<ServerEnemy>,
    projectiles: Vec<ServerProjectile>,
    next_projectile_id: u32,
    /// Combat events produced during the last `step`, drained by the transport.
    events: Vec<ServerMessage>,
    /// Static prop collision footprints (buildings, trees, rocks), shared with
    /// the client via `common::obstacles`. Built once at startup.
    obstacles: Vec<obstacles::Footprint>,
}

/// Where the starter mobs live — a small pack east of the town spawn so a
/// freshly-joined player runs into them.
fn spawn_enemies() -> Vec<ServerEnemy> {
    [(-18.0f32, 0.0f32), (-15.0, 6.0), (-15.0, -6.0)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, z))| {
            let pos = Vec3::new(x, ground_at(x, z), z);
            ServerEnemy {
                id: i as u32 + 1,
                position: pos,
                home: pos,
                yaw: 0.0,
                health: Health::new(ENEMY_HEALTH),
                // Stagger so the pack doesn't strike in perfect unison.
                attack_cd: 0.4 * i as f32,
                windup: 0.0,
                respawn: 0.0,
            }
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
            players: HashMap::new(),
            enemies: spawn_enemies(),
            projectiles: Vec::new(),
            next_projectile_id: 1,
            events: Vec::new(),
            obstacles: obstacles::static_footprints(),
        }
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    pub fn player(&self, id: PlayerId) -> Option<&ServerPlayer> {
        self.players.get(&id)
    }

    /// Spawn a player near the village and return their starting position.
    pub fn add_player(&mut self, id: PlayerId, name: String, class: Class) -> Vec3 {
        // Fan players out around the town square so they don't stack.
        let angle = id as f32 * 1.7;
        let (sx, sz) = (-30.0 + angle.cos() * 6.0, angle.sin() * 6.0);
        let pos = Vec3::new(sx, ground_at(sx, sz), sz);
        self.players
            .insert(id, ServerPlayer::new(id, name, class, pos));
        pos
    }

    pub fn remove_player(&mut self, id: PlayerId) {
        self.players.remove(&id);
    }

    /// Record the latest input for a player. Movement is applied on `step`;
    /// ability triggers are resolved immediately for snappy combat.
    pub fn set_input(&mut self, id: PlayerId, input: InputCommand) {
        let Some(player) = self.players.get_mut(&id) else {
            return;
        };
        player.yaw = input.yaw;
        player.latest_input = input;
        player.last_processed_input = input.seq;

        if let Some(slot) = input.ability_slot {
            self.try_cast(id, slot, input.aim_point);
        }
    }

    fn try_cast(&mut self, caster_id: PlayerId, slot: u8, aim: Option<Vec3>) {
        if slot > 2 {
            return;
        }
        let (class, yaw, pos, ready, resource) = {
            let Some(p) = self.players.get(&caster_id) else {
                return;
            };
            (
                p.class,
                p.yaw,
                p.position,
                p.cooldowns[slot as usize] <= 0.0,
                p.resource,
            )
        };
        let ability = class.abilities()[slot as usize];
        if !ready || resource < ability.cost {
            return; // on cooldown or not enough resource — server rejects it
        }

        // Pay costs / start cooldown.
        if let Some(p) = self.players.get_mut(&caster_id) {
            p.resource -= ability.cost;
            p.cooldowns[slot as usize] = ability.cooldown;
        }

        let (sin, cos) = yaw.sin_cos();
        let facing = Vec3::new(sin, 0.0, cos).normalized();

        match ability.kind {
            AbilityKind::Projectile => {
                let dir = match aim {
                    Some(target) => target.sub(pos).normalized(),
                    None => facing,
                };
                let id = self.next_projectile_id;
                self.next_projectile_id += 1;
                self.projectiles.push(ServerProjectile {
                    id,
                    owner: caster_id,
                    position: pos.add(Vec3::new(0.0, 1.2, 0.0)),
                    velocity: dir.scale(PROJECTILE_SPEED),
                    ability_id: ability.id,
                    power: ability.power,
                    life: ability.range / PROJECTILE_SPEED + 0.5,
                });
            }
            AbilityKind::MeleeAoe => {
                self.apply_area_damage(caster_id, pos, ability.range, None, ability);
            }
            AbilityKind::Cone => {
                self.apply_area_damage(caster_id, pos, ability.range, Some(facing), ability);
            }
            AbilityKind::Dash => {
                if let Some(p) = self.players.get_mut(&caster_id) {
                    p.position = p.position.add(facing.scale(ability.range));
                    clamp_to_world(&mut p.position);
                }
                if ability.power > 0 {
                    let landing = self
                        .players
                        .get(&caster_id)
                        .map(|p| p.position)
                        .unwrap_or(pos);
                    self.apply_area_damage(caster_id, landing, 3.0, None, ability);
                }
            }
            AbilityKind::Heal => {
                // Heal the most-hurt ally within range (self counts).
                let target = self.lowest_health_in_range(pos, ability.range);
                if let Some(tid) = target {
                    if let Some(p) = self.players.get_mut(&tid) {
                        p.health.apply_heal(ability.power);
                    }
                    self.events.push(ServerMessage::CombatEvent {
                        source: caster_id,
                        target: tid,
                        ability_id: ability.id,
                        amount: ability.power,
                        healing: true,
                    });
                }
            }
            AbilityKind::Shield => {
                if let Some(p) = self.players.get_mut(&caster_id) {
                    p.shield = p.shield.max(ability.power);
                }
                self.events.push(ServerMessage::CombatEvent {
                    source: caster_id,
                    target: caster_id,
                    ability_id: ability.id,
                    amount: ability.power,
                    healing: true,
                });
            }
        }
    }

    fn apply_area_damage(
        &mut self,
        source: PlayerId,
        origin: Vec3,
        range: f32,
        cone_facing: Option<Vec3>,
        ability: Ability,
    ) {
        let victims: Vec<PlayerId> = self
            .players
            .values()
            .filter(|p| p.id != source && !p.health.is_dead())
            .filter(|p| {
                let to = p.position.sub(origin);
                if to.length() > range {
                    return false;
                }
                match cone_facing {
                    // ~90° cone in front of the caster.
                    Some(f) => {
                        let d = to.normalized();
                        d.x * f.x + d.y * f.y + d.z * f.z > 0.35
                    }
                    None => true,
                }
            })
            .map(|p| p.id)
            .collect();

        for tid in victims {
            let dealt = self
                .players
                .get_mut(&tid)
                .map(|p| p.take_damage(ability.power))
                .unwrap_or(0);
            self.events.push(ServerMessage::CombatEvent {
                source,
                target: tid,
                ability_id: ability.id,
                amount: dealt,
                healing: false,
            });
        }

        // Enemies caught in the same area also take the hit. (Enemy deaths are
        // reflected via the snapshot; CombatEvent only models player targets.)
        for enemy in self.enemies.iter_mut().filter(|e| !e.health.is_dead()) {
            let to = enemy.position.sub(origin);
            if to.length() > range {
                continue;
            }
            if let Some(f) = cone_facing {
                let d = to.normalized();
                if d.x * f.x + d.y * f.y + d.z * f.z <= 0.35 {
                    continue;
                }
            }
            enemy.health.apply_damage(ability.power);
        }
    }

    fn lowest_health_in_range(&self, origin: Vec3, range: f32) -> Option<PlayerId> {
        self.players
            .values()
            .filter(|p| p.position.distance(origin) <= range && !p.health.is_dead())
            .min_by_key(|p| p.health.current)
            .map(|p| p.id)
    }

    /// Advance the whole simulation by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        self.tick += 1;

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
                if player.respawn <= 0.0 {
                    player.position = player.home;
                    player.position.y = ground_at(player.position.x, player.position.z);
                    player.health = Health::new(player.class.base_health());
                    player.resource = player.class.resource_max();
                    player.shield = 0;
                    player.respawn = 0.0;
                }
                continue;
            }

            let m = player.latest_input.move_dir.clamp_unit();
            let (sin, cos) = player.yaw.sin_cos();
            // Convert camera-local stick input into world space.
            let world = Vec3::new(m.x * cos + m.y * sin, 0.0, m.y * cos - m.x * sin);
            player.velocity = world.scale(MOVE_SPEED);
            player.position = player.position.add(player.velocity.scale(dt));
            clamp_to_world(&mut player.position);
            // Push out of any static prop the player overlaps (buildings, trees,
            // rocks) — the authoritative counterpart to the client's colliders.
            player.position =
                obstacles::resolve(player.position, obstacles::PLAYER_RADIUS, obstacles);
            // Seat on the shared terrain height field (same surface the client's
            // heightfield collider uses), so server and client agree on Y.
            player.position.y = ground_at(player.position.x, player.position.z);

            for cd in player.cooldowns.iter_mut() {
                if *cd > 0.0 {
                    *cd = (*cd - dt).max(0.0);
                }
            }
            let regen = match player.class.resource_kind() {
                ResourceKind::Mana => 12.0,
                ResourceKind::Energy => 20.0,
                ResourceKind::Rage => -4.0, // rage decays out of combat
            };
            player.resource =
                (player.resource + (regen * dt) as i32).clamp(0, player.class.resource_max());
        }

        // Enemy AI: chase the nearest living player and melee after a wind-up.
        // Snapshot targetable player positions first so the enemy loop can borrow
        // `self.enemies` mutably without tangling with `self.players`.
        let targets: Vec<(PlayerId, Vec3)> = self
            .players
            .iter()
            .filter(|(_, p)| !p.health.is_dead())
            .map(|(&id, p)| (id, p.position))
            .collect();
        let mut enemy_hits: Vec<(PlayerId, i32)> = Vec::new();
        for enemy in self.enemies.iter_mut() {
            // Dead → respawn at home after a delay.
            if enemy.health.is_dead() {
                enemy.windup = 0.0;
                if enemy.respawn <= 0.0 {
                    enemy.respawn = ENEMY_RESPAWN_TIME;
                }
                enemy.respawn -= dt;
                if enemy.respawn <= 0.0 {
                    enemy.position = enemy.home;
                    enemy.health = Health::new(ENEMY_HEALTH);
                    enemy.attack_cd = 0.0;
                    enemy.respawn = 0.0;
                }
                continue;
            }

            // Pick the nearest living player (XZ distance).
            let nearest = targets
                .iter()
                .map(|&(id, pos)| {
                    let (dx, dz) = (pos.x - enemy.position.x, pos.z - enemy.position.z);
                    (id, pos, (dx * dx + dz * dz).sqrt())
                })
                .min_by(|a, b| a.2.total_cmp(&b.2));
            let Some((tid, tpos, d)) = nearest else {
                enemy.windup = 0.0;
                continue; // nobody to fight
            };

            // Face the target.
            enemy.yaw = (tpos.x - enemy.position.x).atan2(tpos.z - enemy.position.z);

            // Chase until within stopping distance.
            if d > ENEMY_STOP && d < ENEMY_AGGRO {
                let dir = Vec3::new(tpos.x - enemy.position.x, 0.0, tpos.z - enemy.position.z)
                    .normalized();
                enemy.position = enemy.position.add(dir.scale(ENEMY_SPEED * dt));
            }
            clamp_to_world(&mut enemy.position);
            enemy.position.y = ground_at(enemy.position.x, enemy.position.z);

            // Melee: wind up (telegraph), then land the hit if still in range.
            enemy.attack_cd -= dt;
            if d <= ENEMY_ATTACK_RANGE {
                if enemy.windup > 0.0 {
                    enemy.windup -= dt;
                    if enemy.windup <= 0.0 {
                        enemy_hits.push((tid, ENEMY_DAMAGE));
                    }
                } else if enemy.attack_cd <= 0.0 {
                    enemy.windup = ENEMY_WINDUP;
                    enemy.attack_cd = ENEMY_ATTACK_INTERVAL;
                }
            } else {
                enemy.windup = 0.0; // target fled — drop the telegraph
            }
        }
        // Apply accumulated enemy melee damage to players.
        for (tid, dmg) in enemy_hits {
            if let Some(p) = self.players.get_mut(&tid) {
                if !p.health.is_dead() {
                    p.take_damage(dmg);
                }
            }
        }

        // Projectiles: integrate, expire, and resolve hits.
        let mut survivors = Vec::with_capacity(self.projectiles.len());
        let mut projectiles = std::mem::take(&mut self.projectiles);
        for mut proj in projectiles.drain(..) {
            proj.position = proj.position.add(proj.velocity.scale(dt));
            proj.life -= dt;

            let hit = self
                .players
                .values()
                .filter(|p| p.id != proj.owner && !p.health.is_dead())
                .find(|p| {
                    p.position
                        .add(Vec3::new(0.0, 1.0, 0.0))
                        .distance(proj.position)
                        <= PLAYER_HIT_RADIUS + 0.4
                })
                .map(|p| p.id);

            if let Some(tid) = hit {
                let dealt = self
                    .players
                    .get_mut(&tid)
                    .map(|p| p.take_damage(proj.power))
                    .unwrap_or(0);
                self.events.push(ServerMessage::CombatEvent {
                    source: proj.owner,
                    target: tid,
                    ability_id: proj.ability_id,
                    amount: dealt,
                    healing: false,
                });
                continue; // projectile consumed
            }

            // No player hit — did it strike an enemy?
            let enemy_hit = self
                .enemies
                .iter_mut()
                .filter(|e| !e.health.is_dead())
                .find(|e| {
                    e.position
                        .add(Vec3::new(0.0, 1.0, 0.0))
                        .distance(proj.position)
                        <= ENEMY_HIT_RADIUS + 0.4
                });
            if let Some(enemy) = enemy_hit {
                enemy.health.apply_damage(proj.power);
                continue; // projectile consumed
            }

            if proj.life > 0.0 {
                survivors.push(proj);
            }
        }
        self.projectiles = survivors;
    }

    /// Build a full snapshot of the world for this tick.
    pub fn snapshot(&self) -> ServerMessage {
        ServerMessage::Snapshot {
            tick: self.tick,
            players: self
                .players
                .values()
                .map(|p| PlayerSnapshot {
                    id: p.id,
                    position: p.position,
                    velocity: p.velocity,
                    yaw: p.yaw,
                    health: p.health,
                    class: p.class,
                    last_processed_input: p.last_processed_input,
                })
                .collect(),
            enemies: self
                .enemies
                .iter()
                .filter(|e| !e.health.is_dead())
                .map(|e| EnemySnapshot {
                    id: e.id,
                    position: e.position,
                    yaw: e.yaw,
                    health: e.health,
                    winding_up: e.windup > 0.0,
                })
                .collect(),
            projectiles: self
                .projectiles
                .iter()
                .map(|p| ProjectileSnapshot {
                    id: p.id,
                    owner: p.owner,
                    position: p.position,
                    velocity: p.velocity,
                    ability_id: p.ability_id,
                })
                .collect(),
        }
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

    #[test]
    fn player_moves_forward() {
        let mut world = World::new();
        world.add_player(1, "A".into(), Class::Warrior);
        let start = world.player(1).unwrap().position;

        let mut input = InputCommand::default();
        input.move_dir = Vec2::new(0.0, 1.0); // full forward
        input.yaw = 0.0;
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
    fn fireball_damages_enemy() {
        let mut world = World::new();
        world.add_player(1, "Mage".into(), Class::Mage);
        world.add_player(2, "Target".into(), Class::Warrior);

        // Put the target directly in front of the mage along +Z.
        let caster = world.players.get_mut(&1).unwrap();
        caster.position = Vec3::new(0.0, ground_at(0.0, 0.0), 0.0);
        caster.yaw = 0.0;
        let target = world.players.get_mut(&2).unwrap();
        target.position = Vec3::new(0.0, ground_at(0.0, 10.0), 10.0);
        let start_hp = target.health.current;

        // Mage slot 0 is Fireball.
        let mut input = InputCommand::default();
        input.ability_slot = Some(0);
        input.aim_point = Some(Vec3::new(0.0, ground_at(0.0, 10.0) + 1.0, 10.0));
        world.set_input(1, input);

        for _ in 0..40 {
            world.step(1.0 / SERVER_TICK_HZ as f32);
        }
        assert!(
            world.player(2).unwrap().health.current < start_hp,
            "fireball should have connected"
        );
    }

    #[test]
    fn cooldown_blocks_recast() {
        let mut world = World::new();
        world.add_player(1, "W".into(), Class::Warrior);
        world.add_player(2, "T".into(), Class::Warrior);
        // Adjacent so Whirlwind (slot 2) always lands.
        world.players.get_mut(&2).unwrap().position = world
            .player(1)
            .unwrap()
            .position
            .add(Vec3::new(1.0, 0.0, 0.0));

        let cast = |world: &mut World| {
            let mut i = InputCommand::default();
            i.ability_slot = Some(2);
            world.set_input(1, i);
        };

        cast(&mut world);
        let after_first = world.player(2).unwrap().health.current;
        cast(&mut world); // immediately again — should be on cooldown
        let after_second = world.player(2).unwrap().health.current;
        assert_eq!(
            after_first, after_second,
            "second cast must be blocked by CD"
        );
    }

    #[test]
    fn enemy_attacks_player() {
        let mut world = World::new();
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
        let mut world = World::new();
        world.add_player(1, "Warrior".into(), Class::Warrior);
        let epos = world.enemies[0].position;
        let start_hp = world.enemies[0].health.current;
        world.players.get_mut(&1).unwrap().position =
            Vec3::new(epos.x + 1.0, epos.y, epos.z);

        // Whirlwind (warrior slot 2, MeleeAoe) resolves immediately on input.
        let mut input = InputCommand::default();
        input.ability_slot = Some(2);
        world.set_input(1, input);

        assert!(
            world.enemies[0].health.current < start_hp,
            "whirlwind should have damaged the nearby enemy"
        );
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
