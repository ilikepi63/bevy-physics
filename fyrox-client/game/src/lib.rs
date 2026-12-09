//! Fyrox migration spike (Phase 0).
//!
//! Proves Fyrox 1.0 can render our *actual* assets against the *shared* world
//! data: it builds the terrain mesh from `bevy_physics_common::terrain` (the
//! same height field the Bevy client and the server use), drops the character
//! `.glb` on it, and lets you drive it around with WASD (a follow camera stays
//! behind it, and it stays glued to the shared height field). Everything is
//! built programmatically so the spike is self-contained.

use fyrox::{
    asset::untyped::ResourceKind,
    core::{
        algebra::{Matrix4, UnitQuaternion, Vector2, Vector3},
        pool::Handle,
        Uuid,
    },
    gui::UiNode,
    material::{Material, MaterialResource, MaterialResourceBinding, MaterialTextureBinding},
    resource::texture::{Texture, TextureKind, TexturePixelKind, TextureResource, TextureWrapMode},
    scene::{
        base::BaseBuilder,
        mesh::{
            surface::{SurfaceBuilder, SurfaceData, SurfaceResource},
            vertex::StaticVertex,
            MeshBuilder,
        },
        node::Node,
        transform::TransformBuilder,
        Scene,
    },
    utils::raw_mesh::RawMeshBuilder,
};

use bevy_physics_common::obstacles::{self, Prop};
use bevy_physics_common::terrain;

mod actors;
mod driver;
mod game;
mod net;
mod spellcraft_ui;
mod status_bar;
mod touch;

pub use fyrox;
pub use game::Game;

#[derive(Default, Debug)]
struct Input {
    fwd: bool,
    back: bool,
    left: bool,
    right: bool,
}

/// A short-lived floating combat number that rises and fades in screen space.
#[derive(Debug)]
struct FloatText {
    handle: Handle<UiNode>,
    x: f32,
    y0: f32,
    age: f32,
}

/// Spawn a box mesh (unit cube scaled to `size`) at `pos`, rotated `yaw` about Y.
fn spawn_box(scene: &mut Scene, pos: Vector3<f32>, size: Vector3<f32>, yaw: f32) -> Handle<Node> {
    let surface = SurfaceBuilder::new(SurfaceResource::new_embedded(SurfaceData::make_cube(
        Matrix4::identity(),
    )))
    .build();
    MeshBuilder::new(
        BaseBuilder::new().with_local_transform(
            TransformBuilder::new()
                .with_local_position(pos)
                .with_local_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw))
                .with_local_scale(size)
                .build(),
        ),
    )
    .with_surfaces(vec![surface])
    .build(&mut scene.graph)
    .transmute()
}

/// A flat solid-colour material (a 1×1 diffuse texture) — reuses the same
/// texture-binding path as the ground, so no new material API surface.
fn solid_color_material(r: u8, g: u8, b: u8) -> MaterialResource {
    let tex = Texture::from_bytes(
        TextureKind::Rectangle {
            width: 1,
            height: 1,
        },
        TexturePixelKind::RGBA8,
        vec![r, g, b, 255],
    )
    .expect("valid 1x1 texture");
    let mut mat = Material::standard();
    mat.bind(
        "diffuseTexture",
        MaterialResourceBinding::Texture(MaterialTextureBinding {
            value: Some(TextureResource::new_ok(
                Uuid::new_v4(),
                ResourceKind::Embedded,
                tex,
            )),
        }),
    );
    MaterialResource::new_ok(Uuid::new_v4(), ResourceKind::Embedded, mat)
}

/// A standard material whose diffuse channel is an existing texture resource.
/// Used to bind the map's Meshy albedo onto its imported surfaces — Fyrox's
/// glTF loader doesn't wire glTF `baseColorTexture` into the standard shader's
/// `diffuseTexture` slot, so the map imports untextured (flat grey) otherwise.
pub fn textured_material(tex: TextureResource) -> MaterialResource {
    let mut mat = Material::standard();
    mat.bind(
        "diffuseTexture",
        MaterialResourceBinding::Texture(MaterialTextureBinding { value: Some(tex) }),
    );
    MaterialResource::new_ok(Uuid::new_v4(), ResourceKind::Embedded, mat)
}

/// Like `spawn_box`, but tinted a solid colour (for enemies / loot).
fn spawn_colored_box(
    scene: &mut Scene,
    pos: Vector3<f32>,
    size: Vector3<f32>,
    yaw: f32,
    color: (u8, u8, u8),
) -> Handle<Node> {
    let surface = SurfaceBuilder::new(SurfaceResource::new_embedded(SurfaceData::make_cube(
        Matrix4::identity(),
    )))
    .with_material(solid_color_material(color.0, color.1, color.2))
    .build();
    MeshBuilder::new(
        BaseBuilder::new().with_local_transform(
            TransformBuilder::new()
                .with_local_position(pos)
                .with_local_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw))
                .with_local_scale(size)
                .build(),
        ),
    )
    .with_surfaces(vec![surface])
    .build(&mut scene.graph)
    .transmute()
}

/// A flat wedge on the ground showing an ability's hit area: `range` metres out
/// and `half_angle` radians either side of `yaw` (π = full circle). Built in
/// local space with +Z forward, wound both ways so it's visible from any side.
fn spawn_reach_wedge(
    scene: &mut Scene,
    pos: Vector3<f32>,
    yaw: f32,
    range: f32,
    half_angle: f32,
) -> Handle<Node> {
    const SEGMENTS: usize = 24;
    let up = Vector3::new(0.0, 1.0, 0.0);
    let v = |x: f32, z: f32| StaticVertex::from_pos_uv_normal(Vector3::new(x, 0.0, z), Vector2::new(0.0, 0.0), up);
    let mut b = RawMeshBuilder::<StaticVertex>::new(SEGMENTS * 2 + 2, SEGMENTS * 6);
    for i in 0..SEGMENTS {
        let a0 = -half_angle + 2.0 * half_angle * i as f32 / SEGMENTS as f32;
        let a1 = -half_angle + 2.0 * half_angle * (i + 1) as f32 / SEGMENTS as f32;
        let (p0, p1) = ((a0.sin() * range, a0.cos() * range), (a1.sin() * range, a1.cos() * range));
        for tri in [[(0.0, 0.0), p0, p1], [(0.0, 0.0), p1, p0]] {
            for (x, z) in tri {
                b.insert(v(x, z));
            }
        }
    }
    let surface = SurfaceBuilder::new(SurfaceResource::new_embedded(SurfaceData::from_raw_mesh(b.build())))
        .with_material(solid_color_material(255, 90, 60))
        .build();
    MeshBuilder::new(
        BaseBuilder::new().with_local_transform(
            TransformBuilder::new()
                .with_local_position(pos)
                .with_local_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw))
                .build(),
        ),
    )
    .with_surfaces(vec![surface])
    .build(&mut scene.graph)
    .transmute()
}

/// Spawn placeholder box visuals for every shared prop, so the collision from
/// `common::obstacles` is visible. Sizes are approximate — the point is that the
/// character can't walk through them, driven by the SAME footprints the server
/// uses.
#[allow(dead_code)] // disabled on the real map (props float at old-terrain height)
fn spawn_props(scene: &mut Scene) {
    for prop in obstacles::props() {
        let _ = match prop {
            Prop::House { x, z, yaw, w, h, d } => spawn_box(
                scene,
                Vector3::new(x, terrain::height(x, z) + h * 0.5, z),
                Vector3::new(w, h, d),
                yaw,
            ),
            Prop::Tree { x, z, scale, .. } => {
                let h = 4.0 * scale;
                spawn_box(
                    scene,
                    Vector3::new(x, terrain::height(x, z) + h * 0.5, z),
                    Vector3::new(0.7 * scale, h, 0.7 * scale),
                    0.0,
                )
            }
            Prop::Rock { x, z, r } => spawn_box(
                scene,
                Vector3::new(x, terrain::height(x, z) + r * 0.35, z),
                Vector3::new(r, r * 0.7, r),
                0.0,
            ),
        };
    }
    let (ax, az) = obstacles::ABBEY_CENTER;
    spawn_box(
        scene,
        Vector3::new(ax, terrain::height(ax, az) + 3.5, az),
        Vector3::new(14.0, 7.0, 9.0),
        0.0,
    );
    spawn_box(
        scene,
        Vector3::new(
            ax - 8.0,
            terrain::height(ax - 8.0, az + 2.25) + 6.0,
            az + 2.25,
        ),
        Vector3::new(4.0, 12.0, 4.0),
        0.0,
    );
    let (wx, wz) = obstacles::WELL_CENTER;
    spawn_box(
        scene,
        Vector3::new(wx, terrain::height(wx, wz) + 0.6, wz),
        Vector3::new(2.2, 1.2, 2.2),
        0.0,
    );
}

/// Build the overworld terrain mesh from the shared height field.
/// A procedural grass diffuse texture (green with dirt speckle), tiled over the
/// terrain — so the ground reads as textured instead of flat white.
fn ground_material() -> MaterialResource {
    let (w, h) = (64usize, 64usize);
    let mut bytes = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let n = terrain::hash2(x as i32 * 7 + 1, y as i32 * 13 + 3);
            let dirt = terrain::hash2(x as i32 + 137, y as i32 + 251) < 0.10;
            let (r, g, b) = if dirt {
                (105.0 + n * 45.0, 78.0 + n * 30.0, 48.0 + n * 22.0)
            } else {
                (52.0 + n * 40.0, 92.0 + n * 60.0, 44.0 + n * 30.0)
            };
            bytes.extend_from_slice(&[r as u8, g as u8, b as u8, 255]);
        }
    }
    let mut tex = Texture::from_bytes(
        TextureKind::Rectangle {
            width: w as u32,
            height: h as u32,
        },
        TexturePixelKind::RGBA8,
        bytes,
    )
    .expect("valid ground texture");
    tex.set_s_wrap_mode(TextureWrapMode::Repeat);
    tex.set_t_wrap_mode(TextureWrapMode::Repeat);

    let mut mat = Material::standard();
    mat.bind(
        "diffuseTexture",
        MaterialResourceBinding::Texture(MaterialTextureBinding {
            value: Some(TextureResource::new_ok(
                Uuid::new_v4(),
                ResourceKind::Embedded,
                tex,
            )),
        }),
    );
    MaterialResource::new_ok(Uuid::new_v4(), ResourceKind::Embedded, mat)
}

/// Build the overworld terrain mesh from the shared height field.
///
/// Steps:
/// 1. Define a 100×100 grid of quads covering the full `WORLD_SIZE` area,
///    centered at the origin.
/// 2. For each grid cell, compute the four corner positions by sampling
///    `terrain::height()` at the world-space (x, z) coordinates.
/// 3. Compute a per-vertex normal using a finite-difference gradient
///    (sample height at ±1 unit in x and z).
/// 4. Assign UV coordinates that tile the procedural grass/dirt texture
///    60 times across the entire terrain surface.
/// 5. Build the mesh triangles (two per quad, wound counter-clockwise so
///    the faces point upward).
/// 6. Calculate tangent vectors for normal mapping support.
/// 7. Create a Fyrox surface with the procedural ground material and add
///    it as a single mesh node to the scene graph.
fn build_terrain(scene: &mut Scene) {
    // Step 1: Grid and world-space constants.
    let grid = 100usize;               // number of quads per axis (100×100 = 10k quads)
    let size = terrain::WORLD_SIZE;    // total world extent in metres
    let half = size * 0.5;             // half-extent (terrain centred at origin)
    let step = size / grid as f32;     // world-space distance between grid vertices
    let tiles = 60.0;                  // how many times the 64×64 texture repeats across the terrain

    // Step 3: Closure to compute a per-vertex normal via central differences.
    // Samples height at ±1 metre in x and z to approximate the surface gradient.
    let normal = |x: f32, z: f32| {
        let e = 1.0;
        Vector3::new(
            terrain::height(x - e, z) - terrain::height(x + e, z),
            2.0 * e,
            terrain::height(x, z - e) - terrain::height(x, z + e),
        )
        .normalize()
    };

    // Step 2 & 4: Closure to build a single vertex at (x, z).
    // Samples the height, computes the normal, and maps UVs so the texture tiles.
    let vert = |x: f32, z: f32| {
        StaticVertex::from_pos_uv_normal(
            Vector3::new(x, terrain::height(x, z), z),
            Vector2::new((x / size + 0.5) * tiles, (z / size + 0.5) * tiles),
            normal(x, z),
        )
    };

    // Step 5: Build the raw mesh data.
    // Pre-allocate space for all vertices and indices (6 indices per quad).
    let mut builder = RawMeshBuilder::<StaticVertex>::new(grid * grid, grid * grid * 6);
    for iz in 0..grid {
        for ix in 0..grid {
            // Compute the four corners of the current quad.
            let x0 = -half + ix as f32 * step;
            let z0 = -half + iz as f32 * step;
            let (x1, z1) = (x0 + step, z0 + step);

            // Two triangles forming the quad, wound counter-clockwise
            // so the normal points upward (avoids back-face culling showing sky).
            // Triangle 1: (x0,z0) → (x0,z1) → (x1,z0)
            builder.insert(vert(x0, z0));
            builder.insert(vert(x0, z1));
            builder.insert(vert(x1, z0));
            // Triangle 2: (x1,z0) → (x0,z1) → (x1,z1)
            builder.insert(vert(x1, z0));
            builder.insert(vert(x0, z1));
            builder.insert(vert(x1, z1));
        }
    }

    // Step 6: Convert the raw mesh to a surface data object and calculate tangents.
    let mut data = SurfaceData::from_raw_mesh(builder.build());
    let _ = data.calculate_tangents();

    // Step 7: Create a Fyrox surface with the procedural ground material
    // and add it as a mesh node to the scene graph.
    let surface = SurfaceBuilder::new(SurfaceResource::new_embedded(data))
        .with_material(ground_material())
        .build();
    MeshBuilder::new(BaseBuilder::new())
        .with_surfaces(vec![surface])
        .build(&mut scene.graph);
}
