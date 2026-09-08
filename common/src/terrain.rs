//! The authoritative terrain height field, shared by the client (which builds
//! the visible mesh + heightfield collider from it) and the server (which seats
//! players on it). Keeping it here — pure `f32` math, no bevy/glam — means both
//! sides agree on the ground byte-for-byte.

// ---------------------------------------------------------------------------
// World tuning constants
// ---------------------------------------------------------------------------

/// Side length of the (square) world, in metres.
pub const WORLD_SIZE: f32 = 400.0;
/// Height of the flat water surface. Terrain carved below this reads as river.
pub const WATER_LEVEL: f32 = 2.2;
/// Centre of the little village (Goldshire-ish) on the west bank.
pub const TOWN_CENTER_X: f32 = -30.0;
pub const TOWN_CENTER_Z: f32 = 0.0;
/// Flat plateau height the village sits on.
pub const TOWN_HEIGHT: f32 = 5.0;

/// Distance from the terrain surface to a standing character's origin — half the
/// capsule height (0.5) plus its radius (0.4). The server adds this to
/// [`height`] so its players rest on the ground the same way the client's
/// kinematic controller does.
pub const PLAYER_FEET_OFFSET: f32 = 0.9;

// ---------------------------------------------------------------------------
// Deterministic value noise
// ---------------------------------------------------------------------------

pub fn hash2(x: i32, z: i32) -> f32 {
    let n = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((z as u32).wrapping_mul(668_265_263));
    let mut h = n ^ (n >> 13);
    h = h.wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0x00ff_ffff) as f32 / 0x00ff_ffff as f32
}

pub fn smoother(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Value noise in `[0, 1]`.
pub fn value_noise(x: f32, z: f32) -> f32 {
    let xi = x.floor();
    let zi = z.floor();
    let xf = x - xi;
    let zf = z - zi;
    let (xi, zi) = (xi as i32, zi as i32);

    let v00 = hash2(xi, zi);
    let v10 = hash2(xi + 1, zi);
    let v01 = hash2(xi, zi + 1);
    let v11 = hash2(xi + 1, zi + 1);

    let sx = smoother(xf);
    let sz = smoother(zf);
    let a = v00 + (v10 - v00) * sx;
    let b = v01 + (v11 - v01) * sx;
    a + (b - a) * sz
}

/// Fractal brownian motion in roughly `[-1, 1]`.
pub fn fbm(mut x: f32, mut z: f32, octaves: u32) -> f32 {
    let mut amp = 1.0;
    let mut sum = 0.0;
    let mut norm = 0.0;
    for _ in 0..octaves {
        sum += (value_noise(x, z) * 2.0 - 1.0) * amp;
        norm += amp;
        amp *= 0.5;
        x *= 2.0;
        z *= 2.0;
    }
    sum / norm
}

// ---------------------------------------------------------------------------
// Terrain shaping
// ---------------------------------------------------------------------------

/// Meandering centre-line of the river (its x position for a given z).
pub fn river_center_x(z: f32) -> f32 {
    40.0 * (z * 0.012).sin() + 18.0 * (z * 0.028).cos()
}

/// Gentle east-west cart road (its z position for a given x).
pub fn road_center_z(x: f32) -> f32 {
    10.0 * (x * 0.02).sin()
}

/// The `y` component of the surface normal (finite differences), used for slope
/// tests (e.g. keeping trees off steep ground). `1.0` on flat ground, smaller on
/// slopes. Matches the client's `terrain_normal(..).y`.
pub fn normal_y(x: f32, z: f32) -> f32 {
    let e = 1.0;
    let nx = height(x - e, z) - height(x + e, z);
    let ny = 2.0 * e;
    let nz = height(x, z - e) - height(x, z + e);
    ny / (nx * nx + ny * ny + nz * nz).sqrt()
}

/// The authoritative height of the ground at a world `(x, z)` — used both to
/// build the visible mesh/collider and to seat every player and prop.
pub fn height(x: f32, z: f32) -> f32 {
    // Broad rolling hills, kept comfortably above the water except where we
    // deliberately carve the river.
    let mut h = fbm(x * 0.010, z * 0.010, 4) * 7.0 + 13.0;
    h += fbm(x * 0.045 + 11.0, z * 0.045 - 7.0, 3) * 1.6;

    // Carve the river valley.
    let d = (x - river_center_x(z)).abs();
    let valley = 22.0;
    if d < valley {
        let t = smoother(d / valley); // 0 at the centre, 1 at the banks
        let floor = WATER_LEVEL - 1.3;
        h = floor + (h - floor) * (t * t);
    }

    // Flatten the village onto a gentle plateau.
    let td = ((x - TOWN_CENTER_X).powi(2) + (z - TOWN_CENTER_Z).powi(2)).sqrt();
    if td < 48.0 {
        let w = 1.0 - smoother(((td - 16.0).max(0.0)) / 32.0);
        h += (TOWN_HEIGHT - h) * w;
    }

    h
}
