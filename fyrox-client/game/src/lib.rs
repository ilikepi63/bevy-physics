//! Fyrox migration spike (Phase 0).
//!
//! Proves Fyrox 1.0 can render our *actual* assets against the *shared* world
//! data: it builds the terrain mesh from `bevy_physics_common::terrain` (the
//! same height field the Bevy client and the server use), drops the character
//! `.glb` on it, and lets you drive it around with WASD (a follow camera stays
//! behind it, and it stays glued to the shared height field). Everything is
//! built programmatically so the spike is self-contained.

use fyrox::graph::SceneGraph;
use fyrox::{
    asset::untyped::ResourceKind,
    core::{
        algebra::{Matrix4, UnitQuaternion, Vector2, Vector3},
        color::Color,
        futures::executor::block_on,
        pool::Handle,
        reflect::prelude::*,
        visitor::prelude::*,
        Uuid,
    },
    engine::GraphicsContext,
    material::{Material, MaterialResource, MaterialResourceBinding, MaterialTextureBinding},
    event::{DeviceEvent, ElementState, Event, MouseButton, WindowEvent},
    gui::{
        brush::Brush,
        message::UiMessage,
        text::{TextBuilder, TextMessage},
        widget::{WidgetBuilder, WidgetMessage},
        UiNode, UserInterface,
    },
    keyboard::{KeyCode, PhysicalKey},
    plugin::{error::GameResult, Plugin, PluginContext, PluginRegistrationContext},
    resource::model::{Model, ModelResourceExtension},
    resource::texture::{Texture, TextureKind, TexturePixelKind, TextureResource, TextureWrapMode},
    scene::{
        animation::AnimationPlayer,
        base::BaseBuilder,
        camera::{Camera, CameraBuilder},
        light::{directional::DirectionalLightBuilder, BaseLightBuilder},
        mesh::{
            surface::{SurfaceBuilder, SurfaceData, SurfaceResource},
            vertex::StaticVertex,
            MeshBuilder,
        },
        node::Node,
        transform::TransformBuilder,
        EnvironmentLightingSource, Scene,
    },
    utils::raw_mesh::RawMeshBuilder,
};

use std::collections::HashMap;

use bevy_physics_common as proto;
use bevy_physics_common::obstacles::{self, Prop};
use bevy_physics_common::terrain;
use bevy_physics_common::Vec3 as CVec3;

mod net;

pub use fyrox;

/// Walk speed (m/s), matching the Bevy client's `MovementResource`.
const MOVE_SPEED: f32 = 7.0;
/// Jump take-off speed (m/s) and gravity, matching the Bevy controller feel.
const JUMP_IMPULSE: f32 = 7.0;
const GRAVITY: f32 = -19.62;
/// Camera offset behind + above the character (initial, before mouse-look).
const CAM_OFFSET: Vector3<f32> = Vector3::new(0.0, 3.0, 6.0);
/// Orbit camera distance from the character and the height it looks at.
const CAM_DISTANCE: f32 = 7.0;
const CAM_HEIGHT: f32 = 2.0;
/// Mouse-look sensitivity (radians per pixel).
const LOOK_SENS: f32 = 0.005;
/// One-shot attack clip hold (Sword_Parry is ~1.9s).
const ATTACK_LEN: f32 = 1.8;
/// How long the spell-release animation holds after a cast fires.
const CAST_RELEASE_LEN: f32 = 1.0;
// Enemy behaviour, health, and all combat now live on the server
// (`server/src/world`); the client only renders what the snapshots report.

/// Cast time (seconds) per ability slot — mirrors the server/keybindings
/// (slot 0 = Fireball, 2s channel; others instant). 0 = no cast bar.
fn cast_time(slot: u8) -> f32 {
    match slot {
        0 => 2.0,
        _ => 0.0,
    }
}

#[derive(Default, Debug)]
struct Input {
    fwd: bool,
    back: bool,
    left: bool,
    right: bool,
}


#[derive(Default, Visit, Reflect, Debug)]
#[reflect(non_cloneable)]
pub struct Game {
    #[visit(skip)]
    #[reflect(hidden)]
    scene: Handle<Scene>,
    #[visit(skip)]
    #[reflect(hidden)]
    character: Handle<Node>,
    #[visit(skip)]
    #[reflect(hidden)]
    camera: Handle<Node>,
    #[visit(skip)]
    #[reflect(hidden)]
    input: Input,
    #[visit(skip)]
    #[reflect(hidden)]
    char_x: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    char_z: f32,
    /// Vertical position + velocity for jump/gravity (floor = terrain height).
    #[visit(skip)]
    #[reflect(hidden)]
    char_y: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    vy: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    jump_queued: bool,
    /// Orbit camera yaw/pitch (mouse-look while right button held).
    #[visit(skip)]
    #[reflect(hidden)]
    cam_yaw: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    cam_pitch: f32,
    /// Desired cursor-capture state (click to capture, Esc to release).
    #[visit(skip)]
    #[reflect(hidden)]
    cursor_locked: bool,
    #[visit(skip)]
    #[reflect(hidden)]
    lock_applied: bool,
    /// Shared static collision footprints (same data the server uses).
    #[visit(skip)]
    #[reflect(hidden)]
    footprints: Vec<obstacles::Footprint>,
    /// The character glTF's `AnimationPlayer` node (found after instantiation).
    #[visit(skip)]
    #[reflect(hidden)]
    anim_player: Handle<Node>,
    /// Live HUD status line (fyrox-ui text widget).
    #[visit(skip)]
    #[reflect(hidden)]
    status_text: Handle<UiNode>,
    /// Centered TPS crosshair (fyrox-ui text widget).
    #[visit(skip)]
    #[reflect(hidden)]
    crosshair: Handle<UiNode>,
    /// Networking (opt-in via `BEVYMMO_SERVER`): transport + remote-player state.
    #[visit(skip)]
    #[reflect(hidden)]
    net: Option<net::NetLink>,
    #[visit(skip)]
    #[reflect(hidden)]
    local_id: Option<proto::PlayerId>,
    #[visit(skip)]
    #[reflect(hidden)]
    remotes: HashMap<proto::PlayerId, Handle<Node>>,
    #[visit(skip)]
    #[reflect(hidden)]
    input_accum: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    input_seq: u32,
    /// Ability key pressed since the last input send (keys 1-3 → slot 0-2).
    #[visit(skip)]
    #[reflect(hidden)]
    pending_ability: Option<u8>,
    /// Live projectiles replicated from server snapshots, by id.
    #[visit(skip)]
    #[reflect(hidden)]
    projectiles: HashMap<u32, Handle<Node>>,
    /// One-shot attack (weapon swing) countdown, retriggered on R.
    #[visit(skip)]
    #[reflect(hidden)]
    attack_timer: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    attack_rewind: bool,
    /// Spell cast state: which slot is channeling + elapsed/total cast time.
    #[visit(skip)]
    #[reflect(hidden)]
    cast_slot: Option<u8>,
    #[visit(skip)]
    #[reflect(hidden)]
    cast_elapsed: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    cast_total: f32,
    /// Release-animation countdown after a cast completes.
    #[visit(skip)]
    #[reflect(hidden)]
    release_timer: f32,
    /// Cast-bar UI widget.
    #[visit(skip)]
    #[reflect(hidden)]
    cast_bar: Handle<UiNode>,
    /// Server-authoritative enemies, mirrored for rendering (body node, HP bar,
    /// and last-known health), keyed by enemy id — same pattern as remotes.
    #[visit(skip)]
    #[reflect(hidden)]
    server_enemies: HashMap<u32, Handle<Node>>,
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_bars: HashMap<u32, Handle<UiNode>>,
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_health: HashMap<u32, (i32, i32)>,
    /// World-anchored HP bar (fyrox-ui text) per remote player, + their HP.
    #[visit(skip)]
    #[reflect(hidden)]
    health_bars: HashMap<proto::PlayerId, Handle<UiNode>>,
    #[visit(skip)]
    #[reflect(hidden)]
    remote_health: HashMap<proto::PlayerId, (i32, i32)>,
    /// Latest snapshot position per remote, lerped toward for smooth movement.
    #[visit(skip)]
    #[reflect(hidden)]
    remote_targets: HashMap<proto::PlayerId, Vector3<f32>>,
    /// Local player health, mirrored from our own authoritative PlayerSnapshot.
    #[visit(skip)]
    #[reflect(hidden)]
    player_health: i32,
    #[visit(skip)]
    #[reflect(hidden)]
    player_max: i32,
    /// Hit-feedback flash (1 → 0), tints the HP bar + crosshair red.
    #[visit(skip)]
    #[reflect(hidden)]
    damage_flash: f32,
    /// Death state, from our snapshot; drives the death message + input freeze.
    #[visit(skip)]
    #[reflect(hidden)]
    dead: bool,
    /// Latest authoritative position of our own avatar (for respawn snapping).
    #[visit(skip)]
    #[reflect(hidden)]
    local_snap_pos: Option<Vector3<f32>>,
    /// Player HP bar (text) + centered death message.
    #[visit(skip)]
    #[reflect(hidden)]
    player_hp_bar: Handle<UiNode>,
    #[visit(skip)]
    #[reflect(hidden)]
    center_msg: Handle<UiNode>,
}

/// Spawn a box mesh (unit cube scaled to `size`) at `pos`, rotated `yaw` about Y.
fn spawn_box(scene: &mut Scene, pos: Vector3<f32>, size: Vector3<f32>, yaw: f32) -> Handle<Node> {
    let surface = SurfaceBuilder::new(SurfaceResource::new_embedded(SurfaceData::make_cube(
        Matrix4::identity(),
    )))
    .build();
    MeshBuilder::new(BaseBuilder::new().with_local_transform(
        TransformBuilder::new()
            .with_local_position(pos)
            .with_local_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw))
            .with_local_scale(size)
            .build(),
    ))
    .with_surfaces(vec![surface])
    .build(&mut scene.graph)
    .transmute()
}

/// Spawn placeholder box visuals for every shared prop, so the collision from
/// `common::obstacles` is visible. Sizes are approximate — the point is that the
/// character can't walk through them, driven by the SAME footprints the server
/// uses.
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
    spawn_box(scene, Vector3::new(ax, terrain::height(ax, az) + 3.5, az), Vector3::new(14.0, 7.0, 9.0), 0.0);
    spawn_box(scene, Vector3::new(ax - 8.0, terrain::height(ax - 8.0, az + 2.25) + 6.0, az + 2.25), Vector3::new(4.0, 12.0, 4.0), 0.0);
    let (wx, wz) = obstacles::WELL_CENTER;
    spawn_box(scene, Vector3::new(wx, terrain::height(wx, wz) + 0.6, wz), Vector3::new(2.2, 1.2, 2.2), 0.0);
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
        TextureKind::Rectangle { width: w as u32, height: h as u32 },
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
            value: Some(TextureResource::new_ok(Uuid::new_v4(), ResourceKind::Embedded, tex)),
        }),
    );
    MaterialResource::new_ok(Uuid::new_v4(), ResourceKind::Embedded, mat)
}

fn build_terrain(scene: &mut Scene) {
    let grid = 100usize;
    let size = terrain::WORLD_SIZE;
    let half = size * 0.5;
    let step = size / grid as f32;
    // Texture tiling: repeat the grass texture across the terrain.
    let tiles = 60.0;

    let normal = |x: f32, z: f32| {
        let e = 1.0;
        Vector3::new(
            terrain::height(x - e, z) - terrain::height(x + e, z),
            2.0 * e,
            terrain::height(x, z - e) - terrain::height(x, z + e),
        )
        .normalize()
    };
    let vert = |x: f32, z: f32| {
        StaticVertex::from_pos_uv_normal(
            Vector3::new(x, terrain::height(x, z), z),
            Vector2::new((x / size + 0.5) * tiles, (z / size + 0.5) * tiles),
            normal(x, z),
        )
    };

    let mut builder = RawMeshBuilder::<StaticVertex>::new(grid * grid, grid * grid * 6);
    for iz in 0..grid {
        for ix in 0..grid {
            let x0 = -half + ix as f32 * step;
            let z0 = -half + iz as f32 * step;
            let (x1, z1) = (x0 + step, z0 + step);
            // Wound so faces point up (were culled when reversed → saw sky through).
            builder.insert(vert(x0, z0));
            builder.insert(vert(x0, z1));
            builder.insert(vert(x1, z0));
            builder.insert(vert(x1, z0));
            builder.insert(vert(x0, z1));
            builder.insert(vert(x1, z1));
        }
    }

    let mut data = SurfaceData::from_raw_mesh(builder.build());
    let _ = data.calculate_tangents();
    let surface = SurfaceBuilder::new(SurfaceResource::new_embedded(data))
        .with_material(ground_material())
        .build();
    MeshBuilder::new(BaseBuilder::new())
        .with_surfaces(vec![surface])
        .build(&mut scene.graph);
}

impl Game {
    fn build_scene(&mut self, context: &mut PluginContext) {
        let mut scene = Scene::new();

        build_terrain(&mut scene);
        spawn_props(&mut scene);
        self.footprints = obstacles::static_footprints();

        // Enemies are server-authoritative — they arrive via snapshots, not
        // spawned here. (Offline / no server = peaceful sandbox.)

        // Default env-lighting source is SkyBox; with no skybox the flat ground
        // samples the blue sky. Use a flat ambient color instead.
        {
            let ro = scene.rendering_options.get_value_mut_silent();
            ro.environment_lighting_source = EnvironmentLightingSource::AmbientColor;
            ro.ambient_lighting_color = Color::opaque(130, 130, 130);
        }
        // Sun (dialed down — default intensity blew out flat ground).
        DirectionalLightBuilder::new(
            BaseLightBuilder::new(BaseBuilder::new().with_local_transform(
                TransformBuilder::new()
                    .with_local_rotation(UnitQuaternion::face_towards(
                        &Vector3::new(-0.5, -1.0, -0.3),
                        &Vector3::y(),
                    ))
                    .build(),
            ))
            .with_intensity(1.5),
        )
        .build(&mut scene.graph);

        // Character, seated on the shared terrain at the origin.
        self.char_x = 0.0;
        self.char_z = 0.0;
        self.char_y = terrain::height(self.char_x, self.char_z);
        self.cam_pitch = 0.35;
        let spawn = Vector3::new(self.char_x, self.char_y, self.char_z);
        if let Ok(model) = block_on(context.resource_manager.request::<Model>("data/character.glb"))
        {
            self.character = model.instantiate(&mut scene);
            scene.graph[self.character]
                .local_transform_mut()
                .set_position(spawn);

            // Find the AnimationPlayer the glTF import created, and log the clip
            // names so we can confirm what's available.
            if let Some((handle, node)) = scene
                .graph
                .pair_iter_mut()
                .find(|(_, n)| n.cast::<AnimationPlayer>().is_some())
            {
                self.anim_player = handle;
                if let Some(player) = node.cast::<AnimationPlayer>() {
                    let names: Vec<_> =
                        player.animations().iter().map(|a| a.name().to_string()).collect();
                    fyrox::core::log::Log::info(format!("[spike] animations: {names:?}"));
                }
            }
        }

        // Follow camera, aimed at the character.
        let cam_pos = spawn + CAM_OFFSET;
        let look_dir = (spawn + Vector3::new(0.0, 1.0, 0.0)) - cam_pos;
        self.camera = CameraBuilder::new(BaseBuilder::new().with_local_transform(
            TransformBuilder::new()
                .with_local_position(cam_pos)
                .with_local_rotation(UnitQuaternion::face_towards(&look_dir, &Vector3::y()))
                .build(),
        ))
        .build(&mut scene.graph)
        .transmute();

        self.scene = context.scenes.add(scene);
    }

    /// Request an ability: queue it for the server, and start a local cast
    /// (bar + animation) if it has a cast time and we're not already casting.
    fn request_ability(&mut self, slot: u8) {
        self.pending_ability = Some(slot);
        if self.cast_slot.is_none() && cast_time(slot) > 0.0 {
            self.cast_slot = Some(slot);
            self.cast_elapsed = 0.0;
            self.cast_total = cast_time(slot);
        }
    }

    /// Build a minimal fyrox-ui HUD: a static instructions line + a live status
    /// line updated each frame. De-risks the retained-mode UI model.
    fn build_hud(&mut self, context: &mut PluginContext) {
        // The engine starts with an empty UI container when we build our own
        // scene (no `.ui` resource loaded), so add one. It auto-resizes to the
        // window on resize events.
        context
            .user_interfaces
            .add(UserInterface::new(Vector2::new(1024.0, 768.0)));
        let ui = context.user_interfaces.first_mut();
        let mut ctx = ui.build_ctx();
        TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 10.0)))
            .with_text("Fyrox spike — WASD to move (shared terrain + obstacles + animation)")
            .build(&mut ctx);
        self.status_text =
            TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 32.0)))
                .with_text("pos: —")
                .build(&mut ctx)
                .transmute();
        // Centered TPS crosshair — repositioned to screen centre each frame.
        self.crosshair = TextBuilder::new(WidgetBuilder::new())
            .with_text("+")
            .build(&mut ctx)
            .transmute();
        // Cast bar — text-based progress, shown only while casting.
        self.cast_bar = TextBuilder::new(WidgetBuilder::new())
            .with_text("")
            .build(&mut ctx)
            .transmute();
        // Player HP bar (top-left, under the status line).
        self.player_hp_bar =
            TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 54.0)))
                .with_text("")
                .build(&mut ctx)
                .transmute();
        // Centered death message (empty while alive).
        self.center_msg = TextBuilder::new(WidgetBuilder::new())
            .with_text("")
            .build(&mut ctx)
            .transmute();
    }
}

impl Plugin for Game {
    fn register(&self, _context: PluginRegistrationContext) -> GameResult {
        Ok(())
    }

    fn init(&mut self, _scene_path: Option<&str>, mut context: PluginContext) -> GameResult {
        self.build_scene(&mut context);
        // HUD is built lazily on the first update — the UI container isn't
        // populated yet at plugin-init time.

        // Opt-in networking: connect to the existing server if BEVYMMO_SERVER set.
        if let Ok(addr) = std::env::var("BEVYMMO_SERVER") {
            match net::connect(&addr) {
                Ok(link) => {
                    self.net = Some(link);
                    fyrox::core::log::Log::info(format!("[net] connecting to {addr}"));
                }
                Err(e) => fyrox::core::log::Log::err(format!("[net] connect failed: {e}")),
            }
        }
        Ok(())
    }

    fn on_deinit(&mut self, _context: PluginContext) -> GameResult {
        Ok(())
    }

    fn update(&mut self, context: &mut PluginContext) -> GameResult {
        if self.status_text.is_none() {
            self.build_hud(context);
        }
        // TPS free-look cursor capture (click to capture, Esc to release — so
        // launching never hijacks the mouse). winit's `Locked` grab is
        // unsupported on X11, so while captured we ALSO re-center the hidden
        // cursor to the window middle every frame — keeping the pointer inside
        // the window (never steals focus / stops WASD) while raw
        // `DeviceEvent::MouseMotion` drives the look.
        if let GraphicsContext::Initialized(gc) = &context.graphics_context {
            if self.cursor_locked != self.lock_applied {
                if self.cursor_locked {
                    let _ = gc
                        .window
                        .set_cursor_grab(fyrox::window::CursorGrabMode::Locked)
                        .or_else(|_| {
                            gc.window
                                .set_cursor_grab(fyrox::window::CursorGrabMode::Confined)
                        });
                    gc.window.set_cursor_visible(false);
                } else {
                    let _ = gc.window.set_cursor_grab(fyrox::window::CursorGrabMode::None);
                    gc.window.set_cursor_visible(true);
                }
                self.lock_applied = self.cursor_locked;
            }
            if self.cursor_locked {
                let size = gc.window.inner_size();
                let _ = gc.window.set_cursor_position(fyrox::dpi::PhysicalPosition::new(
                    size.width / 2,
                    size.height / 2,
                ));
            }
        }
        let dt = context.dt;
        // UI screen size (auto-tracks the window) — used to project world→screen.
        let screen_size = context.user_interfaces.first().screen_size();
        let mut bar_updates: Vec<(proto::PlayerId, Option<Vector2<f32>>, (i32, i32))> = Vec::new();
        // (enemy id, projected screen pos, (cur,max) HP) for enemy HP bars.
        let mut enemy_bar_updates: Vec<(u32, Option<Vector2<f32>>, (i32, i32))> = Vec::new();
        let Ok(scene) = context.scenes.try_get_mut(self.scene) else {
            return Ok(());
        };

        // WASD relative to the camera's yaw (W = into the screen).
        let (sy, cy) = self.cam_yaw.sin_cos();
        let forward = Vector3::new(-sy, 0.0, -cy);
        let right = Vector3::new(cy, 0.0, -sy);
        let mut dir = Vector3::new(0.0f32, 0.0, 0.0);
        if self.input.fwd {
            dir += forward;
        }
        if self.input.back {
            dir -= forward;
        }
        if self.input.left {
            dir -= right;
        }
        if self.input.right {
            dir += right;
        }
        // No control while dead (waiting to respawn).
        if self.dead {
            dir = Vector3::new(0.0, 0.0, 0.0);
        }
        let moving = dir.norm() > 1e-4;
        // World-space unit move direction — sent verbatim to the server (with
        // yaw 0) so its authoritative sim moves us in the SAME direction we
        // predict, keeping the two copies in lockstep (enemies chase our
        // server-side position, so a mismatch would be visible).
        let move_world = if moving {
            dir.normalize()
        } else {
            Vector3::new(0.0, 0.0, 0.0)
        };
        if moving {
            let step = move_world * MOVE_SPEED * dt;
            self.char_x += step.x;
            self.char_z += step.z;
        }

        // Push out of static props using the SHARED resolver (same code the
        // server runs) — so props block the character here too.
        let resolved = obstacles::resolve(
            CVec3::new(self.char_x, 0.0, self.char_z),
            obstacles::PLAYER_RADIUS,
            &self.footprints,
        );
        self.char_x = resolved.x;
        self.char_z = resolved.z;

        // Vertical: jump + gravity, with the shared terrain as the floor.
        let ground = terrain::height(self.char_x, self.char_z);
        let grounded = self.char_y <= ground + 0.05;
        if self.jump_queued && grounded && !self.dead {
            self.vy = JUMP_IMPULSE;
        }
        self.jump_queued = false;
        if grounded && self.vy <= 0.0 {
            self.char_y = ground;
            self.vy = 0.0;
        } else {
            self.vy += GRAVITY * dt;
            self.char_y += self.vy * dt;
            if self.char_y < ground {
                self.char_y = ground;
                self.vy = 0.0;
            }
        }
        let y = self.char_y;
        if self.character.is_some() {
            let t = scene.graph[self.character].local_transform_mut();
            t.set_position(Vector3::new(self.char_x, y, self.char_z));
            // Face the movement direction (model front is +Z).
            if moving {
                t.set_rotation(UnitQuaternion::face_towards(&dir, &Vector3::y()));
            }
        }
        // Orbit camera: yaw/pitch (mouse-look) around the character, anchored to
        // ground height so jumps read and the camera doesn't bob.
        if self.camera.is_some() {
            let center = Vector3::new(self.char_x, ground + CAM_HEIGHT, self.char_z);
            let (sp, cp) = self.cam_pitch.sin_cos();
            let offset = Vector3::new(sy * cp, sp, cy * cp) * CAM_DISTANCE;
            let cam_pos = center + offset;
            let t = scene.graph[self.camera].local_transform_mut();
            t.set_position(cam_pos);
            t.set_rotation(UnitQuaternion::face_towards(&(center - cam_pos), &Vector3::y()));
        }

        // Spell cast progression: channel the cast time, then trigger release.
        if self.release_timer > 0.0 {
            self.release_timer -= dt;
        }
        let mut casting = false;
        if self.cast_slot.is_some() {
            self.cast_elapsed += dt;
            if self.cast_elapsed >= self.cast_total {
                self.cast_slot = None;
                self.release_timer = CAST_RELEASE_LEN;
            } else {
                casting = true;
            }
        }
        let releasing = self.release_timer > 0.0;

        // Drive animation, priority: cast > release > attack > run > idle.
        // (Matches by substring so it's robust to import name-mangling.)
        if self.attack_timer > 0.0 {
            self.attack_timer -= dt;
        }
        let attacking = self.attack_timer > 0.0;
        if self.anim_player.is_some() {
            if let Some(player) = scene.graph[self.anim_player].cast_mut::<AnimationPlayer>() {
                for anim in player.animations_mut().get_value_mut_silent().iter_mut() {
                    // PLACEHOLDER cast/release clips (uuid-named) — swap these
                    // substrings once the real cast/release clip ids are known.
                    let on = if casting {
                        anim.name().contains("01a07a2b") // cast (channel)
                    } else if releasing {
                        anim.name().contains("01a07a65") // release
                    } else if attacking {
                        anim.name().contains("Sword_Parry")
                    } else if moving {
                        anim.name().contains("Running")
                    } else {
                        anim.name().contains("Breathe")
                    };
                    anim.set_enabled(on);
                    if on {
                        // Cast channel + locomotion loop; attack/release are one-shot.
                        anim.set_loop(!(attacking || releasing));
                        if attacking && self.attack_rewind {
                            anim.rewind();
                        }
                    }
                }
                self.attack_rewind = false;
            }
        }

        // Combat (enemies, damage, health, death) is entirely server-authoritative
        // now — it arrives via snapshots below. All we own locally is the hit
        // flash fade; the flash itself is triggered when our snapshot HP drops.
        if self.damage_flash > 0.0 {
            self.damage_flash = (self.damage_flash - dt * 2.5).max(0.0);
        }

        // --- Networking (opt-in): stream input up, apply snapshots down ---
        if self.net.is_some() {
            self.input_accum += dt;
            let interval = 1.0 / proto::CLIENT_INPUT_HZ as f32;
            if self.input_accum >= interval {
                self.input_accum = 0.0;
                // Send our world-space move direction with yaw 0, so the server
                // reproduces exactly the movement we predicted. Frozen while dead.
                let mv = if self.dead {
                    proto::Vec2::ZERO
                } else {
                    proto::Vec2::new(move_world.x, move_world.z)
                };
                self.input_seq += 1;
                let cmd = proto::InputCommand {
                    seq: self.input_seq,
                    move_dir: mv,
                    yaw: 0.0,
                    buttons: proto::Buttons::default(),
                    ability_slot: self.pending_ability.take(),
                    // Aim along the camera/crosshair forward (TPS aiming).
                    aim_point: {
                        let (sp, cp) = self.cam_pitch.sin_cos();
                        Some(proto::Vec3::new(
                            self.char_x - sy * cp * 20.0,
                            y + CAM_HEIGHT - sp * 20.0,
                            self.char_z - cy * cp * 20.0,
                        ))
                    },
                };
                if let Some(link) = &self.net {
                    let _ = link.to_net.send(proto::ClientMessage::Input(cmd));
                }
            }

            let messages: Vec<proto::ServerMessage> = self
                .net
                .as_ref()
                .map(|link| link.from_net.lock().unwrap().try_iter().collect())
                .unwrap_or_default();
            for msg in messages {
                match msg {
                    proto::ServerMessage::Welcome { your_id, .. } => {
                        self.local_id = Some(your_id);
                        fyrox::core::log::Log::info(format!("[net] welcomed as player {your_id}"));
                    }
                    proto::ServerMessage::Snapshot { players, enemies, projectiles, .. } => {
                        for snap in players {
                            let pos =
                                Vector3::new(snap.position.x, snap.position.y, snap.position.z);
                            if Some(snap.id) == self.local_id {
                                // Our own avatar: authoritative health/death (we
                                // keep predicting position for responsiveness).
                                self.player_max = snap.health.max;
                                if snap.health.current < self.player_health {
                                    self.damage_flash = 1.0; // took a hit
                                }
                                self.player_health = snap.health.current;
                                let now_dead = snap.health.current <= 0;
                                // Snap prediction to the authoritative position on
                                // the FIRST fix (server spawns us near town, not at
                                // our local origin) and again on respawn.
                                let first = self.local_snap_pos.is_none();
                                if first || (self.dead && !now_dead) {
                                    self.char_x = pos.x;
                                    self.char_y = pos.y;
                                    self.char_z = pos.z;
                                    self.vy = 0.0;
                                }
                                self.dead = now_dead;
                                self.local_snap_pos = Some(pos);
                                continue; // never puppet our own body's position
                            }
                            self.remote_health
                                .insert(snap.id, (snap.health.current, snap.health.max));
                            // Store the target; the per-frame lerp moves the node.
                            self.remote_targets.insert(snap.id, pos);
                            if !self.remotes.contains_key(&snap.id) {
                                let h =
                                    spawn_box(scene, pos, Vector3::new(0.8, 1.8, 0.8), snap.yaw);
                                self.remotes.insert(snap.id, h);
                                fyrox::core::log::Log::info(format!(
                                    "[net] spawned avatar for player {}",
                                    snap.id
                                ));
                            }
                        }

                        // Enemies (server-authoritative): spawn/update/remove
                        // their body nodes; scale up while winding up a strike.
                        let base = Vector3::new(0.8, 1.8, 0.8);
                        let mut live_enemies = std::collections::HashSet::new();
                        for en in &enemies {
                            live_enemies.insert(en.id);
                            self.enemy_health
                                .insert(en.id, (en.health.current, en.health.max));
                            let pos =
                                Vector3::new(en.position.x, en.position.y, en.position.z);
                            let node = *self
                                .server_enemies
                                .entry(en.id)
                                .or_insert_with(|| spawn_box(scene, pos, base, en.yaw));
                            let scale = if en.winding_up { base * 1.3 } else { base };
                            let t = scene.graph[node].local_transform_mut();
                            t.set_position(pos);
                            t.set_rotation(UnitQuaternion::from_axis_angle(
                                &Vector3::y_axis(),
                                en.yaw,
                            ));
                            t.set_scale(scale);
                        }
                        // Drop enemies the server no longer reports (killed/despawned).
                        self.server_enemies.retain(|id, node| {
                            if live_enemies.contains(id) {
                                true
                            } else {
                                scene.graph.remove_node(*node);
                                false
                            }
                        });
                        self.enemy_health.retain(|id, _| live_enemies.contains(id));

                        // Projectiles are transient: update/spawn present ones,
                        // then remove any handle no longer in the snapshot.
                        let mut live = std::collections::HashSet::new();
                        for proj in &projectiles {
                            live.insert(proj.id);
                            let pos =
                                Vector3::new(proj.position.x, proj.position.y, proj.position.z);
                            if let Some(&h) = self.projectiles.get(&proj.id) {
                                scene.graph[h].local_transform_mut().set_position(pos);
                            } else {
                                let h = spawn_box(scene, pos, Vector3::new(0.3, 0.3, 0.3), 0.0);
                                self.projectiles.insert(proj.id, h);
                                fyrox::core::log::Log::info(format!(
                                    "[net] projectile {} spawned",
                                    proj.id
                                ));
                            }
                        }
                        self.projectiles.retain(|id, h| {
                            if live.contains(id) {
                                true
                            } else {
                                scene.graph.remove_node(*h);
                                false
                            }
                        });
                    }
                    proto::ServerMessage::PlayerLeft { id } => {
                        if let Some(h) = self.remotes.remove(&id) {
                            scene.graph.remove_node(h);
                        }
                        self.remote_health.remove(&id);
                        self.remote_targets.remove(&id);
                    }
                    _ => {}
                }
            }

            // Smoothly lerp each avatar toward its latest snapshot position
            // (server ticks at 20Hz; this removes the teleport-between-ticks jitter).
            let a = (dt * 12.0).min(1.0);
            for (&pid, &h) in &self.remotes {
                if let Some(&target) = self.remote_targets.get(&pid) {
                    let cur = scene.graph[h].global_position();
                    scene.graph[h]
                        .local_transform_mut()
                        .set_position(cur + (target - cur) * a);
                }
            }

            // Project each remote avatar's head to screen for its HP bar.
            for (&pid, &h) in &self.remotes {
                let head = scene.graph[h].global_position() + Vector3::new(0.0, 2.2, 0.0);
                let sp = scene.graph[self.camera]
                    .cast::<Camera>()
                    .and_then(|cam| cam.project(head, screen_size));
                let hp = self.remote_health.get(&pid).copied().unwrap_or((0, 0));
                bar_updates.push((pid, sp, hp));
            }

            // Project each enemy's head to screen for its HP bar.
            for (&eid, &h) in &self.server_enemies {
                let head = scene.graph[h].global_position() + Vector3::new(0.0, 1.6, 0.0);
                let sp = scene.graph[self.camera]
                    .cast::<Camera>()
                    .and_then(|cam| cam.project(head, screen_size));
                let hp = self.enemy_health.get(&eid).copied().unwrap_or((0, 0));
                enemy_bar_updates.push((eid, sp, hp));
            }
        }

        // World-anchored HP bars: create/update a text widget per remote player,
        // positioned at its projected screen location (off-screen if behind us).
        if self.net.is_some() {
            let ui = context.user_interfaces.first_mut();
            // Drop HP bars for players who left.
            let remotes = &self.remotes;
            self.health_bars.retain(|pid, h| {
                if remotes.contains_key(pid) {
                    true
                } else {
                    ui.send(*h, WidgetMessage::Remove);
                    false
                }
            });
            for (pid, sp, (cur, max)) in bar_updates {
                let handle = *self.health_bars.entry(pid).or_insert_with(|| {
                    let mut ctx = ui.build_ctx();
                    TextBuilder::new(WidgetBuilder::new())
                        .with_text("")
                        .build(&mut ctx)
                        .transmute()
                });
                let pos = sp.unwrap_or(Vector2::new(-1000.0, -1000.0));
                ui.send(handle, WidgetMessage::DesiredPosition(pos));
                ui.send(handle, TextMessage::Text(format!("HP {cur}/{max}")));
            }

            // Enemy HP bars — same lazy create / retain pattern as players.
            let enemies_alive = &self.server_enemies;
            self.enemy_bars.retain(|id, h| {
                if enemies_alive.contains_key(id) {
                    true
                } else {
                    ui.send(*h, WidgetMessage::Remove);
                    false
                }
            });
            for (eid, sp, (cur, max)) in enemy_bar_updates {
                let handle = *self.enemy_bars.entry(eid).or_insert_with(|| {
                    let mut ctx = ui.build_ctx();
                    TextBuilder::new(WidgetBuilder::new())
                        .with_text("")
                        .build(&mut ctx)
                        .transmute()
                });
                let pos = sp.unwrap_or(Vector2::new(-1000.0, -1000.0));
                ui.send(handle, WidgetMessage::DesiredPosition(pos));
                ui.send(handle, TextMessage::Text(format!("Enemy {cur}/{max}")));
            }
        }

        // Live HUD status (fyrox-ui message to the text widget).
        if self.status_text.is_some() {
            let s = format!(
                "pos: {:.1}, {:.1}   {}",
                self.char_x,
                self.char_z,
                if moving { "running" } else { "idle" }
            );
            let ui = context.user_interfaces.first_mut();
            ui.send(self.status_text, TextMessage::Text(s));
            // Keep the crosshair centered (glyph offset so the '+' sits on centre).
            ui.send(
                self.crosshair,
                WidgetMessage::DesiredPosition(Vector2::new(
                    screen_size.x * 0.5 - 4.0,
                    screen_size.y * 0.5 - 8.0,
                )),
            );
            // Cast bar (text-based) while channeling.
            let cast_text = if casting {
                let frac = (self.cast_elapsed / self.cast_total).clamp(0.0, 1.0);
                let filled = (frac * 20.0) as usize;
                format!(
                    "Casting [{}{}] {:.0}%",
                    "#".repeat(filled),
                    "-".repeat(20 - filled),
                    frac * 100.0
                )
            } else {
                String::new()
            };
            ui.send(self.cast_bar, TextMessage::Text(cast_text));
            ui.send(
                self.cast_bar,
                WidgetMessage::DesiredPosition(Vector2::new(
                    screen_size.x * 0.5 - 90.0,
                    screen_size.y * 0.72,
                )),
            );

            // Flash the crosshair red on hit for centre-screen feedback.
            let cross_col = if self.damage_flash > 0.0 {
                Color::opaque(255, 60, 60)
            } else {
                Color::WHITE
            };
            ui.send(
                self.crosshair,
                WidgetMessage::Foreground(Brush::Solid(cross_col).into()),
            );

            // Player HP bar + death banner only make sense with a server (combat
            // is authoritative). Offline is a peaceful sandbox — hide them.
            if self.net.is_some() {
                let hp_frac =
                    (self.player_health as f32 / self.player_max.max(1) as f32).clamp(0.0, 1.0);
                let filled = (hp_frac * 20.0).round() as usize;
                ui.send(
                    self.player_hp_bar,
                    TextMessage::Text(format!(
                        "HP [{}{}] {}/{}",
                        "#".repeat(filled),
                        "-".repeat(20 - filled),
                        self.player_health,
                        self.player_max
                    )),
                );
                let hp_col = if self.damage_flash > 0.0 {
                    Color::opaque(255, 40, 40)
                } else if hp_frac < 0.35 {
                    Color::opaque(235, 110, 70)
                } else {
                    Color::opaque(120, 220, 120)
                };
                ui.send(
                    self.player_hp_bar,
                    WidgetMessage::Foreground(Brush::Solid(hp_col).into()),
                );

                // Centered death banner (server owns the respawn timing).
                let center_text = if self.dead {
                    "You died — respawning…".to_string()
                } else {
                    String::new()
                };
                ui.send(self.center_msg, TextMessage::Text(center_text));
                ui.send(
                    self.center_msg,
                    WidgetMessage::DesiredPosition(Vector2::new(
                        screen_size.x * 0.5 - 90.0,
                        screen_size.y * 0.4,
                    )),
                );
            }
        }
        Ok(())
    }

    fn on_os_event(&mut self, event: &Event<()>, _context: PluginContext) -> GameResult {
        // Left-click captures the cursor for free-look; Escape releases it.
        if let Event::WindowEvent {
            event: WindowEvent::MouseInput { state, button, .. },
            ..
        } = event
        {
            if *button == MouseButton::Left && *state == ElementState::Pressed {
                self.cursor_locked = true;
            }
        }
        // Captured-cursor free-look: raw mouse motion turns the camera.
        if let Event::DeviceEvent {
            event: DeviceEvent::MouseMotion { delta },
            ..
        } = event
        {
            if self.cursor_locked {
                self.cam_yaw -= delta.0 as f32 * LOOK_SENS;
                self.cam_pitch = (self.cam_pitch + delta.1 as f32 * LOOK_SENS).clamp(-0.2, 1.2);
            }
        }
        if let Event::WindowEvent {
            event: WindowEvent::KeyboardInput { event: ke, .. },
            ..
        } = event
        {
            if let PhysicalKey::Code(code) = ke.physical_key {
                let pressed = ke.state == ElementState::Pressed;
                match code {
                    KeyCode::KeyW => self.input.fwd = pressed,
                    KeyCode::KeyS => self.input.back = pressed,
                    KeyCode::KeyA => self.input.left = pressed,
                    KeyCode::KeyD => self.input.right = pressed,
                    KeyCode::Digit1 if pressed => self.request_ability(0),
                    KeyCode::Digit2 if pressed => self.request_ability(1),
                    KeyCode::Digit3 if pressed => self.request_ability(2),
                    KeyCode::KeyR if pressed => {
                        // Cosmetic swing animation only; damage is server-side.
                        self.attack_timer = ATTACK_LEN;
                        self.attack_rewind = true;
                    }
                    KeyCode::Space if pressed => self.jump_queued = true,
                    KeyCode::Escape if pressed => self.cursor_locked = false,
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn on_ui_message(
        &mut self,
        _context: &mut PluginContext,
        _message: &UiMessage,
        _ui_handle: Handle<UserInterface>,
    ) -> GameResult {
        Ok(())
    }
}
