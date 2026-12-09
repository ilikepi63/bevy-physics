# TODO

From the code review on 2026-12-06, most important first.

## 1. ~~Remove players who stop talking (server)~~ — done: renet connection
timeouts remove silent clients (2026-12-06).

### (original note)
The server only drops a player on a clean `Goodbye`. A client that crashes,
loses Wi-Fi or is killed by Android stays in the world forever as a ghost.
- Track the last packet time per connection in `server/src/lib.rs`.
- After a timeout (around 5–10 s with no input), remove the player and send
  `PlayerLeft` to the others.
- Add a test: a silent client gets removed and a chatty one doesn't.

## 2. Commit the work
Everything since `5d05549 chore: Fyrox migration` is uncommitted on `master`:
map physics, dungeon, touch controls, networking, Drive script, docs. Commit it
(on a branch if preferred). Keep these out of the commit: `fyrox-client/target/`,
`server/target/`, `fyrox-client/fyrox_client.log` and
`fyrox-client/executor-android/assets/data/` (already ignored).

## 3. Split the big files
- `fyrox-client/game/src/game.rs` (~2.3k lines): `update()` alone is about
  1,000 lines, and `Game` has ~60 fields, each with the same
  `#[visit(skip)] #[reflect(hidden)]` boilerplate. Split it into modules (HUD,
  networking/snapshot handling, local prediction/movement, combat feedback).
  Group related fields into sub-structs so each needs the attributes only once.
- `server/src/world/mod.rs` (~1.7k lines): the enemy AI is one long loop in
  `step`. Move it into `world/enemy.rs` with smaller functions (target
  selection, leash/evade, boss slam, melee). Move combat (abilities, projectiles,
  debuffs) into its own module too.

## 4. Networking
- **Full snapshots:** the server sends the whole world to every player 20
  times a second. With 44 enemies a snapshot is several KB, so it's split
  across several packets on Wi-Fi, and packets drop more easily there than on
  localhost. Options: only send entities near the player, send only what
  changed since the last snapshot, and/or quantise positions.
- **No position correction:** the client predicts its own movement but only
  snaps to the server's position on joining, respawning or a jump of more than
  3 m. Add proper correction (replay unacknowledged inputs on top of the
  server's position, using `last_processed_input`).
- **No reliability or ordering:** messages are plain UDP with no sequence
  numbers. Old or duplicate snapshots aren't discarded.

## 5. Enemy pathfinding
Enemies chase in a straight line and slide along walls, so they lose players
around corners and give up. Add a navmesh, or a grid built from the map
physics, and path along it. The `dungeon_survey` flood fill is a starting
point.

## 6. Fragile server setup
- The server finds the map through a path relative to the folder it's started
  from (`fyrox-client/data/map.glb`). Started anywhere other than the repo
  root, it quietly uses flat ground and no dungeon. Resolve the path relative
  to the executable or `CARGO_MANIFEST_DIR`, take it from an env var or flag,
  and log loudly if the map is missing.
- The real-map test `dungeon_mob_chases_on_real_map` changes the process's
  working folder. Run it only with `--ignored`.
- The Ctrl-C handler in `server/src/main.rs` (`ctrlc_shim`) does nothing, so
  players don't get a clean shutdown. Use the `ctrlc` crate.

## Also open
- The e2e test bot plan: see `e2e-testing-plan.md`.
- The map-physics plan's "Verifying agreement" step: confirm in a live run
  that the client and server agree on position.
- The real clip indices for the cast/release animations (both clients use
  placeholders).
- Balance: boss HP 450/800/1300 against a level-1 player is probably too high.
- UI scaling on high-resolution phones (the UI uses raw pixels).
