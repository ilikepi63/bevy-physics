# Map → Server + Client Physics Plan

Drop `fyrox-client/data/map.glb` (101,224 tris) into the world as the shared
ground, colliding on **both** the Fyrox client and the authoritative server.

**Approach: real mesh in a server-side `rapier3d` world.** Stand up a full
rapier physics world on the server: the map mesh becomes a static trimesh
collider, and characters are driven by rapier's `KinematicCharacterController`
against it — ground snap, slopes, step-up, and wall/cliff sliding all handled by
the engine. The client renders and collides against the same mesh. One geometry,
scaled by one shared constant, so client and server can never disagree.

**Why rapier (not just raw `parry3d` ray casts):** we expect to add more physics
over time — pushable objects, projectile bodies, ragdolls/knockback, triggers,
proper ability ray/shape queries. rapier is parry + the whole simulation
pipeline (rigid bodies, colliders, solver, `QueryPipeline`, character
controller). Starting on it means those land as new bodies/colliders in an
existing world instead of a hand-rolled query layer we'd later throw away. Cost
today is a bit more than raw parry (see **Cost**), bought against not rewriting.

This supersedes the earlier baked-heightfield draft. The heightfield is cheaper
but can only ever represent a floor (no walls, overhangs, caves) and grows no
new physics. See **Why not the heightfield** at the bottom.

---

## Verified facts (from the shipped `map.glb`)

Parsed straight from the GLB, so these are not assumptions:

- **15 meshes across 16 nodes** — a designed 3D level, not one ground sheet. The
  server trimeshes every mesh primitive (recursive `visit_node`) and the client
  collider now collects *all* mesh nodes to match (was: first mesh only).
- **394 triangles.** Light — collider build and per-tick queries are negligible.
- Raw bbox: X, Y, Z all ∈ [−1, 1] → raw size **2 × 2 × 2**. Unlike the old
  ground sheet, this level has full vertical extent (real floors/walls/height).
- At `MAP_SCALE = 40`: world span ≈ **80 × 80 × 80 m**, ground Y ∈ [−40, +40],
  comfortably inside `WORLD_BOUND = 195`. Ground casts down from y=1000 and hits
  the mesh at the origin (~1.68 m). `MAP_SCALE` is the one design dial for world
  size — tune it in `common/src/map.rs`; both sides read it.

> Superseded the original 101,224-tri / 1-mesh flat map (`MAP_SCALE = 200`). The
> new level lives at `assets/map.glb`, copied into `fyrox-client/data/map.glb`
> (same UUID, so no registry change) which both client and server load.

---

## Cost

### Runtime (server, per tick)
- **Character movement** = one `KinematicCharacterController::move_shape` per
  moving character. Internally that's a shape-cast of the capsule against the
  static map collider via the `QueryPipeline` (BVH/QBVH), so it's ~`O(log tris)`
  node tests, not 101k — a handful of microseconds each including the slide
  iterations.
- **`QueryPipeline` update** = the static map collider is built once and never
  moves, so its BVH is not rebuilt per tick. Only kinematic character positions
  change; keeping characters *out* of the query set (map-only collision, below)
  means near-zero per-tick pipeline maintenance.
- **No dynamics solver yet.** With only a static map + kinematic characters we do
  **not** call `PhysicsPipeline::step` (no rigid-body integration/contacts to
  solve) — just the character controller + query pipeline. The full solver cost
  arrives only when we add dynamic bodies (the whole reason we're on rapier).
- Total: 20 players + 30 enemies ≈ 50 `move_shape` calls/tick at 20 Hz — well
  under a millisecond, versus the 50 ms tick budget.
- ⚠️ **ASSUMPTION (perf):** costs are from rapier's general characteristics, not
  measured on this mesh. Bench if character counts reach the hundreds, or once
  the dynamics solver is running.

  Contrast: the heightfield was ~4 array reads + a lerp per query, and raw parry
  ~1–2 rays; rapier's controller is heavier per character but still negligible at
  MMO-lobby scale, and it hands us slopes/steps/sliding for free.

### Memory (server)
- Static trimesh collider (verts + index triples + QBVH) ≈ **a few MB**, one-time.
- rapier's `RigidBodySet` / `ColliderSet` / `IslandManager` / `QueryPipeline`
  bookkeeping: negligible at these counts.

### Startup
- One-time glTF parse + trimesh collider build at server boot (the 21 MB GLB).
  Expect a short load pause (tenths of a second to low seconds). Logged; once.

### Dependencies / build
- Server gains **`rapier3d`** (pulls `parry3d` + `nalgebra`) and **`gltf`**.
  Pure Rust, no system libs, but rapier is a **bigger dependency** than raw parry
  — first build adds meaningful compile time (incremental is fine).
- `common` stays dependency-free (only a scale constant added there).
- ⚠️ **ASSUMPTION / DECISION (deps — the big one):** the main workspace's
  `[patch.crates-io]` redirects **all** `rapier3d` to the vendored
  `0.35.0-glamx0.2` glam build (for `bevy_rapier3d 0.36` on the legacy Bevy
  `client`). A server dep on `rapier3d` would inherit that patched glam variant,
  not a clean upstream rapier. **Recommended fix (matches existing precedent):
  exclude `server` from the main workspace** — `fyrox-client` is already excluded
  for this exact reason (see the workspace `exclude` comment). The server keeps
  its `bevy-physics-common = { path = "../common" }` dep across the boundary just
  like `fyrox-client` does, and picks a clean `rapier3d` in its own lockfile.
  - Alternative A: keep `server` in-workspace and just use the vendored glam
    rapier 0.35 (convert `common::Vec3` ↔ glam). Reuses what's there, but ties
    the server to a Bevy-specific fork.
  - Alternative B (cleanest long-term): once the Bevy `client` is fully retired
    by the Fyrox migration, delete the `client` member + the `rapier3d` patch
    entirely; then any workspace crate can use upstream rapier with no isolation.
- ⚠️ **ASSUMPTION (rapier version):** pending the decision above. If isolated,
  pick a current stable `rapier3d` (e.g. 0.22.x); if we want the collider repr
  to line up with the Fyrox client (`parry3d 0.26`), match rapier's parry
  accordingly. Pin at implementation time.

### Engineering effort
- ~1 new server physics module (~200–250 lines: build world, per-tick character
  moves, ground/spawn queries) + ~4 small edits to wire it in + 1 shared constant
  + workspace-isolation change + 1 client edit to render the mesh. ~½–1 day, most
  of it in the workspace/dep untangle and tuning controller params
  (`offset`, `max_slope_climb_angle`, `min_slope_slide_angle`, autostep).

---

## Step 1 — `common`: one shared scale constant (keeps `common` dep-free)

`common/src/lib.rs`: add `pub mod map;`

`common/src/map.rs`:
```rust
/// Uniform scale applied to raw `map.glb` geometry to place it in the world.
/// The client's render transform and the server's collider MUST both use this.
pub const MAP_SCALE: f32 = 200.0;
/// Default asset path, relative to the workspace root (cargo run cwd).
pub const MAP_PATH: &str = "fyrox-client/data/map.glb";
```
⚠️ **ASSUMPTION:** `MAP_SCALE = 200` is a design choice (see Verified facts —
it fits the world). Tune if you want a bigger/smaller world; both sides read
this one value, so they stay consistent by construction.

---

## Step 2 — Server: deps + workspace isolation

Per the **Cost → Dependencies** decision, isolate the server from the vendored
`rapier3d` patch. Recommended: remove `"server"` from the main workspace
`members` and add it to `exclude` (alongside `fyrox-client`), giving it its own
`Cargo.toml`/lockfile with a clean upstream rapier.

`server/Cargo.toml`:
```toml
rapier3d = "0.22"  # ⚠️ pin at impl time — see version assumption in Cost
gltf = { version = "1.4", default-features = false, features = ["import", "utils"] }
```
⚠️ **ASSUMPTION:** exact rapier version + whether the server becomes its own
workspace vs. Alternative A/B in Cost. Settle before writing code — it changes
imports (`rapier3d::prelude::*`), the math type (nalgebra vs glam), and the
lockfile layout.

---

## Step 3 — Server: the physics world (`server/src/world/physics.rs`)

A process-global `OnceLock<Option<MapPhysics>>`, mirroring the existing global
`terrain::height`. Built once from `$MAP_PATH` (default `proto::map::MAP_PATH`).
When the asset is missing (e.g. `cargo test` runs from the crate dir, so the
relative path won't resolve), callers **fall back to `terrain::height`**, keeping
tests hermetic and never shipping the 21 MB asset into them.

```rust
use rapier3d::prelude::*;

pub struct MapPhysics {
    bodies: RigidBodySet,           // empty for now (kinematic chars aren't registered)
    colliders: ColliderSet,         // one static trimesh: the map
    query: QueryPipeline,           // BVH over `colliders`, built once
    controller: KinematicCharacterController,
    map_handle: ColliderHandle,
    pub tri_count: usize,
}

impl MapPhysics {
    // Load map.glb, apply MAP_SCALE → Vec<Point3>, Vec<[u32;3]> → a fixed
    // ColliderBuilder::trimesh(...) inserted into `colliders`; query.update(...).
    // (Honours each node's transform × scale; shipped map is one identity node.)
    pub fn load(path: &str) -> Result<Self, String> { /* gltf → trimesh collider */ }

    // Move a capsule from `pos` by `desired` (world-space), letting the
    // controller resolve ground/slopes/steps/walls. Returns the corrected
    // translation + whether it's grounded.
    pub fn move_character(&self, pos: Vec3, desired: Vec3, radius: f32, half_height: f32)
        -> (Vec3 /* new pos */, bool /* grounded */)
    {
        let shape = Capsule::new_y(half_height, radius);
        let start = Isometry::translation(pos.x, pos.y, pos.z);
        let mvt = self.controller.move_shape(
            /*dt*/ 1.0, &self.bodies, &self.colliders, &self.query,
            &shape, &start, vector![desired.x, desired.y, desired.z],
            QueryFilter::default(), |_collision| {},
        );
        // apply mvt.translation to pos; grounded = mvt.grounded
    }

    // Straight-down shape/ray query for seating spawns & non-moving reseat.
    pub fn ground_height(&self, x: f32, z: f32) -> Option<f32> { /* cast_ray via query */ }
}

// Free fns over the global: ground_height(x,z) -> Option<f32>,
//                           move_character(...) -> (Vec3, bool)  (identity move if unloaded)
```

The controller does the work a flat height field can't: `max_slope_climb_angle`,
`min_slope_slide_angle`, autostep (small ledges), and wall sliding. Feed it
`desired = velocity*dt` plus a downward bias for gravity/ground-stick; it returns
the corrected motion and `grounded` (usable for jump logic later).

⚠️ **ASSUMPTIONS (rapier API):** confirm against the compiler at the pinned
version — `KinematicCharacterController::move_shape` argument order/return
(`EffectiveCharacterMovement { translation, grounded }`), `Capsule::new_y(half,
radius)`, `ColliderBuilder::trimesh(vertices, indices)` (returns `Result` in
newer rapier), and `QueryPipeline::update`/`cast_ray`. rapier's prelude re-exports
its nalgebra (`vector!`, `Isometry`, `Point`).
⚠️ **ASSUMPTION (no overhangs):** the ground query takes the topmost surface, so
caves/overhangs aren't walkable underneath — the controller still blocks true
vertical faces. Fine for this map.
⚠️ **ASSUMPTION (char-char collision):** characters are moved against the *map
only* (not registered as colliders), so players don't yet collide with each
other/enemies. When we want that, insert capsule colliders per character and add
them to the query set — a natural rapier extension, deferred for now.

Ship with a unit test that builds a tiny hand-made quad+wall trimesh collider (no
asset) and asserts: flat ground reads back its height; a `move_character` into
the wall is stopped/slid. Exercises the rapier glue without the 21 MB file.

---

## Step 4 — Server: wire it into the sim (`server/src/world/mod.rs`)

1. `mod physics;` at the top of `world/mod.rs`.
2. `ground_at` delegates to the physics world, falling back to terrain:
   ```rust
   fn ground_at(x: f32, z: f32) -> f32 {
       physics::ground_height(x, z).unwrap_or_else(|| terrain::height(x, z))
           + terrain::PLAYER_FEET_OFFSET
   }
   ```
   Every existing caller (spawn, respawn, enemy seating, tests) follows the map
   automatically — no other edits needed for Y.
3. In `step`, drive the character through the controller **instead of** the
   raw `position += velocity*dt` + manual ground snap:
   ```rust
   let desired = player.velocity.scale(dt);            // world-space intent
   let (moved, _grounded) =
       physics::move_character(player.position, desired, obstacles::PLAYER_RADIUS, 0.5);
   player.position = moved;
   clamp_to_world(&mut player.position);
   player.position = obstacles::resolve(player.position, obstacles::PLAYER_RADIUS, obstacles);
   player.position.y = ground_at(player.position.x, player.position.z);
   ```
   `physics` and `players` are disjoint fields, so the borrow is fine (same as
   `obstacles` today). `move_shape` takes `&self` (immutable) — the character
   isn't in the body set — so a shared global works without `&mut`.

⚠️ **ASSUMPTION (double ground-snap):** the controller already resolves Y, then
`ground_at` snaps again. Keep the explicit snap while characters are kinematic
and gravity-free (it guarantees they sit exactly on the surface); once we add
real gravity/jump via the controller's `grounded` flag, drop the manual snap and
let the controller own Y. Don't run both once vertical motion is real.
⚠️ **ASSUMPTION (props):** the procedural houses/trees/rocks in
`common::obstacles` are placed via the *old* terrain and don't exist on the real
mesh. We keep `obstacles::resolve` (harmless circle/box push-out) but those props
float unless we drop `spawn_props` on the client and remove the footprints — or,
later, bake them in as rapier colliders. Decide separately; not required for map
collision to work.

---

## Step 5 — Server: pick a valid spawn on the new map

`add_player` currently fans around the old town at `x = −30`.
```rust
// ⚠️ ASSUMED spawn near map origin — set to a real flat spot on the map.
let (sx, sz) = (angle.cos() * 6.0, angle.sin() * 6.0);
let pos = Vec3::new(sx, ground_at(sx, sz), sz);
```
`ground_at` now ray-casts the real surface, so the player lands on the mesh.
Same for the enemy camp placements in `spawn_enemies` (they'll seat on the map).

---

## Step 6 — Client (Fyrox): render + collide against the real mesh

`fyrox-client/game/src/game.rs`, in `build_scene` (currently `build_terrain(&mut
scene);` at game.rs:274) — instantiate the model and scale it by the shared
constant:
```rust
if let Ok(map) = block_on(context.resource_manager.request::<Model>("data/map.glb")) {
    let root = map.instantiate(&mut scene);
    let s = proto::map::MAP_SCALE;
    scene.graph[root].local_transform_mut().set_scale(Vector3::new(s, s, s));
}
```
Character seating already routes through `terrain::height` (game.rs:307, :558).
⚠️ **ASSUMPTION (client seating):** for the client to match the server it must
seat on the *same* mesh. Fyrox ships with rapier already, so the natural path is
(a) build a matching trimesh collider from the instantiated map on the client and
seat/predict against it, or (b) lift the `MapPhysics` loader into `common` once
the dep story allows and share one collider both sides. Until then the client
still uses `terrain::height` and will visually drift from the server on the real
map — resolve this as part of Step 6, not after.
⚠️ **ASSUMPTION:** `request::<Model>("data/map.glb")` resolves by path like
`character.glb`. If it errors, add `map.glb`'s UUID to `data/resources.registry`.

---

## Verifying agreement

Walk to a landmark and confirm the character stays on the visible surface. It
does **iff** server collider `MAP_SCALE` == client render `MAP_SCALE` **and**
both seat on the same mesh (Step 6 caveat). A mismatch reads as floating or
sinking that grows with distance from origin.

---

## Why not the baked heightfield (the earlier draft)

A 512×512 grid of ground samples is cheaper (array read + lerp vs a BVH ray) and
needs no physics deps — but it throws away all vertical geometry: no walls you
can't walk through, no cliffs, no overhangs. It also needs an **offline bake
step** that must be re-run on every map re-export and kept scale-synced by hand.

The rapier approach costs a little more per tick (still sub-ms here), a bigger
dependency, and the workspace-isolation untangle — but buys: real
walls/cliffs/slopes/steps, no bake step, the collider is the *exact* geometry the
client renders (client/server agreement is structural, not maintained), and a
full physics world to grow into (pushables, projectile bodies, ragdolls,
triggers) instead of a throwaway query layer. Given you want an authoritative
server, are happy to run a physics engine on it, and expect more physics later,
this is the right trade.
