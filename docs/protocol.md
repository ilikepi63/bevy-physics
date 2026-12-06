# Client ↔ Server protocol

Defined in `common/src/lib.rs`; both sides depend on it. Messages are bincode-
encoded, one per UDP datagram (`encode`/`decode`).

**Constants:** `SERVER_TICK_HZ=20`, `CLIENT_INPUT_HZ=30`,
`DEFAULT_PORT=5555`. `PlayerId=u32`, `Tick=u64`. **Unversioned** while in
development: client and server must be built from the same tree (a stale build
fails to decode rather than being rejected).

## Messages
```rust
enum ClientMessage {
    Hello { protocol: u32, name: String, class: Class },
    Input(InputCommand),   Ping(u32),   Goodbye,
}
enum ServerMessage {
    Welcome { your_id, tick },   Rejected { reason },
    Snapshot { tick, players: Vec<PlayerSnapshot>, enemies: Vec<EnemySnapshot>,
               projectiles: Vec<ProjectileSnapshot>, loot: Vec<LootSnapshot> },
    PlayerJoined { id, name, class },   PlayerLeft { id },
    CombatEvent { source, target, ability_id: u8, amount: i32, healing: bool },
    Announcement { text: String },   // server-wide HUD banner (boss kills)
    Pong(u32),
}
```
`Snapshot` is **full** every tick (no deltas); both clients destructure with `..`.

## Input
```rust
struct InputCommand { seq: u32, move_dir: Vec2, yaw: f32, buttons: Buttons,
                      ability_id: Option<u8>, aim_point: Option<Vec3> }
struct Buttons(u8); // JUMP=1<<0 DODGE=1<<1 AIM=1<<2 SPRINT=1<<3 MELEE=1<<4
```
Fyrox client fills it:
- `move_dir` = **world-space** unit dir with `yaw=0` (server converts by `yaw`, so
  this makes it reproduce the client's predicted motion exactly).
- `ability_id` = `Some(spell_id)` for one packet — the client resolves its hotbar
  slot → the assigned spell id (see `Ability::by_id` / `Ability::ALL`) before
  sending, so any spell can be cast from any slot and the server never sees the
  client's hotbar layout. Cast-time spells send it when the cast bar completes,
  instant ones on keypress. Server validates cooldown (keyed per spell id) + cost.
- `aim_point` = world point under the crosshair (camera ray raymarched onto terrain).
- `MELEE` = rising edge; server swings once per transition.

## Snapshots
```rust
PlayerSnapshot { id, position, velocity, yaw, health:{current,max}, class, resource,
                 xp, level, gold, quest:{target,progress,completed,bosses_slain,bosses_total},
                 last_processed_input, debuffs }
               // bosses_slain/total = dungeon objective (EnemyKind::BOSSES, 3)
               // resource = current mana/rage/energy; max = class.resource_max()
               // debuffs = active status effects (e.g. Burn), for client status icons
EnemySnapshot  { id, kind:EnemyKind, position, yaw, health, winding_up, debuffs }  // telegraph + status icons
               // kind: Grunt|Runner|Brute|Dummy|GateWarden|BoneColossus|HollowKing — stats,
               // scale, colour, name + boss traits (is_boss, slam, enrage_below,
               // summon_below, aggro/leash range, respawn_time) all live on EnemyKind.
               // winding_up covers both melee wind-ups and boss slam telegraphs.
ProjectileSnapshot { id, owner, position, velocity, ability_id }
LootSnapshot   { id, position, kind:LootKind }  // Coins(u32)|Potion(i32)
```
Clients reconcile each list by id (`HashMap<id, Node>`): new id → spawn, seen →
move, gone → remove. Players & enemies use separate id spaces. Enemy damage isn't
a `CombatEvent` (its `target` is a `PlayerId`) — clients diff `health` between
snapshots for floating numbers.

## Handshake / lifecycle
```
Hello{protocol=7,name,class} ─▶ version ok? no→Rejected · yes→add_player
                             ◀─ Welcome{your_id,tick}; (others) ◀─ PlayerJoined
Input(seq++)  ─▶ set_input (abilities/melee resolve immediately)
              ◀─ Snapshot + 0+ CombatEvent  (every 20 Hz tick)
Ping(n) ─▶ ◀─ Pong(n)
Goodbye ─▶ remove_player; (others) ◀─ PlayerLeft
```
Re-`Hello` from a known address is idempotent (same id). Update the round-trip
test on any wire change.
