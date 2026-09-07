//! Elwynn Forest — a stylised, World-of-Warcraft (Wrath-of-the-Lich-King era)
//! flavoured overworld built entirely from procedural geometry and Bevy
//! primitives.  No external art is required: the terrain is a vertex-coloured
//! height-mesh, and every prop (trees, rocks, houses, the abbey, bridge, well
//! and fences) is assembled from cuboids, cylinders, cones and spheres.
//!
//! The whole thing is deterministic — a small integer-hash value-noise drives
//! the hills, the winding river and the scatter of the forest, so the map looks
//! identical on every run without pulling in an RNG crate.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::VisibilityRange;
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::prelude::*;
use bevy::render::mesh::Indices;
use bevy::render::render_resource::PrimitiveTopology;
use bevy_rapier3d::prelude::*;

use crate::health_bars::PrimaryCamera;
use crate::Floor;

// ---------------------------------------------------------------------------
// World tuning constants
// ---------------------------------------------------------------------------

/// Side length of the (square) world, in metres.
pub const WORLD_SIZE: f32 = 400.0;
const HALF: f32 = WORLD_SIZE * 0.5;
/// Number of quads per side of the terrain grid.
const GRID: usize = 100;
/// Height of the flat water surface.  Anything the terrain carves below this
/// reads as river / pond.
pub const WATER_LEVEL: f32 = 2.2;
/// Centre of the little village (Goldshire-ish) on the west bank.
pub const TOWN_CENTER: Vec2 = Vec2::new(-30.0, 0.0);
const TOWN_HEIGHT: f32 = 5.0;

// ---------------------------------------------------------------------------
// Deterministic value noise
// ---------------------------------------------------------------------------

fn hash2(x: i32, z: i32) -> f32 {
    let n = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((z as u32).wrapping_mul(668_265_263));
    let mut h = n ^ (n >> 13);
    h = h.wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0x00ff_ffff) as f32 / 0x00ff_ffff as f32
}

fn smoother(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Value noise in `[0, 1]`.
fn value_noise(x: f32, z: f32) -> f32 {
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
fn fbm(mut x: f32, mut z: f32, octaves: u32) -> f32 {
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
fn river_center_x(z: f32) -> f32 {
    40.0 * (z * 0.012).sin() + 18.0 * (z * 0.028).cos()
}

/// Gentle east-west cart road (its z position for a given x).
fn road_center_z(x: f32) -> f32 {
    10.0 * (x * 0.02).sin()
}

/// The authoritative height of the ground at a world `(x, z)` — used both to
/// build the visible mesh and to seat every prop on the surface.
pub fn terrain_height(x: f32, z: f32) -> f32 {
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
    let td = (Vec2::new(x, z) - TOWN_CENTER).length();
    if td < 48.0 {
        let w = 1.0 - smoother(((td - 16.0).max(0.0)) / 32.0);
        h = h + (TOWN_HEIGHT - h) * w;
    }

    h
}

/// Approximate surface normal from finite differences of the height field.
fn terrain_normal(x: f32, z: f32) -> Vec3 {
    let e = 1.0;
    let hl = terrain_height(x - e, z);
    let hr = terrain_height(x + e, z);
    let hd = terrain_height(x, z - e);
    let hu = terrain_height(x, z + e);
    Vec3::new(hl - hr, 2.0 * e, hd - hu).normalize()
}

/// Blend two colours.
fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

/// Pick a grass/dirt/rock colour for a terrain vertex.
fn ground_color(x: f32, z: f32, h: f32, slope: f32) -> [f32; 4] {
    let lush = Vec3::new(0.24, 0.42, 0.16);
    let dry = Vec3::new(0.42, 0.46, 0.22);
    let dark = Vec3::new(0.15, 0.28, 0.12);
    let sand = Vec3::new(0.52, 0.47, 0.30);
    let rock = Vec3::new(0.38, 0.36, 0.33);

    // Patchiness from a second, higher-frequency noise field.
    let patch = value_noise(x * 0.08 + 3.0, z * 0.08 - 5.0);
    let mut c = mix(lush, dry, patch);
    c = mix(c, dark, value_noise(x * 0.02, z * 0.02) * 0.4);

    // Sandy margins near the waterline.
    if h < WATER_LEVEL + 1.0 {
        c = mix(sand, c, ((h - WATER_LEVEL) / 1.0).clamp(0.0, 1.0));
    }
    // Rock shows through on steep faces.
    c = mix(c, rock, smoother((slope - 0.45) / 0.35));

    [c.x, c.y, c.z, 1.0]
}

/// Build the terrain mesh plus the vertex / index buffers needed for a matching
/// trimesh collider.
fn build_terrain() -> (Mesh, Vec<Vec3>, Vec<[u32; 3]>) {
    let verts_per_side = GRID + 1;
    let step = WORLD_SIZE / GRID as f32;

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(verts_per_side * verts_per_side);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(positions.capacity());
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(positions.capacity());
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(positions.capacity());
    let mut col_points: Vec<Vec3> = Vec::with_capacity(positions.capacity());

    for iz in 0..verts_per_side {
        for ix in 0..verts_per_side {
            let x = -HALF + ix as f32 * step;
            let z = -HALF + iz as f32 * step;
            let h = terrain_height(x, z);
            let n = terrain_normal(x, z);
            let slope = 1.0 - n.y;

            positions.push([x, h, z]);
            normals.push([n.x, n.y, n.z]);
            colors.push(ground_color(x, z, h, slope));
            uvs.push([ix as f32 / GRID as f32, iz as f32 / GRID as f32]);
            col_points.push(Vec3::new(x, h, z));
        }
    }

    let mut indices: Vec<u32> = Vec::with_capacity(GRID * GRID * 6);
    let mut tri_indices: Vec<[u32; 3]> = Vec::with_capacity(GRID * GRID * 2);
    for iz in 0..GRID {
        for ix in 0..GRID {
            let i = (iz * verts_per_side + ix) as u32;
            let right = i + 1;
            let down = i + verts_per_side as u32;
            let down_right = down + 1;
            indices.extend_from_slice(&[i, down, right, right, down, down_right]);
            tri_indices.push([i, down, right]);
            tri_indices.push([right, down, down_right]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));

    (mesh, col_points, tri_indices)
}

/// A dirt-road ribbon that follows the cart track east-west across the map.
fn build_road() -> Mesh {
    let half_width = 3.0;
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut uvs: Vec<[f32; 2]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();

    let mut prev: Option<(u32, u32)> = None;
    let samples = 160;
    for s in 0..=samples {
        let x = -HALF + 12.0 + (WORLD_SIZE - 24.0) * s as f32 / samples as f32;
        let z = road_center_z(x);
        // Skip the span over the river — the bridge covers it.
        let over_river = (x - river_center_x(z)).abs() < 14.0;
        let tangent = Vec2::new(1.0, 10.0 * 0.02 * (x * 0.02).cos()).normalize();
        let side = Vec2::new(-tangent.y, tangent.x) * half_width;

        let yl = terrain_height(x + side.x, z + side.y) + 0.08;
        let yr = terrain_height(x - side.x, z - side.y) + 0.08;
        let l = positions.len() as u32;
        positions.push([x + side.x, yl, z + side.y]);
        positions.push([x - side.x, yr, z - side.y]);
        normals.push([0.0, 1.0, 0.0]);
        normals.push([0.0, 1.0, 0.0]);
        uvs.push([0.0, s as f32]);
        uvs.push([1.0, s as f32]);

        if let Some((pl, pr)) = prev {
            if !over_river {
                indices.extend_from_slice(&[pl, l, pr, pr, l, l + 1]);
            }
        }
        prev = Some((l, l + 1));
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

// ---------------------------------------------------------------------------
// Shared materials
// ---------------------------------------------------------------------------

struct Palette {
    trunk: Handle<StandardMaterial>,
    pine: Handle<StandardMaterial>,
    pine_dark: Handle<StandardMaterial>,
    oak: Handle<StandardMaterial>,
    rock: Handle<StandardMaterial>,
    stone: Handle<StandardMaterial>,
    timber: Handle<StandardMaterial>,
    plaster: Handle<StandardMaterial>,
    roof: Handle<StandardMaterial>,
    roof_abbey: Handle<StandardMaterial>,
    wood: Handle<StandardMaterial>,
    door: Handle<StandardMaterial>,
}

fn matte(color: Color, rough: f32) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        perceptual_roughness: rough,
        metallic: 0.0,
        reflectance: 0.15,
        ..default()
    }
}

impl Palette {
    fn new(materials: &mut Assets<StandardMaterial>) -> Self {
        Self {
            trunk: materials.add(matte(Color::srgb(0.32, 0.22, 0.13), 0.95)),
            pine: materials.add(matte(Color::srgb(0.16, 0.35, 0.16), 0.9)),
            pine_dark: materials.add(matte(Color::srgb(0.11, 0.27, 0.13), 0.9)),
            oak: materials.add(matte(Color::srgb(0.24, 0.44, 0.17), 0.9)),
            rock: materials.add(matte(Color::srgb(0.42, 0.42, 0.40), 0.95)),
            stone: materials.add(matte(Color::srgb(0.58, 0.57, 0.53), 0.9)),
            timber: materials.add(matte(Color::srgb(0.34, 0.24, 0.15), 0.9)),
            plaster: materials.add(matte(Color::srgb(0.80, 0.74, 0.60), 0.9)),
            roof: materials.add(matte(Color::srgb(0.45, 0.16, 0.12), 0.85)),
            roof_abbey: materials.add(matte(Color::srgb(0.30, 0.34, 0.42), 0.8)),
            wood: materials.add(matte(Color::srgb(0.40, 0.28, 0.16), 0.9)),
            door: materials.add(matte(Color::srgb(0.20, 0.13, 0.08), 0.9)),
        }
    }
}

// ---------------------------------------------------------------------------
// Prop spawning helpers
// ---------------------------------------------------------------------------

/// A tall stylised pine: a trunk with three stacked foliage cones.
/// Distance-based culling for scattered props: fully visible up close, crossfading
/// out between 280–330 m — just inside the fog wall (fog ends at 340 m) so the pop
/// is hidden. This stops distant trees/rocks from being submitted to the GPU at
/// all, which matters most for the mobile build.
fn prop_lod() -> VisibilityRange {
    VisibilityRange {
        start_margin: 0.0..0.0,
        end_margin: 280.0..330.0,
        use_aabb: false,
    }
}

fn spawn_pine(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    pal: &Palette,
    base: Vec3,
    scale: f32,
    dark: bool,
) {
    let trunk_h = 2.4 * scale;
    let foliage = if dark { pal.pine_dark.clone() } else { pal.pine.clone() };

    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(0.22 * scale, trunk_h))),
        MeshMaterial3d(pal.trunk.clone()),
        Transform::from_translation(base + Vec3::Y * (trunk_h * 0.5)),
        Collider::cylinder(trunk_h * 0.5, 0.35 * scale),
        RigidBody::Fixed,
        prop_lod(),
    ));

    let layers = [
        (trunk_h * 0.75, 2.1 * scale, 2.6 * scale),
        (trunk_h * 1.55, 1.6 * scale, 2.3 * scale),
        (trunk_h * 2.25, 1.0 * scale, 1.8 * scale),
    ];
    for (y, r, h) in layers {
        commands.spawn((
            Mesh3d(meshes.add(Cone { radius: r, height: h })),
            MeshMaterial3d(foliage.clone()),
            Transform::from_translation(base + Vec3::Y * y),
            prop_lod(),
        ));
    }
}

/// A rounded broad-leaf (oak) tree: trunk plus a couple of overlapping spheres.
fn spawn_oak(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    pal: &Palette,
    base: Vec3,
    scale: f32,
) {
    let trunk_h = 2.0 * scale;
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(0.28 * scale, trunk_h))),
        MeshMaterial3d(pal.trunk.clone()),
        Transform::from_translation(base + Vec3::Y * (trunk_h * 0.5)),
        Collider::cylinder(trunk_h * 0.5, 0.4 * scale),
        RigidBody::Fixed,
        prop_lod(),
    ));

    let crown = base + Vec3::Y * (trunk_h + 1.1 * scale);
    let blobs = [
        (Vec3::ZERO, 1.8 * scale),
        (Vec3::new(1.1 * scale, 0.3 * scale, 0.2 * scale), 1.3 * scale),
        (Vec3::new(-0.9 * scale, 0.2 * scale, -0.6 * scale), 1.35 * scale),
        (Vec3::new(0.1 * scale, 1.0 * scale, 0.4 * scale), 1.2 * scale),
    ];
    for (off, r) in blobs {
        commands.spawn((
            Mesh3d(meshes.add(Sphere::new(r))),
            MeshMaterial3d(pal.oak.clone()),
            Transform::from_translation(crown + off).with_scale(Vec3::new(1.0, 0.85, 1.0)),
            prop_lod(),
        ));
    }
}

/// A lumpy grey boulder half-sunk into the ground.
fn spawn_rock(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    pal: &Palette,
    base: Vec3,
    r: f32,
) {
    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(r))),
        MeshMaterial3d(pal.rock.clone()),
        Transform::from_translation(base + Vec3::Y * (r * 0.35))
            .with_scale(Vec3::new(1.0, 0.7, 0.9)),
        Collider::ball(r * 0.7),
        RigidBody::Fixed,
        prop_lod(),
    ));
}

/// A simple timber-and-plaster cottage with a pitched red roof, chimney and door.
fn spawn_house(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    pal: &Palette,
    center: Vec2,
    yaw: f32,
    size: Vec3, // (width, height, depth)
) {
    let ground = terrain_height(center.x, center.y);
    let base = Vec3::new(center.x, ground, center.y);
    let rot = Quat::from_rotation_y(yaw);

    // Walls (plaster) with a solid collider so the player can't walk through.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(size.x, size.y, size.z))),
        MeshMaterial3d(pal.plaster.clone()),
        Transform {
            translation: base + Vec3::Y * (size.y * 0.5),
            rotation: rot,
            ..default()
        },
        Collider::cuboid(size.x * 0.5, size.y * 0.5, size.z * 0.5),
        RigidBody::Fixed,
    ));

    // Corner timber posts for that half-timbered look.
    for sx in [-1.0f32, 1.0] {
        for sz in [-1.0f32, 1.0] {
            let local = Vec3::new(sx * size.x * 0.5, size.y * 0.5, sz * size.z * 0.5);
            commands.spawn((
                Mesh3d(meshes.add(Cuboid::new(0.22, size.y, 0.22))),
                MeshMaterial3d(pal.timber.clone()),
                Transform {
                    translation: base + Vec3::Y * (size.y * 0.5) + rot * (local - Vec3::Y * size.y * 0.5),
                    rotation: rot,
                    ..default()
                },
            ));
        }
    }

    // Pitched roof from two slanted slabs.
    let roof_len = size.z * 0.72;
    let roof_y = size.y;
    for side in [-1.0f32, 1.0] {
        let tilt = Quat::from_rotation_x(side * 0.72);
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(size.x + 0.6, 0.18, roof_len))),
            MeshMaterial3d(pal.roof.clone()),
            Transform {
                translation: base
                    + Vec3::Y * (roof_y + size.y * 0.28)
                    + rot * (tilt * Vec3::new(0.0, 0.0, side * roof_len * 0.32)),
                rotation: rot * tilt,
                ..default()
            },
        ));
    }

    // Door on the +z face.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(0.9, 1.7, 0.12))),
        MeshMaterial3d(pal.door.clone()),
        Transform {
            translation: base + Vec3::Y * 0.85 + rot * Vec3::new(0.0, 0.0, size.z * 0.5 + 0.02),
            rotation: rot,
            ..default()
        },
    ));

    // Chimney.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(0.5, 1.6, 0.5))),
        MeshMaterial3d(pal.stone.clone()),
        Transform {
            translation: base
                + Vec3::Y * (size.y + 0.9)
                + rot * Vec3::new(size.x * 0.3, 0.0, -size.z * 0.2),
            rotation: rot,
            ..default()
        },
    ));
}

/// Northshire-Abbey-style stone hall: a long nave, a taller bell tower and a
/// slate roof.
fn spawn_abbey(commands: &mut Commands, meshes: &mut Assets<Mesh>, pal: &Palette, center: Vec2) {
    let ground = terrain_height(center.x, center.y);
    let base = Vec3::new(center.x, ground, center.y);
    let (w, h, d) = (14.0, 7.0, 9.0);

    // Main hall.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(w, h, d))),
        MeshMaterial3d(pal.stone.clone()),
        Transform::from_translation(base + Vec3::Y * (h * 0.5)),
        Collider::cuboid(w * 0.5, h * 0.5, d * 0.5),
        RigidBody::Fixed,
    ));

    // Roof.
    for side in [-1.0f32, 1.0] {
        let tilt = Quat::from_rotation_x(side * 0.7);
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(w + 0.8, 0.3, d * 0.72))),
            MeshMaterial3d(pal.roof_abbey.clone()),
            Transform {
                translation: base + Vec3::Y * (h + 1.1)
                    + tilt * Vec3::new(0.0, 0.0, side * d * 0.32),
                rotation: tilt,
                ..default()
            },
        ));
    }

    // Bell tower.
    let (tw, th) = (4.0, 12.0);
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(tw, th, tw))),
        MeshMaterial3d(pal.stone.clone()),
        Transform::from_translation(base + Vec3::new(-w * 0.5 - 1.0, th * 0.5, d * 0.25)),
        Collider::cuboid(tw * 0.5, th * 0.5, tw * 0.5),
        RigidBody::Fixed,
    ));
    // Tower spire.
    commands.spawn((
        Mesh3d(meshes.add(Cone { radius: tw * 0.8, height: 3.5 })),
        MeshMaterial3d(pal.roof_abbey.clone()),
        Transform::from_translation(base + Vec3::new(-w * 0.5 - 1.0, th + 1.7, d * 0.25)),
    ));

    // A big arched door.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(2.2, 3.4, 0.3))),
        MeshMaterial3d(pal.door.clone()),
        Transform::from_translation(base + Vec3::new(0.0, 1.7, d * 0.5 + 0.05)),
    ));
}

/// A wooden plank bridge spanning the river along the road.
fn spawn_bridge(commands: &mut Commands, meshes: &mut Assets<Mesh>, pal: &Palette) {
    let z = road_center_z(river_center_x(0.0));
    let cx = river_center_x(z);
    let deck_y = WATER_LEVEL + 2.6;
    let span = 30.0;
    let width = 7.0;
    let center = Vec3::new(cx, deck_y, z);

    // Deck.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(span, 0.4, width))),
        MeshMaterial3d(pal.wood.clone()),
        Transform::from_translation(center),
        Collider::cuboid(span * 0.5, 0.2, width * 0.5),
        RigidBody::Fixed,
        Floor {},
    ));

    // Railings + support posts.
    for side in [-1.0f32, 1.0] {
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(span, 0.9, 0.25))),
            MeshMaterial3d(pal.wood.clone()),
            Transform::from_translation(center + Vec3::new(0.0, 0.7, side * width * 0.5)),
        ));
        for i in 0..7 {
            let x = -span * 0.5 + span * i as f32 / 6.0;
            commands.spawn((
                Mesh3d(meshes.add(Cylinder::new(0.18, 4.0))),
                MeshMaterial3d(pal.wood.clone()),
                Transform::from_translation(
                    center + Vec3::new(x, -1.4, side * width * 0.5),
                ),
            ));
        }
    }
}

/// A small covered village well.
fn spawn_well(commands: &mut Commands, meshes: &mut Assets<Mesh>, pal: &Palette, center: Vec2) {
    let ground = terrain_height(center.x, center.y);
    let base = Vec3::new(center.x, ground, center.y);
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(1.1, 1.2))),
        MeshMaterial3d(pal.stone.clone()),
        Transform::from_translation(base + Vec3::Y * 0.6),
        Collider::cylinder(0.6, 1.1),
        RigidBody::Fixed,
    ));
    for side in [-1.0f32, 1.0] {
        commands.spawn((
            Mesh3d(meshes.add(Cylinder::new(0.12, 2.4))),
            MeshMaterial3d(pal.wood.clone()),
            Transform::from_translation(base + Vec3::new(side * 0.9, 1.6, 0.0)),
        ));
    }
    commands.spawn((
        Mesh3d(meshes.add(Cone { radius: 1.6, height: 1.2 })),
        MeshMaterial3d(pal.roof.clone()),
        Transform::from_translation(base + Vec3::Y * 3.4),
    ));
}

/// A run of simple post-and-rail fencing between two points.
fn spawn_fence(commands: &mut Commands, meshes: &mut Assets<Mesh>, pal: &Palette, a: Vec2, b: Vec2) {
    let segments = ((b - a).length() / 2.5).ceil() as usize;
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let p = a + (b - a) * t;
        let y = terrain_height(p.x, p.y);
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(0.16, 1.2, 0.16))),
            MeshMaterial3d(pal.wood.clone()),
            Transform::from_translation(Vec3::new(p.x, y + 0.6, p.y)),
        ));
    }
    // Two horizontal rails.
    let mid = (a + b) * 0.5;
    let y = terrain_height(mid.x, mid.y);
    let len = (b - a).length();
    let yaw = (b.y - a.y).atan2(b.x - a.x);
    for h in [0.4f32, 0.9] {
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(len, 0.12, 0.1))),
            MeshMaterial3d(pal.wood.clone()),
            Transform {
                translation: Vec3::new(mid.x, y + h, mid.y),
                rotation: Quat::from_rotation_y(-yaw),
                ..default()
            },
        ));
    }
}

// ---------------------------------------------------------------------------
// World assembly
// ---------------------------------------------------------------------------

pub fn setup_map(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let pal = Palette::new(&mut materials);

    // --- Terrain --------------------------------------------------------
    // The terrain carries no physics collider: the character controller drives
    // its vertical axis analytically from `terrain_height` (see `controller`),
    // which avoids the capsule launching off steep trimesh faces. The mesh is
    // still fully raycastable for ground-targeted abilities.
    let (terrain_mesh, _col_points, _tri_indices) = build_terrain();
    let terrain_material = materials.add(StandardMaterial {
        base_color: Color::WHITE, // vertex colours drive the look
        perceptual_roughness: 0.95,
        metallic: 0.0,
        reflectance: 0.1,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(terrain_mesh)),
        MeshMaterial3d(terrain_material),
        Transform::IDENTITY,
        Floor {},
    ));

    // --- Water ----------------------------------------------------------
    let water_material = materials.add(StandardMaterial {
        base_color: Color::srgba(0.13, 0.34, 0.52, 0.75),
        perceptual_roughness: 0.08,
        metallic: 0.0,
        reflectance: 0.5,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(WORLD_SIZE, 0.2, WORLD_SIZE))),
        MeshMaterial3d(water_material),
        Transform::from_xyz(0.0, WATER_LEVEL, 0.0),
    ));

    // --- Road -----------------------------------------------------------
    let road_material = materials.add(matte(Color::srgb(0.40, 0.30, 0.19), 0.98));
    commands.spawn((
        Mesh3d(meshes.add(build_road())),
        MeshMaterial3d(road_material),
        Transform::IDENTITY,
    ));

    // --- Bridge ---------------------------------------------------------
    spawn_bridge(&mut commands, &mut meshes, &pal);

    // --- Village (Goldshire) -------------------------------------------
    spawn_abbey(&mut commands, &mut meshes, &pal, TOWN_CENTER + Vec2::new(0.0, -16.0));
    let houses = [
        (Vec2::new(-14.0, 6.0), 2.4, Vec3::new(7.0, 4.0, 6.0)),
        (Vec2::new(-44.0, 8.0), -1.9, Vec3::new(6.0, 3.6, 5.5)),
        (Vec2::new(-40.0, -6.0), 0.6, Vec3::new(8.0, 4.2, 6.5)),
        (Vec2::new(-20.0, -8.0), 3.5, Vec3::new(6.5, 3.8, 5.5)),
    ];
    for (c, yaw, size) in houses {
        spawn_house(&mut commands, &mut meshes, &pal, c, yaw, size);
    }
    spawn_well(&mut commands, &mut meshes, &pal, TOWN_CENTER + Vec2::new(-8.0, 0.0));

    // A fenced paddock at the edge of town.
    spawn_fence(&mut commands, &mut meshes, &pal, Vec2::new(-52.0, -2.0), Vec2::new(-52.0, 12.0));
    spawn_fence(&mut commands, &mut meshes, &pal, Vec2::new(-52.0, 12.0), Vec2::new(-40.0, 12.0));

    // --- Forest ---------------------------------------------------------
    // Jittered grid scatter; skip water, road, town and steep ground.
    let cell = 11.0;
    let n = (WORLD_SIZE / cell) as i32;
    for iz in -n / 2..n / 2 {
        for ix in -n / 2..n / 2 {
            let jx = (hash2(ix, iz) - 0.5) * cell * 0.9;
            let jz = (hash2(ix + 999, iz - 999) - 0.5) * cell * 0.9;
            let x = ix as f32 * cell + jx;
            let z = iz as f32 * cell + jz;
            if x.abs() > HALF - 6.0 || z.abs() > HALF - 6.0 {
                continue;
            }

            let h = terrain_height(x, z);
            if h < WATER_LEVEL + 0.6 {
                continue; // in the river
            }
            if (Vec2::new(x, z) - TOWN_CENTER).length() < 42.0 {
                continue; // clearing for the village
            }
            if (z - road_center_z(x)).abs() < 6.0 {
                continue; // keep the road clear
            }
            let slope = 1.0 - terrain_normal(x, z).y;
            if slope > 0.4 {
                continue; // too steep — leave bare rock
            }

            let r = hash2(ix * 7 + 3, iz * 13 + 5);
            let density = hash2(ix - 31, iz + 17);
            if density < 0.35 {
                continue; // natural gaps / meadows
            }

            let base = Vec3::new(x, h, z);
            let scale = 0.8 + hash2(ix + 5, iz + 5) * 0.7;
            if r < 0.6 {
                spawn_pine(&mut commands, &mut meshes, &pal, base, scale, r < 0.3);
            } else {
                spawn_oak(&mut commands, &mut meshes, &pal, base, scale);
            }
        }
    }

    // --- Rocks ----------------------------------------------------------
    for i in 0..70i32 {
        let x = (hash2(i * 3 + 1, i - 4) - 0.5) * (WORLD_SIZE - 20.0);
        let z = (hash2(i - 7, i * 5 + 2) - 0.5) * (WORLD_SIZE - 20.0);
        let h = terrain_height(x, z);
        if h < WATER_LEVEL + 0.4 {
            continue;
        }
        let r = 0.7 + hash2(i * 11, i * 2) * 1.8;
        spawn_rock(&mut commands, &mut meshes, &pal, Vec3::new(x, h, z), r);
    }
}

// ---------------------------------------------------------------------------
// Atmosphere: warm sun, sky colour and distance fog
// ---------------------------------------------------------------------------

fn setup_atmosphere(mut commands: Commands) {
    // A warm, low-ish afternoon sun casting long shadows.
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(1.0, 0.95, 0.82),
            illuminance: 11_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(60.0, 90.0, 40.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Attach Elwynn's hazy blue distance fog to the player camera once it exists.
fn attach_fog(
    mut commands: Commands,
    cameras: Query<Entity, (With<PrimaryCamera>, Without<DistanceFog>)>,
) {
    for camera in &cameras {
        commands.entity(camera).insert(DistanceFog {
            color: Color::srgb(0.62, 0.74, 0.86),
            directional_light_color: Color::srgb(1.0, 0.95, 0.8),
            directional_light_exponent: 30.0,
            falloff: FogFalloff::Linear {
                start: 90.0,
                end: 340.0,
            },
        });
    }
}

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ClearColor(Color::srgb(0.55, 0.72, 0.88)))
            .add_systems(Startup, (setup_map, setup_atmosphere))
            .add_systems(Update, attach_fog);
    }
}
