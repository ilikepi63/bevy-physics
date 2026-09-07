use std::collections::HashMap;

use bevy_physics_common::*;

use crate::user::ServerPlayer;
use crate::ServerProjectile;

/// Ground plane height for the (currently flat) server collision world. Terrain
/// height synchronisation with the client mesh is future work — see plan.md.
const GROUND_Y: f32 = 5.0;
const MOVE_SPEED: f32 = 7.0;
const WORLD_BOUND: f32 = 195.0;
const PROJECTILE_SPEED: f32 = 28.0;
const PLAYER_HIT_RADIUS: f32 = 1.0;

pub struct World {
    pub tick: Tick,
    players: HashMap<PlayerId, ServerPlayer>,
    projectiles: Vec<ServerProjectile>,
    next_projectile_id: u32,
    /// Combat events produced during the last `step`, drained by the transport.
    events: Vec<ServerMessage>,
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
            projectiles: Vec::new(),
            next_projectile_id: 1,
            events: Vec::new(),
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
        let pos = Vec3::new(-30.0 + angle.cos() * 6.0, GROUND_Y, angle.sin() * 6.0);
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

        // Movement + cooldown/resource regen.
        for player in self.players.values_mut() {
            let m = player.latest_input.move_dir.clamp_unit();
            let (sin, cos) = player.yaw.sin_cos();
            // Convert camera-local stick input into world space.
            let world = Vec3::new(m.x * cos + m.y * sin, 0.0, m.y * cos - m.x * sin);
            player.velocity = world.scale(MOVE_SPEED);
            player.position = player.position.add(player.velocity.scale(dt));
            player.position.y = GROUND_Y;
            clamp_to_world(&mut player.position);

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
            } else if proj.life > 0.0 {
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
    fn fireball_damages_enemy() {
        let mut world = World::new();
        world.add_player(1, "Mage".into(), Class::Mage);
        world.add_player(2, "Target".into(), Class::Warrior);

        // Put the target directly in front of the mage along +Z.
        let caster = world.players.get_mut(&1).unwrap();
        caster.position = Vec3::new(0.0, GROUND_Y, 0.0);
        caster.yaw = 0.0;
        let target = world.players.get_mut(&2).unwrap();
        target.position = Vec3::new(0.0, GROUND_Y, 10.0);
        let start_hp = target.health.current;

        // Mage slot 0 is Fireball.
        let mut input = InputCommand::default();
        input.ability_slot = Some(0);
        input.aim_point = Some(Vec3::new(0.0, GROUND_Y + 1.0, 10.0));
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
}
