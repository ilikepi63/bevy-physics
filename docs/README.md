# bevy-physics — architecture docs

Server-authoritative WoW-style TPS MMO prototype: a headless Rust server, a
shared protocol/world-math crate (`common`), and two clients (new **Fyrox**,
legacy **Bevy**).

**Model:** `common` is the single source of truth (wire format + terrain +
obstacle collision). The `server` steps the game at 20 Hz and broadcasts
snapshots over UDP. Clients stream input at 30 Hz and render snapshots — all
gameplay is decided server-side. The Fyrox client predicts only its own
movement.

## Docs
- [architecture.md](architecture.md) — crates, authority model, data flow, build matrix
- [protocol.md](protocol.md) — the client↔server wire protocol
- [shared.md](shared.md) — the `common` crate (types, abilities, kinds, terrain, obstacles)
- [server.md](server.md) — authoritative sim: `World`, `step()`, every system
- [client-fyrox.md](client-fyrox.md) — the Fyrox client
- [animation-and-textures.md](animation-and-textures.md) — asset notes (pre-existing)

## Layout
```
common/       shared crate (protocol + world math)
server/       authoritative UDP server (headless)
client/       legacy Bevy 0.19 client
fyrox-client/ Fyrox 1.0 client — SEPARATE, excluded workspace
  game/src/lib.rs   the whole client
```
`fyrox-client/` is its own cargo workspace (excluded in the root manifest) to
keep its `rapier` off the root's vendored `rapier3d` patch; it depends on
`common` by path.

## Build / run / test
```bash
# server (repo root)
cargo run -p bevy-physics-server        # binds 0.0.0.0:5555
cargo test -p bevy-physics-server -p bevy-physics-common

# Fyrox client (must be inside fyrox-client/)
cd fyrox-client
BEVYMMO_SERVER=127.0.0.1:5555 cargo run -p executor   # connected
cargo run -p executor                                 # offline sandbox (no combat)

# legacy Bevy client (repo root)
cargo run -p bevy-physics-client
```
Controls: click to capture mouse (Esc release) · WASD · mouse look · Space jump ·
**R** melee · **1/2/3** abilities. Combat only appears when connected.
