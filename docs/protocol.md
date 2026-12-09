# Client ↔ Server protocol

Defined in `common/src/lib.rs` (messages) and `common/src/replication.rs`
(world state, diffs, versioning); both sides depend on it. Messages are
bincode-encoded and carried by **renet** over **netcode.io on UDP**
(`renet_netcode`, unsecure mode: no connect tokens yet).

**Constants:** `SERVER_TICK_HZ=20`, `CLIENT_INPUT_HZ=30`, `DEFAULT_PORT=5555`,
`NETCODE_PROTOCOL_ID` (fixed; netcode requires it to match — not a version).
`PlayerId=u32`. **Unversioned** while in development: client and server must be
built from the same tree.

## Channels
| Channel | Carries |
|---|---|
| Unreliable | `Input` (movement, latest wins) |
| Reliable ordered | everything else, both directions |

renet handles acks/resend/de-dup, fragmentation of large messages, and
connection timeouts (a silent client is disconnected → `PlayerLeft`).

## Client → server
```rust
enum ClientMessage {
    Hello { name: String, class: Class },          // first message after connecting
    Input(InputCommand),                            // unreliable, 30 Hz
    BeginCast { spell_id: u8 },                     // cast-time spell starts
    ReleaseCast { spell_id: u8, aim: Vec3 },        // spell goes off toward aim
    RequestDiffs { from: u64, to: u64 },            // catch-up (inclusive)
    SetSpecialization(Specialization),              // spend the point pool
    SaveSpell { id: Option<u8>, design: SpellDesign }, // None = new
    DeleteSpell { id: u8 },
    MoveSpell { id: u8, up: bool },                 // reorder; top 5 = action bar
}
struct InputCommand { seq: u32, move_dir: Vec2 }    // world-space (x, z) direction
```
- **Casting:** an instant spell sends only `ReleaseCast`; a cast-time spell
  sends `BeginCast` when the cast bar starts and `ReleaseCast` when it
  completes. `aim` is the world point under the crosshair at release
  (required). The server enforces the cast time (±0.2 s), cost and cooldown;
  death or stun cancels a cast.
- **Spell ids** are per player: the server owns each player's spellbook
  (starter spells 1–8; designs validated with `spells::resolve`); id 0 is the
  built-in basic melee (R).
- The client never sends positions or results — only movement and actions.

## Server → client
```rust
enum ServerMessage {
    Welcome { your_id },
    FullState { version, server_time, state: WorldState },   // on join / too far behind
    Diff { version, server_time, diff: WorldDiff },           // only when something changed
    PlayerJoined { id, name, class },  PlayerLeft { id },
    CombatEvent { source, target, ability_id: u8, amount: i32, healing: bool },
    Announcement { text: String },     // server-wide HUD banner (boss kills)
    Spellbook { specialization, spells: Vec<(u8, SpellDesign)> }, // on join + after edits
    SpellRejected { reason: String },  // an edit failed validation
}
WorldState { players: Vec<PlayerSnapshot>, enemies: Vec<EnemySnapshot>,
             projectiles: Vec<ProjectileSnapshot>, loot: Vec<LootSnapshot> }
WorldDiff  { players / enemies / projectiles / loot: EntityDiff<T> }
EntityDiff { upserted: Vec<T> /* spawned or changed, whole */, removed: Vec<u32> }
```

## Replication (versioned diffs)
- **Server:** actions from all clients are queued and applied at the start of
  each tick in arrival order, then the sim runs. Each client has a
  `ClientFeed`: after the tick its last-sent state is compared with the new
  `World::world_state()`; **only if something changed** its version goes up by
  one and a `Diff` is sent. The feed keeps the last 128 diffs.
- **Client:** a `Replica` applies diffs in version order. If it's on 4 and
  receives 7 it sends `RequestDiffs{5,6}` and applies 5, 6, 7 once they
  arrive; old/duplicate versions are ignored. If the history no longer has
  them the server sends a `FullState`.
- **Keeping diffs quiet:** positions/angles are quantized to 1 cm / 0.01 rad;
  statuses carry an `expires_at` server time (not a countdown); projectiles
  carry `origin`, `velocity`, `spawn_time` and never change after spawn
  (clients compute `position_at(server_time)`). Clients estimate the server
  clock from the last version's `server_time` + local elapsed time.
- No area of interest yet: every client sees the whole world (it's small).

## Snapshots
```rust
PlayerSnapshot { id, position, velocity, yaw, health:{current,max}, class, resource,
                 xp, level, gold, quest:{target,progress,completed,bosses_slain,bosses_total},
                 statuses: Vec<StatusSnapshot> }
EnemySnapshot  { id, kind: EnemyKind, position, yaw, health, winding_up, statuses }
ProjectileSnapshot { id, owner, origin, velocity, spawn_time: f64, power: PowerType }
LootSnapshot   { id, position, kind: LootKind }   // Coins(u32) | Potion(i32)
StatusSnapshot { kind: StatusKind, expires_at: f64, stacks: u8, absorb: i32, magnitude: f32 }
```
Clients reconcile each list by id: new id → spawn, seen → move, gone → remove.
Enemy damage isn't a `CombatEvent` (its `target` is a `PlayerId`) — clients
diff enemy `health` for floating numbers.

## Lifecycle
```
netcode connect ──▶ (renet connected)
Hello{name,class} ─▶ add_player
                  ◀─ Welcome{your_id}, Spellbook, FullState{v1}; (others) ◀─ PlayerJoined
Input (30 Hz)     ─▶ set_input (applied each tick)
Begin/ReleaseCast ─▶ queued, applied at the next tick
                  ◀─ Diff{v+1} whenever this client's view changed, + events
disconnect / timeout ─▶ remove_player; (others) ◀─ PlayerLeft
```
Clients reconnect automatically (a reconnect is a fresh join with a new id).
Update the round-trip tests in `common` on any wire change.
