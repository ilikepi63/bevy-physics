//! Server-side map physics: the real `map.glb` mesh as a static rapier trimesh
//! collider. It backs three things — authoritative player movement (kinematic
//! character controller), ground seating for spawns, and (later) ability
//! line-of-sight / range queries and enemy navigation. One geometry, scaled by
//! the shared `map::MAP_SCALE`, so the collider is byte-for-byte the surface the
//! client renders.
//!
//! Built once into a process-global `OnceLock`. When the asset can't be found
//! (e.g. `cargo test` runs from the crate dir, so the workspace-relative path
//! won't resolve), the global stays `None` and callers fall back to the flat
//! `terrain::height` field — keeping tests hermetic and asset-free.

use std::sync::OnceLock;

use bevy_physics_common::map;
use bevy_physics_common::Vec3;
use rapier3d::control::{
    CharacterAutostep, CharacterLength, EffectiveCharacterMovement, KinematicCharacterController,
};
use rapier3d::na::{Matrix4, Point3};
use rapier3d::prelude::*;

/// A loaded static map, plus the query/controller machinery to move against it.
pub struct MapPhysics {
    /// Empty: kinematic characters aren't registered as bodies (map-only
    /// collision). Kept because `move_shape` requires a `&RigidBodySet`.
    bodies: RigidBodySet,
    /// One static trimesh collider: the map.
    colliders: ColliderSet,
    /// BVH over `colliders`, built once (the map never moves).
    query: QueryPipeline,
    controller: KinematicCharacterController,
    pub tri_count: usize,
}

impl MapPhysics {
    /// Load `map.glb` from `path`, apply `MAP_SCALE`, and build the static
    /// trimesh collider + query pipeline.
    pub fn load(path: &str) -> Result<Self, String> {
        let (vertices, indices) = load_trimesh(path)?;
        let tri_count = indices.len();

        let mut colliders = ColliderSet::new();
        colliders.insert(ColliderBuilder::trimesh(vertices, indices).build());

        let mut query = QueryPipeline::new();
        query.update(&colliders);

        // Climb small ledges/steps up to the client's `STEP_UP` (0.6 m) — rapier's
        // default has autostep OFF, which left the server blocked by curbs and
        // floor seams the client walks straight over (client/server drift, and
        // enemies stuck in their spawn rooms).
        let controller = KinematicCharacterController {
            offset: CharacterLength::Absolute(0.05),
            autostep: Some(CharacterAutostep {
                max_height: CharacterLength::Absolute(0.6),
                min_width: CharacterLength::Absolute(0.2),
                include_dynamic_bodies: false,
            }),
            max_slope_climb_angle: 50f32.to_radians(),
            ..KinematicCharacterController::default()
        };

        Ok(Self {
            bodies: RigidBodySet::new(),
            colliders,
            query,
            controller,
            tri_count,
        })
    }

    /// Move a capsule from `pos` by `desired` (world-space), letting the
    /// controller resolve ground / slopes / steps / walls. Returns the corrected
    /// world position and whether the capsule ended up grounded.
    pub fn move_character(
        &self,
        pos: Vec3,
        desired: Vec3,
        radius: f32,
        half_height: f32,
    ) -> (Vec3, bool) {
        let shape = Capsule::new_y(half_height, radius);
        let start = Isometry::translation(pos.x, pos.y, pos.z);
        let mvt: EffectiveCharacterMovement = self.controller.move_shape(
            1.0, // `desired` is already the full frame displacement
            &self.bodies,
            &self.colliders,
            &self.query,
            &shape,
            &start,
            vector![desired.x, desired.y, desired.z],
            QueryFilter::default(),
            |_collision| {},
        );
        let t = mvt.translation;
        (
            Vec3::new(pos.x + t.x, pos.y + t.y, pos.z + t.z),
            mvt.grounded,
        )
    }

    /// Floor height beneath `(x, z)`, found by casting a ray *down from `from_y`*
    /// and taking the first surface below. Because this map is a 3D level (stacked
    /// floors, ceilings, arches), seating relative to the caller's current height
    /// avoids snapping onto geometry overhead — pass a large `from_y` for spawns
    /// (topmost surface) and `current_y + step` for a moving character. Returns
    /// `None` if the ray misses the map.
    pub fn ground_height(&self, x: f32, z: f32, from_y: f32) -> Option<f32> {
        let ray = Ray::new(point![x, from_y, z], vector![0.0, -1.0, 0.0]);
        self.query
            .cast_ray(
                &self.bodies,
                &self.colliders,
                &ray,
                from_y + 10_000.0,
                true,
                QueryFilter::default(),
            )
            .map(|(_handle, toi)| from_y - toi)
    }

    /// True when nothing in the map blocks the straight segment `a → b`.
    pub fn line_of_sight(&self, a: Vec3, b: Vec3) -> bool {
        let d = b.sub(a);
        let len = d.length();
        if len < 1e-3 {
            return true;
        }
        let ray = Ray::new(point![a.x, a.y, a.z], vector![d.x / len, d.y / len, d.z / len]);
        self.query
            .cast_ray(&self.bodies, &self.colliders, &ray, len, true, QueryFilter::default())
            .is_none()
    }
}

/// Parse a glTF file into a single merged trimesh (`MAP_SCALE`-applied vertices +
/// triangle index triples), honouring each node's world transform.
fn load_trimesh(path: &str) -> Result<(Vec<Point3<f32>>, Vec<[u32; 3]>), String> {
    let (doc, buffers, _images) =
        gltf::import(path).map_err(|e| format!("gltf import {path}: {e}"))?;

    let mut vertices: Vec<Point3<f32>> = Vec::new();
    let mut indices: Vec<[u32; 3]> = Vec::new();

    for scene in doc.scenes() {
        for node in scene.nodes() {
            visit_node(&node, Matrix4::identity(), &buffers, &mut vertices, &mut indices);
        }
    }

    if indices.is_empty() {
        return Err(format!("{path}: no triangles found"));
    }
    Ok((vertices, indices))
}

/// Recursively accumulate node transforms and append each mesh primitive's
/// (scaled, transformed) triangles.
fn visit_node(
    node: &gltf::Node,
    parent: Matrix4<f32>,
    buffers: &[gltf::buffer::Data],
    vertices: &mut Vec<Point3<f32>>,
    indices: &mut Vec<[u32; 3]>,
) {
    // gltf `matrix()` is column-major `[[f32;4];4]` (each inner array a column) —
    // exactly nalgebra's column-major memory order.
    let local = Matrix4::from_column_slice(&node.transform().matrix().concat());
    let global = parent * local;

    if let Some(mesh) = node.mesh() {
        for prim in mesh.primitives() {
            let reader = prim.reader(|b| buffers.get(b.index()).map(|d| d.0.as_slice()));
            let Some(positions) = reader.read_positions() else {
                continue;
            };
            let base = vertices.len() as u32;
            for p in positions {
                let world = global.transform_point(&Point3::new(p[0], p[1], p[2]));
                vertices.push(Point3::new(
                    world.x * map::MAP_SCALE,
                    world.y * map::MAP_SCALE,
                    world.z * map::MAP_SCALE,
                ));
            }
            match reader.read_indices() {
                Some(idx) => {
                    let flat: Vec<u32> = idx.into_u32().collect();
                    for t in flat.chunks_exact(3) {
                        indices.push([base + t[0], base + t[1], base + t[2]]);
                    }
                }
                // Non-indexed: consecutive triples.
                None => {
                    let added = vertices.len() as u32 - base;
                    let mut i = 0;
                    while i + 2 < added {
                        indices.push([base + i, base + i + 1, base + i + 2]);
                        i += 3;
                    }
                }
            }
        }
    }

    for child in node.children() {
        visit_node(&child, global, buffers, vertices, indices);
    }
}

// ---------------------------------------------------------------------------
// Process-global map, loaded once on first access.
// ---------------------------------------------------------------------------

static MAP: OnceLock<Option<MapPhysics>> = OnceLock::new();

/// The global map physics, or `None` if the asset couldn't be loaded (tests /
/// missing asset). Logs the outcome exactly once.
fn global() -> Option<&'static MapPhysics> {
    MAP.get_or_init(|| match MapPhysics::load(map::MAP_PATH) {
        Ok(m) => {
            println!(
                "[server] map physics loaded: {} tris from {}",
                m.tri_count, map::MAP_PATH
            );
            Some(m)
        }
        Err(e) => {
            println!("[server] map physics unavailable ({e}); falling back to terrain height");
            None
        }
    })
    .as_ref()
}

/// Floor height beneath `(x, z)`, cast down from `from_y` (see the method docs).
/// `None` if the map is unloaded or the point is off the mesh — callers fall back
/// to `terrain::height`.
pub fn ground_height(x: f32, z: f32, from_y: f32) -> Option<f32> {
    global().and_then(|m| m.ground_height(x, z, from_y))
}

/// Resolve a capsule move against the map. When the map is unloaded, applies the
/// move verbatim and reports not-grounded (caller's terrain snap takes over).
pub fn move_character(pos: Vec3, desired: Vec3, radius: f32, half_height: f32) -> (Vec3, bool) {
    match global() {
        Some(m) => m.move_character(pos, desired, radius, half_height),
        None => (pos.add(desired), false),
    }
}

/// Unobstructed sight line between two points (always true when the map is
/// unloaded — tests / missing asset). Used for enemy aggro, so mobs don't
/// notice players through dungeon walls.
pub fn line_of_sight(a: Vec3, b: Vec3) -> bool {
    global().map_or(true, |m| m.line_of_sight(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x2 flat quad on the XZ plane at y=0, plus a vertical wall at x=1, built
    /// by hand (no asset) — exercises the rapier glue hermetically.
    fn test_map() -> MapPhysics {
        let vertices = vec![
            // floor quad (y=0), x,z in [-1,1]
            point![-1.0, 0.0, -1.0],
            point![1.0, 0.0, -1.0],
            point![1.0, 0.0, 1.0],
            point![-1.0, 0.0, 1.0],
            // wall quad at x=1, rising to y=2
            point![1.0, 0.0, -1.0],
            point![1.0, 2.0, -1.0],
            point![1.0, 2.0, 1.0],
            point![1.0, 0.0, 1.0],
        ];
        let indices = vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]];
        let mut colliders = ColliderSet::new();
        colliders.insert(ColliderBuilder::trimesh(vertices, indices).build());
        let mut query = QueryPipeline::new();
        query.update(&colliders);
        MapPhysics {
            bodies: RigidBodySet::new(),
            colliders,
            query,
            controller: KinematicCharacterController::default(),
            tri_count: 4,
        }
    }

    #[test]
    fn ground_reads_flat_floor() {
        let m = test_map();
        let h = m.ground_height(0.0, 0.0, 100.0).expect("should hit floor");
        assert!((h - 0.0).abs() < 1e-3, "floor height {h}");
    }

    /// Loads the real shipped `map.glb` (workspace asset, not in the test tree),
    /// so it's `#[ignore]`d by default. Run: `cargo test -- --ignored real_map`.
    #[test]
    #[ignore]
    fn real_map_loads() {
        let m = real_map();
        assert!(m.tri_count > 0, "map should have triangles");
    }


    const SURVEY_CELL: f32 = 2.0;

    fn real_map() -> MapPhysics {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../fyrox-client/data/map.glb");
        MapPhysics::load(path).expect("real map should load")
    }

    /// Flood-fill the walkable floor from the spawn on a `SURVEY_CELL` grid,
    /// stepping between cells with the real character controller (walls block,
    /// steps climb). Returns cell → (seated position, BFS path distance).
    fn flood_walkable(m: &MapPhysics) -> std::collections::HashMap<(i32, i32), (Vec3, u32)> {
        use std::collections::{HashMap, VecDeque};
        const FEET: f32 = 0.9;
        let (sx, sz) = (bevy_physics_common::SPAWN_X, bevy_physics_common::SPAWN_Z);
        let floor0 = m.ground_height(sx, sz, 5.0).expect("spawn floor");
        let start = Vec3::new(sx, floor0 + FEET, sz);
        let key = |p: Vec3| {
            ((p.x / SURVEY_CELL).round() as i32, (p.z / SURVEY_CELL).round() as i32)
        };
        let mut seen: HashMap<(i32, i32), (Vec3, u32)> = HashMap::new();
        let mut q = VecDeque::new();
        seen.insert(key(start), (start, 0));
        q.push_back(start);
        while let Some(p) = q.pop_front() {
            let d = seen[&key(p)].1;
            for (dx, dz) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let target = Vec3::new(p.x + dx * SURVEY_CELL, p.y, p.z + dz * SURVEY_CELL);
                let mut cur = p;
                for _ in 0..4 {
                    let step = Vec3::new(dx * SURVEY_CELL / 4.0, -0.1, dz * SURVEY_CELL / 4.0);
                    cur = m.move_character(cur, step, 0.4, 0.5).0;
                    if let Some(g) = m.ground_height(cur.x, cur.z, cur.y - FEET + 0.6) {
                        cur.y = g + FEET;
                    }
                }
                let off = ((cur.x - target.x).powi(2) + (cur.z - target.z).powi(2)).sqrt();
                if off > 0.4 || (cur.y - p.y).abs() > 1.5 {
                    continue;
                }
                let snapped = Vec3::new(target.x, cur.y, target.z);
                let k = key(snapped);
                if !seen.contains_key(&k) {
                    seen.insert(k, (snapped, d + 1));
                    q.push_back(snapped);
                }
            }
        }
        seen
    }

    /// Layout survey of the real map (dev tool, `#[ignore]`d): prints the
    /// walkable floor reachable from the spawn as an ASCII plan, each cell
    /// showing its path distance. This is how the camp / boss coordinates in
    /// `world::dungeon` were chosen.
    /// Run: `cargo test --release -- --ignored dungeon_survey --nocapture`.
    #[test]
    #[ignore]
    fn dungeon_survey() {
        let m = real_map();
        let seen = flood_walkable(&m);
        println!("reachable cells: {} ({SURVEY_CELL} m)", seen.len());
        let xs = || seen.keys().map(|k| k.0);
        let zs = || seen.keys().map(|k| k.1);
        let (minx, maxx) = (xs().min().unwrap(), xs().max().unwrap());
        let (minz, maxz) = (zs().min().unwrap(), zs().max().unwrap());
        println!(
            "x from {} m; char = path distance / 10 (base 36)",
            minx as f32 * SURVEY_CELL
        );
        for z in minz..=maxz {
            let row: String = (minx..=maxx)
                .map(|x| match seen.get(&(x, z)) {
                    Some((_, d)) => std::char::from_digit((d / 10).min(35), 36).unwrap(),
                    None => ' ',
                })
                .collect();
            println!("{:5.0} |{row}", z as f32 * SURVEY_CELL);
        }
    }

    /// Every dungeon placement (mobs, bosses, dummy) sits on floor that's
    /// walkable from the spawn — catches a map re-export stranding mobs — and
    /// the bosses get progressively deeper.
    #[test]
    #[ignore]
    fn dungeon_placements_reachable() {
        use crate::world::dungeon;
        let m = real_map();
        let seen = flood_walkable(&m);
        let near = |x: f32, z: f32| {
            seen.values()
                .map(|(p, d)| (((p.x - x).powi(2) + (p.z - z).powi(2)).sqrt(), *d))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap()
        };
        let mut spots: Vec<(String, f32, f32)> =
            vec![("Dummy".into(), dungeon::DUMMY.0, dungeon::DUMMY.1)];
        spots.extend(dungeon::MOBS.iter().map(|&(x, z, k)| (format!("{k:?}"), x, z)));
        spots.extend(dungeon::BOSSES.iter().map(|&(k, (x, z))| (format!("{k:?}"), x, z)));
        let mut bad = Vec::new();
        for (name, x, z) in &spots {
            let (gap, d) = near(*x, *z);
            println!("{name:>12} ({x:6.1},{z:6.1}) gap={gap:.2} path={d}");
            if gap > SURVEY_CELL {
                bad.push(format!("{name} at ({x},{z}) is {gap:.1} m from walkable floor"));
            }
        }
        assert!(bad.is_empty(), "unreachable placements:\n{}", bad.join("\n"));
        let depth: Vec<u32> = dungeon::BOSSES.iter().map(|&(_, (x, z))| near(x, z).1).collect();
        assert!(depth.windows(2).all(|w| w[0] < w[1]), "boss depth order {depth:?}");
    }

    #[test]
    fn wall_stops_horizontal_move() {
        let m = test_map();
        // Start just left of the wall, try to walk +x straight through it.
        let start = Vec3::new(0.5, 0.5, 0.0);
        let (moved, _grounded) = m.move_character(start, Vec3::new(2.0, 0.0, 0.0), 0.2, 0.3);
        assert!(
            moved.x < 1.0,
            "capsule should be stopped before x=1 wall, got x={}",
            moved.x
        );
    }
}
