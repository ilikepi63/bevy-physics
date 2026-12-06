//! The dungeon population: where every mob pack and boss lives on the real map.
//!
//! Coordinates come from the `physics::tests::dungeon_survey` flood fill (run it
//! with `cargo test --release -- --ignored dungeon_survey --nocapture`), which
//! walks the real `map.glb` with the server's character controller from the
//! spawn. The walkable route, in order of path distance from the spawn:
//!
//! 1. Spawn room        x  46..72, z -94..-64   (training dummy)
//! 2. West corridor     x -10..46, z -84..-68   (+ north side room x 0..36, z -102..-86)
//! 3. Great west hall   x -68..-26, z -88..-4
//! 4. South-west nook   x -56..-44, z  -2..22
//! 5. East passage      x -56..0,   z   8..22
//! 6. The arena         x   0..56,  z -20..48   (deepest point ~ (52, 37))
//!
//! `dungeon_placements_reachable` (ignored, real map) re-checks every position
//! below against that flood fill, so a map re-export that moves walls fails a
//! test instead of silently stranding mobs inside geometry.

use bevy_physics_common::EnemyKind::{self, *};

/// Training dummy, a few metres from the spawn.
pub const DUMMY: (f32, f32) = (52.0, -85.0);

/// Boss 1 — Gorrak the Gate Warden, in the north side room off the corridor.
pub const BOSS_GATE_WARDEN: (f32, f32) = (20.0, -95.0);
/// Boss 2 — the Bone Colossus, mid-way down the great west hall.
pub const BOSS_BONE_COLOSSUS: (f32, f32) = (-48.0, -38.0);
/// Boss 3 — Vael, the Hollow King, at the far side of the arena.
pub const BOSS_HOLLOW_KING: (f32, f32) = (36.0, 22.0);

/// The bosses with their arenas, in progression order.
pub const BOSSES: [(EnemyKind, (f32, f32)); 3] = [
    (GateWarden, BOSS_GATE_WARDEN),
    (BoneColossus, BOSS_BONE_COLOSSUS),
    (HollowKing, BOSS_HOLLOW_KING),
];

/// Mob packs along the route: (x, z, kind). Packs are 2-3 bodies a few metres
/// apart so they pull together (aggro is line-of-sight within ~12 m).
pub const MOBS: &[(f32, f32, EnemyKind)] = &[
    // 2. West corridor — first pulls just outside the spawn room.
    (36.0, -80.0, Grunt),
    (36.0, -73.0, Grunt),
    (20.0, -79.0, Runner),
    (18.0, -72.0, Grunt),
    (2.0, -80.0, Brute),
    (5.0, -73.0, Grunt),
    // North side room — the Gate Warden's guards.
    (6.0, -91.0, Grunt),
    (9.0, -97.0, Runner),
    (33.0, -91.0, Grunt),
    (31.0, -98.0, Runner),
    // 3. Great west hall — entrance.
    (-18.0, -79.0, Grunt),
    (-22.0, -73.0, Runner),
    // Hall, north end.
    (-40.0, -82.0, Grunt),
    (-36.0, -77.0, Grunt),
    (-44.0, -76.0, Runner),
    (-60.0, -66.0, Brute),
    (-56.0, -61.0, Grunt),
    // Hall, middle (around the Colossus).
    (-34.0, -56.0, Runner),
    (-30.0, -52.0, Runner),
    (-38.0, -50.0, Runner),
    (-62.0, -42.0, Grunt),
    (-62.0, -34.0, Grunt),
    // Hall, south end.
    (-60.0, -21.0, Grunt),
    (-56.0, -16.0, Brute),
    (-34.0, -17.0, Grunt),
    (-30.0, -12.0, Grunt),
    // 4. South-west nook.
    (-52.0, 3.0, Brute),
    (-48.0, 9.0, Grunt),
    // 5. East passage.
    (-30.0, 13.0, Runner),
    (-26.0, 18.0, Runner),
    (-14.0, 12.0, Grunt),
    (-10.0, 18.0, Grunt),
    // 6. The arena — packs around the Hollow King.
    (6.0, 5.0, Brute),
    (10.0, 0.0, Grunt),
    (24.0, -12.0, Grunt),
    (28.0, -8.0, Grunt),
    (14.0, 34.0, Grunt),
    (18.0, 39.0, Runner),
    (44.0, 6.0, Brute),
    (47.0, 31.0, Brute),
];
