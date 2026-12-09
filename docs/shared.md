# The `common` crate

Engine-agnostic lib (pure Rust + serde + bincode), depended on by path from both
server and clients — so gameplay definitions and world math can't drift.
Protocol half is in [protocol.md](protocol.md); this covers the model + math.

- `lib.rs` — protocol + class/ability/enemy/loot/quest model
- `terrain.rs` — deterministic height field
- `obstacles.rs` — deterministic props + 2D push-out collision

## Types
`Vec3`/`Vec2` (minimal f32, no glam). `Health{current,max}` with clamped
`apply_damage`/`apply_heal`/`is_dead`.

## Classes
`Class { Warrior, Mage, Priest }` only sets HP (180/110/130) and the resource
(`ResourceKind`: Rage 100 / Mana 200). Spells aren't tied to classes.

## Spells (`spells.rs`, see `SPELLCRAFT.md`)
A spell = `SpellKind { Projectile, Cone, Area, Movement }` + 1–3
`PowerType { Power, Bleeding, Fire, Frost, Holy, Defense }` (equal shares) +
`Tuning` (points per `TuneStat`: cast time, instant, over-time, slow, defense,
duration, cost, cooldown, range/radius/reach/distance, cone width).
`resolve(design, specialization)` validates (types specialized, stats apply,
net points ≤ `SPELL_BUDGET` 10) and returns `SpellStats` (cost, cast time,
cooldown, range, cone half-angle, per-type instant damage, heal, enemy debuffs,
ally buffs); `resolve_preview` skips the budget (builder preview). Client and
server both call it.
- **Types:** Power ×1.3 instant; Bleeding ×0.6 + bleed (6/s, 5 s); Fire ×1.0 +
  burn (4/s, 3 s); Frost ×0.9 + slow (40%, 3 s); Holy ×1.2 healing on allies;
  Defense = −25% damage taken (8 s) vs the spell's damage types (all if none).
- **Specialization:** a fixed pool of `SPEC_POOL` 10 points (starter 2/1/2/2/2/1).
  A type needs ≥1 point. Scale per type = `share + 0.1 × points`, so total
  strength depends only on points in the spell's types, not on how they're
  spread (spreading = stacking).
- **Targets:** damage + debuffs hit enemies; healing + buffs hit allies
  (players; Area/Movement include the caster). Players never damage players.
- `starter_spells()` (8, ids 1–8) and `basic_melee()` (`MELEE_SPELL_ID` 0,
  Power cone, 20 dmg, 3.5 m, 0.5 s cd).

## Enemy kinds
Stats are methods on `EnemyKind` (server uses them; client uses scale/color/name):

| Kind | HP | Speed | Dmg | XP | Gold | Scale | Colour |
|---|---|---|---|---|---|---|---|
| Grunt | 30 | 3.5 | 8 | 25 | 5 | 1.0 | red |
| Runner | 18 | 5.5 | 5 | 18 | 4 | 0.8 | green |
| Brute | 60 | 2.4 | 16 | 60 | 14 | 1.5 | purple |

## Status effects (buffs/debuffs)
`StatusEffect { kind, duration, params }` — parameters come with each
application (a spell's bleed carries its own dps). `StatusParam`:
`DamageOverTime{dps, ty}`, `HealOverTime`, `MoveSpeed`, `DamageTaken{mult,
types mask}`, `DamageDealt`, `Absorb`, `Stun`. `StatusKind` (Bleed, Burn,
Chilled, Protected, Shielded, Dazed) is just identity (`def()`: name, icon,
buff, max stacks, colour). Replicated as `StatusSnapshot{kind, expires_at,
stacks, absorb, magnitude}`; `snapshot_move_mult` gives the client's
prediction slow.

**Damage types:** Power/Bleeding/Fire/Frost. Enemies have per-type
`EnemyKind::resistance` (Gate Warden resists Power, Bone Colossus Bleeding,
Hollow King Frost: ×0.8). Enemy hits on players are Power.

## Loot / quests
`LootKind { Coins(u32), Potion(i32) }`, `QuestSnapshot { target, progress,
completed }`. Behaviour is server-side; `common` only defines the shapes.

## `terrain`
`height(x,z)` (pure f32, deterministic) + noise helpers (`hash2`, `fbm`,
`river_center_x`, `road_center_z`) + constants (`WORLD_SIZE`, `WATER_LEVEL`,
`TOWN_CENTER_*`, `PLAYER_FEET_OFFSET=0.9`). Server and clients all seat entities
at `height + offset`, so Y agrees byte-for-byte. Produces the Elwynn-style
overworld (hills, river, road, Goldshire, Northshire abbey).

## `obstacles`
No physics engine — props are vertical shapes, so 2D top-down suffices.
- `props() -> Vec<Prop>` (House/Tree/Rock, deterministic)
- `static_footprints() -> Vec<Footprint>` (props + abbey/well; `Circle`/`Rect`;
  `ABBEY_CENTER`, `WELL_CENTER`)
- `resolve(pos, radius, &footprints)` = XZ push-out. `PLAYER_RADIUS=0.4`.

Server calls `resolve` each tick; clients render `props()` and (Fyrox) run the
same `resolve` in prediction. Test: `player_pushed_out_of_building`.
