//! Static world props and their collision footprints — the single source of
//! truth shared by the client (which spawns the visuals + Rapier colliders) and
//! the server (which resolves player movement against the footprints so nobody
//! walks through a house or boulder). Pure `f32`, deterministic, no bevy.
//!
//! Placement mirrors what the client used to build inline in `map.rs`; keep the
//! two in sync by construction — `map::setup_map` iterates [`props`] rather than
//! re-deriving positions.

use crate::terrain;
use crate::Vec3;

/// Horizontal radius of the player capsule (`Collider::capsule_y(0.5, 0.4)`).
pub const PLAYER_RADIUS: f32 = 0.4;

/// A visual prop plus enough parameters for the client to spawn its mesh and for
/// either side to derive a [`Footprint`].
#[derive(Clone, Copy, Debug)]
pub enum Prop {
    House { x: f32, z: f32, yaw: f32, w: f32, h: f32, d: f32 },
    /// `pine` picks the conifer vs oak mesh; `dark` is the sparse pine variant.
    Tree { x: f32, z: f32, scale: f32, pine: bool, dark: bool },
    Rock { x: f32, z: f32, r: f32 },
}

/// A 2D (top-down) collision shape. Props are vertical cylinders/boxes/balls, so
/// XZ shapes resolve them accurately without a full physics engine.
#[derive(Clone, Copy, Debug)]
pub enum Footprint {
    Circle { cx: f32, cz: f32, r: f32 },
    /// Oriented box: half-width along local X, half-depth along local Z, rotated
    /// `yaw` radians about +Y (matching `Quat::from_rotation_y`).
    Rect { cx: f32, cz: f32, hw: f32, hd: f32, yaw: f32 },
}

impl Prop {
    pub fn footprint(&self) -> Footprint {
        match *self {
            Prop::House { x, z, yaw, w, d, .. } => Footprint::Rect {
                cx: x,
                cz: z,
                hw: w * 0.5,
                hd: d * 0.5,
                yaw,
            },
            Prop::Tree { x, z, scale, pine, .. } => Footprint::Circle {
                cx: x,
                cz: z,
                // Trunk collider radius (pine 0.35, oak 0.4), matching map.rs.
                r: (if pine { 0.35 } else { 0.4 }) * scale,
            },
            Prop::Rock { x, z, r } => Footprint::Circle {
                cx: x,
                cz: z,
                r: r * 0.7, // `Collider::ball(r * 0.7)` in map.rs
            },
        }
    }
}

// The Goldshire abbey and well are single, visually unique structures; expose
// their centres so the client places them and the server collides them.
pub const ABBEY_CENTER: (f32, f32) = (terrain::TOWN_CENTER_X, terrain::TOWN_CENTER_Z - 16.0);
pub const WELL_CENTER: (f32, f32) = (terrain::TOWN_CENTER_X - 8.0, terrain::TOWN_CENTER_Z);

/// The four half-timbered houses: `(x, z, yaw, w, h, d)` in world space.
const HOUSES: [(f32, f32, f32, f32, f32, f32); 4] = [
    (-14.0, 6.0, 2.4, 7.0, 4.0, 6.0),
    (-44.0, 8.0, -1.9, 6.0, 3.6, 5.5),
    (-40.0, -6.0, 0.6, 8.0, 4.2, 6.5),
    (-20.0, -8.0, 3.5, 6.5, 3.8, 5.5),
];

/// Every scatterable prop (houses, forest trees, rocks), generated
/// deterministically. The client spawns visuals from this; footprints for
/// collision come from [`static_footprints`].
pub fn props() -> Vec<Prop> {
    let mut v = Vec::new();

    for (x, z, yaw, w, h, d) in HOUSES {
        v.push(Prop::House { x, z, yaw, w, h, d });
    }

    // Forest — jittered grid scatter; skip water, road, town and steep ground.
    let cell = 11.0;
    let half = terrain::WORLD_SIZE * 0.5;
    let n = (terrain::WORLD_SIZE / cell) as i32;
    for iz in -n / 2..n / 2 {
        for ix in -n / 2..n / 2 {
            let jx = (terrain::hash2(ix, iz) - 0.5) * cell * 0.9;
            let jz = (terrain::hash2(ix + 999, iz - 999) - 0.5) * cell * 0.9;
            let x = ix as f32 * cell + jx;
            let z = iz as f32 * cell + jz;
            if x.abs() > half - 6.0 || z.abs() > half - 6.0 {
                continue;
            }
            let h = terrain::height(x, z);
            if h < terrain::WATER_LEVEL + 0.6 {
                continue; // in the river
            }
            let dtc = ((x - terrain::TOWN_CENTER_X).powi(2)
                + (z - terrain::TOWN_CENTER_Z).powi(2))
            .sqrt();
            if dtc < 42.0 {
                continue; // village clearing
            }
            if (z - terrain::road_center_z(x)).abs() < 6.0 {
                continue; // keep the road clear
            }
            if 1.0 - terrain::normal_y(x, z) > 0.4 {
                continue; // too steep
            }
            let density = terrain::hash2(ix - 31, iz + 17);
            if density < 0.35 {
                continue; // natural gaps
            }
            let r = terrain::hash2(ix * 7 + 3, iz * 13 + 5);
            let scale = 0.8 + terrain::hash2(ix + 5, iz + 5) * 0.7;
            v.push(Prop::Tree {
                x,
                z,
                scale,
                pine: r < 0.6,
                dark: r < 0.3,
            });
        }
    }

    // Rocks.
    for i in 0..70i32 {
        let x = (terrain::hash2(i * 3 + 1, i - 4) - 0.5) * (terrain::WORLD_SIZE - 20.0);
        let z = (terrain::hash2(i - 7, i * 5 + 2) - 0.5) * (terrain::WORLD_SIZE - 20.0);
        if terrain::height(x, z) < terrain::WATER_LEVEL + 0.4 {
            continue;
        }
        let r = 0.7 + terrain::hash2(i * 11, i * 2) * 1.8;
        v.push(Prop::Rock { x, z, r });
    }

    v
}

/// All static collision footprints: every [`props`] footprint plus the abbey
/// (nave + tower) and the well.
pub fn static_footprints() -> Vec<Footprint> {
    let mut f: Vec<Footprint> = props().iter().map(Prop::footprint).collect();
    // Abbey nave (14 × 9) and bell tower (4 × 4), axis-aligned.
    f.push(Footprint::Rect {
        cx: ABBEY_CENTER.0,
        cz: ABBEY_CENTER.1,
        hw: 7.0,
        hd: 4.5,
        yaw: 0.0,
    });
    f.push(Footprint::Rect {
        cx: ABBEY_CENTER.0 - 8.0,
        cz: ABBEY_CENTER.1 + 2.25,
        hw: 2.0,
        hd: 2.0,
        yaw: 0.0,
    });
    // Well (cylinder radius 1.1).
    f.push(Footprint::Circle {
        cx: WELL_CENTER.0,
        cz: WELL_CENTER.1,
        r: 1.1,
    });
    f
}

impl Footprint {
    /// Push a disc of `radius` at `(x, z)` out of this footprint if it overlaps,
    /// returning the corrected `(x, z)`. No-op when there's no overlap.
    pub fn push_out(&self, x: f32, z: f32, radius: f32) -> (f32, f32) {
        match *self {
            Footprint::Circle { cx, cz, r } => {
                let (dx, dz) = (x - cx, z - cz);
                let min = radius + r;
                let d2 = dx * dx + dz * dz;
                if d2 >= min * min {
                    return (x, z);
                }
                let d = d2.sqrt();
                if d > 1e-6 {
                    let s = min / d;
                    (cx + dx * s, cz + dz * s)
                } else {
                    (cx + min, cz) // dead centre: pick an arbitrary axis
                }
            }
            Footprint::Rect { cx, cz, hw, hd, yaw } => {
                let (s, c) = yaw.sin_cos();
                // World offset → box-local frame (inverse of from_rotation_y).
                let (px, pz) = (x - cx, z - cz);
                let mut lx = px * c - pz * s;
                let mut lz = px * s + pz * c;

                if lx.abs() <= hw && lz.abs() <= hd {
                    // Inside the box: eject along the axis of least penetration.
                    let ox = hw + radius - lx.abs();
                    let oz = hd + radius - lz.abs();
                    if ox < oz {
                        lx = if lx >= 0.0 { hw + radius } else { -(hw + radius) };
                    } else {
                        lz = if lz >= 0.0 { hd + radius } else { -(hd + radius) };
                    }
                } else {
                    let clx = lx.clamp(-hw, hw);
                    let clz = lz.clamp(-hd, hd);
                    let (dx, dz) = (lx - clx, lz - clz);
                    let d2 = dx * dx + dz * dz;
                    if d2 >= radius * radius {
                        return (x, z); // outside, no overlap
                    }
                    let d = d2.sqrt();
                    if d > 1e-6 {
                        let scale = radius / d;
                        lx = clx + dx * scale;
                        lz = clz + dz * scale;
                    }
                }

                // Local → world.
                (cx + lx * c + lz * s, cz - lx * s + lz * c)
            }
        }
    }
}

/// Resolve `pos` against every footprint (one sequential pass), keeping `y`.
pub fn resolve(pos: Vec3, radius: f32, obstacles: &[Footprint]) -> Vec3 {
    let (mut x, mut z) = (pos.x, pos.z);
    for o in obstacles {
        let (nx, nz) = o.push_out(x, z, radius);
        x = nx;
        z = nz;
    }
    Vec3::new(x, pos.y, z)
}
