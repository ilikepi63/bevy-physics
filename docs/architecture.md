# Architecture

Two processes + one shared lib:

```
        common (lib)  ── engine-agnostic: wire types, class/ability model,
          │              terrain height field, static-obstacle collision
   ┌──────┴──────┐
 server ◀─renet/UDP:5555─▶ client (renderer)
 20 Hz sim  snaps+   fyrox-client (new) / bevy (old)
 authoritative inputs  predicts own movement only
```

`common` is the contract: if it compiles against both sides, they agree on the
wire (bincode) and on world geometry (same `terrain::height`, `obstacles::resolve`).

## Authority model
Server decides everything: movement integration, collision, enemies, damage,
health, death/respawn, abilities, cooldowns, casts, projectiles, loot, XP/level/
gold, quests, melee. Clients only render + send input. The Fyrox client predicts
its **own** avatar's movement (server re-simulates the same input and stays
authoritative). No reconciliation yet beyond an initial + respawn position snap.

## Tick / data flow
```
client                            server (20 Hz fixed step, accumulator)
movement @30Hz ─Input (unreliable)─▶ set_input
casts ─Begin/ReleaseCast (reliable)─▶ queued; applied at the start of the tick
predict own move                   step(): actions→players→enemies→statuses
                                           →projectiles→loot→deaths(rewards/drops)
replica.apply  ◀─Diff{version}──── per client, only if its view changed
show feedback  ◀─CombatEvent──────  broadcast drained events
```
`SERVER_TICK_HZ=20`, `CLIENT_INPUT_HZ=30`, renet (netcode.io over UDP),
versioned per-client diffs — see [protocol.md](protocol.md).

## File map
| System | File |
|---|---|
| Wire types / encoding | `common/src/lib.rs` |
| World state, diffs, per-client versions | `common/src/replication.rs` |
| Terrain height field | `common/src/terrain.rs` |
| Static obstacle collision | `common/src/obstacles.rs` |
| Server transport / tick loop | `server/src/lib.rs` |
| Server entry (`main`) | `server/src/main.rs` |
| Authoritative sim (`World`) | `server/src/world/mod.rs` |
| Per-player server state | `server/src/user/mod.rs` |
| Fyrox client (all) | `fyrox-client/game/src/lib.rs` |
| Fyrox client transport | `fyrox-client/game/src/net.rs` |
| Fyrox character models + animation | `fyrox-client/game/src/actors.rs` (assets: `scripts/build_characters.py`) |
| Legacy Bevy client | `client/src/*` |

## Build matrix
| Target | Command |
|---|---|
| Server | `cargo run --manifest-path server/Cargo.toml --release` from repo root (arg = port) |
| Fyrox desktop / editor | `cd fyrox-client && cargo run -p executor` / `-p editor` |
| Fyrox Android | `rm -rf fyrox-client/executor-android/assets/data && cp -r fyrox-client/data fyrox-client/executor-android/assets/data`, then `cd fyrox-client/executor-android && cargo apk build --release --target aarch64-linux-android` (server address = `data/server.txt`) |
| Publish APK to Drive | `scripts/publish-apk.sh [--no-build]` (one-time `gcloud auth login --enable-gdrive-access`; replaces `BevyMMO/executor-android.apk` in place) |
| Fyrox WASM | `fyrox-client/executor-wasm` |
| Legacy Bevy | `cargo run -p bevy-physics-client` (Android: `cargo apk build -p bevy-physics-client --lib`) |

**Gotchas:** run the Fyrox client from inside `fyrox-client/` (else "package
`executor` not found" + `data/` won't resolve) · ensure an unanchored `target/`
gitignore rule (nested `fyrox-client/target/` is multi-GB) · don't kill an
in-progress executor build (forces a full fyrox rebuild).

## Tests
Sim logic is unit-tested headlessly in `server/src/world/mod.rs`; the protocol
round-trips in `common`; end-to-end netcode in `server/tests/netcode.rs`. Client
rendering is verified manually.
