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

## Classes / abilities
```rust
enum Class { Warrior, Mage, Priest }
enum ResourceKind { Rage, Mana, Energy }
enum AbilityKind { Projectile, MeleeAoe, Cone, Dash, Heal, Shield }
struct Ability { id, name, kind, cost, cooldown, cast_time, power, range }
```
| Class | HP | Resource | Slot 0 / 1 / 2 |
|---|---|---|---|
| Warrior | 180 | Rage 100 | Charge(dash) / Shield Slam(cone) / Whirlwind(AoE) |
| Mage | 110 | Mana 200 | Fireball(proj, 2s cast, pwr45/rng40) / Blink(dash) / Frost Nova(AoE) |
| Priest | 130 | Mana 200 | Smite(proj, 1.5s cast) / Heal / Power Word: Shield |

`Class::abilities()` = the 3 hotbar abilities (client sends `ability_slot 0..2`).
Plus `Ability::BASIC_MELEE` (id 100, cone, pwr 20, rng 3.5, cd 0.5) — the free
`MELEE`-button swing, not a hotbar slot.

## Enemy kinds
Stats are methods on `EnemyKind` (server uses them; client uses scale/color/name):

| Kind | HP | Speed | Dmg | XP | Gold | Scale | Colour |
|---|---|---|---|---|---|---|---|
| Grunt | 30 | 3.5 | 8 | 25 | 5 | 1.0 | red |
| Runner | 18 | 5.5 | 5 | 18 | 4 | 0.8 | green |
| Brute | 60 | 2.4 | 16 | 60 | 14 | 1.5 | purple |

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
