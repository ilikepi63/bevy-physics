# The server

`bevy-physics-server` — headless, `std` + `common` only. Transport
(`src/lib.rs`) is decoupled from the sim (`src/world/mod.rs`) so the sim is
unit-testable without sockets. Per-player state in `src/user/mod.rs`; entry in
`src/main.rs`. Map collision in `src/world/physics.rs`; the dungeon layout in
`src/world/dungeon.rs`.

## Transport (`run_server`)
Loop (renet over netcode/UDP, unsecure): (1) pump renet; connect/disconnect
events (a disconnect or timeout → `remove_player` + `PlayerLeft`); per client
drain the unreliable channel (`Input` → `set_input`) and the reliable one
(`Hello` → `add_player` + `Welcome` + `FullState` + `PlayerJoined`;
`BeginCast`/`ReleaseCast` → `queue_action`; `RequestDiffs` → resend from the
feed's history or `FullState`); (2) fixed-
timestep — accumulate real time, `world.step(1/20)` per whole tick (accumulator
capped 0.25 s); (3) for each client `ClientFeed::update(world_state())` → send a
`Diff` only if its view changed; broadcast drained events; (4) sleep 4 ms.

## `World`
```rust
struct World { tick, players: HashMap<PlayerId,ServerPlayer>,
  enemies: Vec<ServerEnemy>, loot: Vec<ServerLoot>, projectiles: Vec<ServerProjectile>,
  events: Vec<ServerMessage>, obstacles: Vec<Footprint>, next_enemy_id }
```
`ground_at(x,z)` / `ground_below(x,z,from_y)` = map floor (ray down via
`physics::ground_height`, falling back to `terrain::height`) + `PLAYER_FEET_OFFSET`.

**Physics (`physics.rs`):** a rapier trimesh of `map.glb` (global `OnceLock`;
`None` when the asset isn't found, e.g. `cargo test` → flat-terrain fallback).
`move_character` = rapier `KinematicCharacterController` with **autostep 0.6 m**
(matches the client's `STEP_UP`; rapier's default has autostep off, which
stranded the server on curbs the client walks over) and 50° max climb.
`line_of_sight(a,b)` = segment raycast (enemy aggro).

**`set_input`**: store the latest movement. **`queue_action`** / **`apply_actions`**
(first thing in `step`, arrival order): `BeginCast` → check alive/not
stunned/cooldown/cost, set `casting = (spell, 0)`; `ReleaseCast{aim}` → instant
spells fire; cast-time spells need a matching cast with ≥ `cast_time − 0.2 s`
elapsed. Casting timers run in `step`; death/stun cancel them.

**Statuses (`world/status.rs`):** each player/enemy has a `Statuses`
(`apply`, `tick` → HoT/DoT ticks, `move_mult`, `stunned`,
`damage_taken_mult`/`damage_dealt_mult`, `mitigate` = DamageTaken scaling then
absorb). Wired into: player movement speed, enemy chase speed, stun (no
casting/melee for players; enemies freeze and drop telegraphs), all incoming
damage (`take_damage`/`take_hit`), outgoing ability/projectile/enemy damage, and
the per-second tick step (player ticks emit `CombatEvent` with the applying
ability id). Abilities apply `ability.status` to everything they land on.

**`try_cast(spell_id, SpellStats, aim)`**: the player's resolved spell (or
`basic_melee` for id 0); validate cooldown/cost, pay, then by `SpellKind` —
Projectile → spawn carrying a `Payload` (records `origin` + `spawn_time`; stops
on the first ally it has something for, or enemy); Area/Cone →
`apply_payload_area` (cone = `half_angle` toward the aim); Movement → sweep the
capsule `range` toward the aim, then a 3 m area at the landing. Landing:
`land_on_enemy` (per-type damage through `resistance` + Defense, debuffs,
aggro) / `land_on_player` (heal + `CombatEvent`, buffs). Spellbook edits:
`set_specialization` / `save_spell` / `delete_spell` → reply `Spellbook` or
`SpellRejected`.

**`apply_area_damage`**: hits non-source living players (shield-absorb
`take_damage` + `CombatEvent`) and living enemies (`apply_damage` + records
`last_attacker` for kill credit; no CombatEvent — enemy HP is diffed client-side).

## `step(dt)` order
1. `tick++`.
2. **Players:** dead → `PLAYER_RESPAWN_TIME`(4s) then respawn at `home`
   full/frozen; else world-space move @`MOVE_SPEED`(7) → `clamp_to_world`(±195) →
   `obstacles::resolve` → seat Y; tick cooldowns + `melee_cd`; regen resource
   (Mana+12/Energy+20/Rage−4 per s).
3. **Enemies** (collect `enemy_hits`, `kills`, `summons`): dead → credit
   `last_attacker` into `kills` once; dead enemies are then removed for good
   (**no respawn** — a cleared dungeon stays cleared). Alive: past `kind.leash_range()` (40/50)
   from home → **evading** (drops target, walks home, ignores players;
   `end_fight` on arrival resets boss timers/summons but **keeps HP** — pulls
   never heal; snaps home if wedged on geometry). Any damage goes through
   `take_hit`, which sets `provoked_by`: a hit pulls a non-evading enemy with no
   live target onto its attacker from any range/unseen. Otherwise keep a sticky
   `target`, or acquire the nearest player within `kind.aggro_range()` (20/28)
   **with line of sight** (no aggro through walls); lose them (→ evade) if they
   get beyond leash range, or beyond aggro and out of sight. Only the training
   dummy resets to full HP when left alone. Engaged: chase
   @`kind.speed` via `walk_enemy` (character controller + floor seat, nav radius
   0.4 so bosses fit doorways) to `ENEMY_STOP`(2.2)+body reach, melee within
   `ENEMY_ATTACK_RANGE`(2.8)+reach after `ENEMY_WINDUP`(0.45s →`winding_up`),
   every `ENEMY_ATTACK_INTERVAL`(1.6s). **Bosses:** `kind.slam()` — every
   `interval`s (when within radius+4) root for `windup`s (telegraphed via
   `winding_up`) then hit every living player within `radius`; `enrage_below`
   → speed ×1.4, attack/slam interval ×0.65; `summon_below` (Hollow King, 60%)
   → once per engagement spawn 3 transient Runner adds.
4. Apply `enemy_hits` → players `take_damage`.
5. Apply `kills` (killer, kind, pos): bosses → `credit_boss_kill` (killer +
   players within `BOSS_CREDIT_RADIUS`(40) set the boss bit in `boss_mask`; all
   three → `dungeon_done` + `grant_reward(1000,500)`; push `Announcement`
   "<boss> has been slain by <name>!"). Then `grant_reward(kind.xp_reward,0)`;
   quest++ (at `QUEST_TARGET`=8 → complete + bonus `grant_reward(120,60)`); drop
   `Coins(kind.gold_reward)` (+1 `Potion(40)` for Brutes, +3 for bosses).
6. **Loot:** decrement `life` (`LOOT_LIFE`=45s); living player within
   `LOOT_PICKUP_RADIUS`(1.8) consumes it (Coins→gold, Potion→heal).
7. **Projectiles:** integrate @`PROJECTILE_SPEED`(28); hit players first
   (`PLAYER_HIT_RADIUS`+0.4 → damage+CombatEvent), then enemies
   (`ENEMY_HIT_RADIUS`1.2+0.4+body reach → damage+`last_attacker`); consumed on hit.
   (Area damage also adds body reach, `(scale−1)·0.5`, so big bosses are hittable.)

**`grant_reward(xp,gold)`**: add both, then while `xp≥level*100` roll a level
(`level++`, `max HP +=15`, full-heal). **Death/respawn**: players count down then reset at `home` full (enemies
don't respawn); when you die the pack disengages and walks home (still
damaged — no corpse-camping, no free heal).

**`world_state()`** (quantized; filters dead enemies; projectiles as origin/velocity/spawn_time); **`drain_events()`** takes CombatEvents
+ Announcements.

## Content — the dungeon (`dungeon.rs`, `spawn_enemies()`)
Training dummy by the spawn, 40 mobs in packs of 2-3 (`MOBS`), and 3 bosses
(`BOSSES`), progressing deeper along the walkable route found by the
`physics::tests::dungeon_survey` flood fill (real map, character controller):
spawn room (x46..72, z−94..−64) → west corridor + north side room (**Gorrak the
Gate Warden** @20,−95) → great west hall (**The Bone Colossus** @−48,−38; enrages
<30%) → south-west nook → east passage → arena (**Vael, the Hollow King**
@36,22; enrages <40%, summons adds at 60%). Positions are seated with
`ground_below(x,z,5)` (under the tall pillars). Unit tests use flat-terrain
`enemy_camps()` instead.

## Tests
`player_moves_forward`, `player_pushed_out_of_building`, `fireball_damages_enemy`,
`spells_recast_without_cooldown`, `slain_enemy_does_not_respawn`, `enemy_attacks_player`, `ability_damages_enemy`,
`enemy_leashes_home_without_healing`, `attacked_enemy_pulls_onto_attacker_from_beyond_aggro`, `dead_player_respawns_at_home`,
`killing_enemy_grants_xp_quest_and_loot`, `loot_pickup_awards_gold`,
`xp_rolls_into_levels`, `melee_button_hits_enemy_in_front`, dungeon/boss:
`dungeon_population_has_three_bosses_and_mobs`,
`enemy_ignores_player_outside_aggro_range`, `boss_slam_hits_players_in_radius_only`,
`boss_kill_credits_nearby_players_and_announces`,
`clearing_all_bosses_grants_dungeon_bonus`,
`hollow_king_summons_adds_once_and_they_stay_dead`, `bone_colossus_enrages_when_low`,
`evading_enemy_resets_encounter_at_home`, + `tests/netcode.rs`.
**Real map (`--ignored`, run alone):** `real_map_loads`, `dungeon_survey` (ASCII
plan), `dungeon_placements_reachable` (every placement on walkable floor, bosses
in depth order), `dungeon_mob_chases_on_real_map` (sets cwd to the repo root so
the global map loads — never combine with the normal suite).

## Extend
**Ability:** add `Ability` const → class `abilities()` (or new trigger) → handle
`AbilityKind` in `try_cast`. **Enemy kind:** add `EnemyKind` variant + stat
methods → place in `dungeon::MOBS`/`BOSSES` (re-run `dungeon_placements_reachable`);
client renders it automatically (bosses get a "[BOSS]" label).
