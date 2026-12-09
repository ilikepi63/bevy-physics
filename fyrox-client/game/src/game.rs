use fyrox::graph::SceneGraph;
use fyrox::{
    core::{
        algebra::{Matrix3, Point3, UnitQuaternion, Vector2, Vector3},
        color::Color,
        futures::executor::block_on,
        pool::Handle,
        reflect::prelude::*,
        visitor::prelude::*,
    },
    engine::GraphicsContext,
    event::{DeviceEvent, ElementState, Event, MouseButton, WindowEvent},
    gui::{
        brush::Brush,
        button::{ButtonBuilder, ButtonMessage},
        message::{MessageDirection, UiMessage},
        stack_panel::StackPanelBuilder,
        text::{TextBuilder, TextMessage},
        widget::{WidgetBuilder, WidgetMessage},
        window::{WindowBuilder, WindowMessage, WindowTitle},
        HorizontalAlignment, Orientation, Thickness, UiNode, UserInterface, VerticalAlignment,
    },
    keyboard::{KeyCode, PhysicalKey},
    plugin::{error::GameResult, Plugin, PluginContext, PluginRegistrationContext},
    resource::model::{Model, ModelResourceExtension},
    resource::texture::Texture,
    scene::{
        base::BaseBuilder,
        camera::{Camera, CameraBuilder},
        collider::{ColliderBuilder, ColliderShape, GeometrySource, TrimeshShape},
        graph::physics::RayCastOptions,
        light::{directional::DirectionalLightBuilder, BaseLightBuilder},
        mesh::Mesh,
        node::Node,
        rigidbody::{RigidBodyBuilder, RigidBodyType},
        transform::TransformBuilder,
        EnvironmentLightingSource, Scene,
    },
};

use std::collections::HashMap;

use bevy_physics_common as proto;
use bevy_physics_common::obstacles;
use bevy_physics_common::terrain;
use bevy_physics_common::Vec3 as CVec3;

use crate::actors::{self, Actor, ActorModels};
use crate::build_terrain;
use crate::driver;
use crate::net;
use crate::Input;

use crate::spawn_box;
use crate::spawn_reach_wedge;
use crate::status_bar::StatusBar;
use crate::spawn_colored_box;
use crate::FloatText;

/// Walk speed (m/s), matching the Bevy client's `MovementResource`.
const MOVE_SPEED: f32 = 7.0;
/// Jump take-off speed (m/s) and gravity, matching the Bevy controller feel.
const JUMP_IMPULSE: f32 = 7.0;
const GRAVITY: f32 = -19.62;
/// Camera offset behind + above the character (initial, before mouse-look).
const CAM_OFFSET: Vector3<f32> = Vector3::new(0.0, 3.0, 6.0);
/// Orbit camera distance from the character, and the height it orbits/looks
/// at: ~0.5 m above the head (WoW style), so the character sits low in the frame
/// and the centre crosshair has a clear line forward. The aim ray starts here.
const CAM_DISTANCE: f32 = 4.5;
const CAM_HEIGHT: f32 = 2.3;
/// Mouse-look sensitivity (radians per pixel).
const LOOK_SENS: f32 = 0.005;
/// One-shot attack clip hold (Sword_Attack: 1.5 s raw, played at 1.5×).
const ATTACK_LEN: f32 = 1.0;
/// How long the spell-release animation holds after a cast fires.
const CAST_RELEASE_LEN: f32 = 0.5;
/// How long a swing's hit-area wedge stays on the ground.
const REACH_SHOW_SECS: f32 = 0.6;


/// Floating-number lifetime (s) and how far it rises over that time (px).
const FLOAT_LIFETIME: f32 = 1.4;
const FLOAT_RISE: f32 = 80.0;

/// Number of hotbar slots in the action bar.
const HOTBAR_SLOTS: usize = 5;

/// The 5 hotbar keybinds. A newtype so `Game` can keep `#[derive(Default)]`
/// (`KeyCode` has no `Default`); defaults to keys 1–5.
#[derive(Debug, Clone)]
struct KeyBinds([KeyCode; HOTBAR_SLOTS]);

impl Default for KeyBinds {
    fn default() -> Self {
        KeyBinds([
            KeyCode::Digit1,
            KeyCode::Digit2,
            KeyCode::Digit3,
            KeyCode::Digit4,
            KeyCode::Digit5,
        ])
    }
}

/// Human-readable label for a keybind (e.g. `Digit1` -> "1", `KeyQ` -> "Q").
fn key_label(key: KeyCode) -> String {
    let raw = format!("{key:?}");
    raw.strip_prefix("Digit")
        .or_else(|| raw.strip_prefix("Key"))
        .map(|s| s.to_owned())
        .unwrap_or(raw)
}

/// Short label shown on an action-bar slot: its keybind + assigned spell name.
fn slot_label(key: KeyCode, spell: Option<&str>) -> String {
    format!("[{}]\n{}", key_label(key), spell.unwrap_or("—"))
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
    /// The instantiated map root, for computing the drop-in spawn.
    #[visit(skip)]
    #[reflect(hidden)]
    map: Handle<Node>,
    /// Whether the map's trimesh collider has been built (deferred until the
    /// mesh surface data has finished streaming in).
    #[visit(skip)]
    #[reflect(hidden)]
    did_build_collider: bool,
    /// Meshy albedo bound onto the map surfaces once they finish streaming in
    /// (see the collider-build block). Loaded in `build_scene`.
    #[visit(skip)]
    #[reflect(hidden)]
    map_material: Option<fyrox::material::MaterialResource>,
    /// Whether the one-time "drop the player onto the map" spawn has run.
    #[visit(skip)]
    #[reflect(hidden)]
    did_spawn_drop: bool,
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
    /// Desired cursor-capture state (right-click to capture, Esc to release).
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
    /// Our own animated model (root = `character`).
    #[visit(skip)]
    #[reflect(hidden)]
    local_actor: Option<Actor>,
    /// Loaded character/monster/prop models, instantiated per actor.
    #[visit(skip)]
    #[reflect(hidden)]
    models: ActorModels,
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
    remotes: HashMap<proto::PlayerId, Actor>,
    #[visit(skip)]
    #[reflect(hidden)]
    input_accum: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    input_seq: u32,
    /// Spell id whose `ReleaseCast` goes out this frame (an instant spell, or a
    /// cast-time spell whose bar just completed), with the aim at that moment.
    #[visit(skip)]
    #[reflect(hidden)]
    pending_ability: Option<u8>,
    /// Cast-time spell whose `BeginCast` goes out this frame.
    #[visit(skip)]
    #[reflect(hidden)]
    pending_begin: Option<u8>,
    /// Live projectiles replicated from server snapshots, by id.
    #[visit(skip)]
    #[reflect(hidden)]
    projectiles: HashMap<u32, (Handle<Node>, proto::ProjectileSnapshot)>,
    /// One-shot attack (weapon swing) countdown, retriggered on R.
    #[visit(skip)]
    #[reflect(hidden)]
    attack_timer: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    attack_rewind: bool,
    /// Spell cast state: which spell id is channeling + elapsed/total cast time.
    #[visit(skip)]
    #[reflect(hidden)]
    cast_ability: Option<u8>,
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
    // --- Action bar / spellbook / keybinds ---
    /// Spell id assigned to each of the 5 hotbar slots (None = empty).
    #[visit(skip)]
    #[reflect(hidden)]
    action_bar: [Option<u8>; 5],
    /// Client-side predicted cooldown remaining per spell id (seconds). Mirrors
    /// the server's authoritative cooldown so the action bar can show a timer and
    /// we don't send casts the server would reject.
    #[visit(skip)]
    #[reflect(hidden)]
    cooldowns: HashMap<u8, f32>,
    /// Key that triggers each hotbar slot (rebindable via the Esc menu).
    #[visit(skip)]
    #[reflect(hidden)]
    keybinds: KeyBinds,
    /// The 5 action-bar button widgets + their label text widgets.
    #[visit(skip)]
    #[reflect(hidden)]
    bar_buttons: [Handle<UiNode>; 5],
    /// The action-bar container; repositioned to bottom-centre each frame (the
    /// UI root is a Canvas, so it can't auto-anchor).
    #[visit(skip)]
    #[reflect(hidden)]
    bar_panel: Handle<UiNode>,
    #[visit(skip)]
    #[reflect(hidden)]
    bar_labels: [Handle<UiNode>; 5],
    /// Spellbook / builder / specialization window (toggled with B).
    #[visit(skip)]
    #[reflect(hidden)]
    spellcraft: Option<crate::spellcraft_ui::SpellcraftUi>,
    #[visit(skip)]
    #[reflect(hidden)]
    spellbook_open: bool,
    /// Our spells from the server's `Spellbook`, resolved with our
    /// specialization (unusable designs are left out), plus their names.
    #[visit(skip)]
    #[reflect(hidden)]
    spells: HashMap<u8, proto::SpellStats>,
    #[visit(skip)]
    #[reflect(hidden)]
    spell_names: HashMap<u8, String>,
    /// Keybind window (toggled with Esc) + its per-slot rebind buttons/labels.
    #[visit(skip)]
    #[reflect(hidden)]
    keybind_win: Handle<UiNode>,
    /// The keybind menu's footer Close button.
    #[visit(skip)]
    #[reflect(hidden)]
    keybind_close: Handle<UiNode>,
    #[visit(skip)]
    #[reflect(hidden)]
    keybind_open: bool,
    #[visit(skip)]
    #[reflect(hidden)]
    rebind_buttons: [Handle<UiNode>; 5],
    #[visit(skip)]
    #[reflect(hidden)]
    rebind_labels: [Handle<UiNode>; 5],
    /// Slot index awaiting a key press to rebind (set by clicking a rebind row).
    #[visit(skip)]
    #[reflect(hidden)]
    rebinding: Option<usize>,
    /// Server-authoritative enemies, mirrored for rendering (body node, HP bar,
    /// and last-known health), keyed by enemy id — same pattern as remotes.
    #[visit(skip)]
    #[reflect(hidden)]
    server_enemies: HashMap<u32, Actor>,
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_bars: HashMap<u32, Handle<UiNode>>,
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_health: HashMap<u32, (i32, i32)>,
    /// Enemy kind per id, for name labels + sizing/colour on (re)spawn.
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_kind: HashMap<u32, proto::EnemyKind>,
    /// Active buffs/debuffs per enemy id, mirrored from snapshots.
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_statuses: HashMap<u32, Vec<proto::StatusSnapshot>>,
    /// Status bar (buff/debuff chips) per enemy id, above its HP bar.
    #[visit(skip)]
    #[reflect(hidden)]
    enemy_status_bars: HashMap<u32, StatusBar>,
    /// Loot drops rendered from snapshots (id → world node).
    #[visit(skip)]
    #[reflect(hidden)]
    loot_nodes: HashMap<u32, Handle<Node>>,
    /// World-anchored HP bar (fyrox-ui text) per remote player, + their HP.
    #[visit(skip)]
    #[reflect(hidden)]
    health_bars: HashMap<proto::PlayerId, Handle<UiNode>>,
    #[visit(skip)]
    #[reflect(hidden)]
    remote_health: HashMap<proto::PlayerId, (i32, i32)>,
    /// Active buffs/debuffs + status bar per remote player.
    #[visit(skip)]
    #[reflect(hidden)]
    remote_statuses: HashMap<proto::PlayerId, Vec<proto::StatusSnapshot>>,
    #[visit(skip)]
    #[reflect(hidden)]
    remote_status_bars: HashMap<proto::PlayerId, StatusBar>,
    /// Our own buffs/debuffs (from our snapshot) + their HUD status bar. Also
    /// scales predicted movement (slows/stuns) to match the server.
    #[visit(skip)]
    #[reflect(hidden)]
    player_statuses: Vec<proto::StatusSnapshot>,
    #[visit(skip)]
    #[reflect(hidden)]
    player_status_bar: Option<StatusBar>,
    /// Local player health, mirrored from our own authoritative PlayerSnapshot.
    #[visit(skip)]
    #[reflect(hidden)]
    player_health: i32,
    #[visit(skip)]
    #[reflect(hidden)]
    player_max: i32,
    /// Local secondary resource (mana/rage/energy) + its max, mirrored from our
    /// own PlayerSnapshot. Drives the resource bar and the cast cost pre-check.
    #[visit(skip)]
    #[reflect(hidden)]
    player_resource: i32,
    #[visit(skip)]
    #[reflect(hidden)]
    player_resource_max: i32,
    #[visit(skip)]
    #[reflect(hidden)]
    player_resource_name: &'static str,
    /// Countdown for the "not enough <resource>" HUD hint after a blocked cast.
    #[visit(skip)]
    #[reflect(hidden)]
    low_res_timer: f32,
    #[visit(skip)]
    #[reflect(hidden)]
    resource_bar: Handle<UiNode>,
    /// Hit-feedback flash (1 → 0), tints the HP bar + crosshair red.
    #[visit(skip)]
    #[reflect(hidden)]
    damage_flash: f32,
    /// Death state, from our snapshot; drives the death message + input freeze.
    #[visit(skip)]
    #[reflect(hidden)]
    dead: bool,
    /// Configured server address (env or `data/server.txt`), for the HUD's
    /// connection status.
    #[visit(skip)]
    #[reflect(hidden)]
    server_addr: Option<String>,
    /// The renet connection is up (from the network thread).
    #[visit(skip)]
    #[reflect(hidden)]
    net_connected: bool,
    /// Server clock as of the last replicated version, and our `driver_time`
    /// when it arrived — to estimate the server clock for projectiles/timers.
    #[visit(skip)]
    #[reflect(hidden)]
    server_time: f64,
    #[visit(skip)]
    #[reflect(hidden)]
    server_time_at: f32,
    /// Full-screen "connecting / can't reach server" blocker + its text.
    #[visit(skip)]
    #[reflect(hidden)]
    conn_overlay: Handle<UiNode>,
    #[visit(skip)]
    #[reflect(hidden)]
    conn_text: Handle<UiNode>,
    /// On-screen touch controls (see `touch.rs`).
    #[visit(skip)]
    #[reflect(hidden)]
    touch: crate::touch::TouchControls,
    /// E2E automation port (opt-in via `BEVYMMO_DRIVER`), plus frame/time
    /// counters it reports so tests can wait on progress.
    #[visit(skip)]
    #[reflect(hidden)]
    driver: Option<driver::Driver>,
    #[visit(skip)]
    #[reflect(hidden)]
    driver_frame: u64,
    #[visit(skip)]
    #[reflect(hidden)]
    driver_time: f32,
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
    /// Server announcement (e.g. a boss kill) shown in the centre banner, with
    /// its remaining display time in seconds.
    #[visit(skip)]
    #[reflect(hidden)]
    announcement: Option<(String, f32)>,
    /// Live floating combat numbers (damage), aged out each frame.
    #[visit(skip)]
    #[reflect(hidden)]
    float_texts: Vec<FloatText>,
    /// Progression, mirrored from our own PlayerSnapshot (server-authoritative).
    #[visit(skip)]
    #[reflect(hidden)]
    player_xp: u32,
    #[visit(skip)]
    #[reflect(hidden)]
    player_level: u32,
    #[visit(skip)]
    #[reflect(hidden)]
    player_gold: u32,
    /// HUD line showing level / XP / gold.
    #[visit(skip)]
    #[reflect(hidden)]
    prog_bar: Handle<UiNode>,
    /// Latest kill-quest state from our snapshot, + its HUD line.
    #[visit(skip)]
    #[reflect(hidden)]
    player_quest: Option<proto::QuestSnapshot>,
    #[visit(skip)]
    #[reflect(hidden)]
    quest_bar: Handle<UiNode>,
    /// Hit area of the melee/area ability just queued — `(range, half_angle)`,
    /// drawn as a ground wedge when its packet goes out — plus the live wedge
    /// node and how long it stays up.
    #[visit(skip)]
    #[reflect(hidden)]
    pending_reach: Option<(f32, f32)>,
    #[visit(skip)]
    #[reflect(hidden)]
    reach_node: Handle<Node>,
    #[visit(skip)]
    #[reflect(hidden)]
    reach_timer: f32,
}

/// Floor height beneath `(x, z)`, found by casting a ray *down from `from_y`*
/// against the map collider and taking the first surface below. `from_y` is
/// lifted a little above the character so small steps are climbed, but geometry
/// *overhead* (ceilings, arches, pillar tops) is ignored — this map is a 3D
/// level with stacked floors, so a single "topmost surface" would snap the
/// character onto ceilings. Falls back to the flat terrain when the collider
/// isn't ready (before the first physics step) or the point is off the mesh.
fn map_ground(scene: &Scene, x: f32, z: f32, from_y: f32) -> f32 {
    let mut hits = Vec::new();
    scene.graph.physics.cast_ray(
        RayCastOptions {
            ray_origin: Point3::new(x, from_y, z),
            ray_direction: Vector3::new(0.0, -1.0, 0.0),
            max_len: 20_000.0,
            groups: Default::default(),
            sort_results: true,
        },
        &mut hits,
    );
    hits.first()
        .map(|i| i.position.y)
        .unwrap_or_else(|| terrain::height(x, z))
}

/// How far above the feet the ground ray starts — the max height a single step
/// can climb before a face reads as a wall instead.
const STEP_UP: f32 = 0.6;

/// Bundled server-address file (`host:port` on the first non-comment line).
/// Shipped inside the APK's assets, so phones know where to connect.
const SERVER_ADDRESS_FILE: &str = "data/server.txt";

/// The server to connect to: `BEVYMMO_SERVER` wins (desktop dev override),
/// then the bundled `data/server.txt`. `None` (or an empty file) = offline.
/// Read through Fyrox's io layer so it resolves from APK assets on Android.
fn server_address() -> Option<String> {
    if let Ok(addr) = std::env::var("BEVYMMO_SERVER") {
        return Some(addr);
    }
    let bytes = block_on(fyrox::core::io::load_file(SERVER_ADDRESS_FILE)).ok()?;
    String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
}

impl Game {
    fn build_scene(&mut self, context: &mut PluginContext) {
        let mut scene = Scene::new();

        // Real map mesh: render *and* collide against the exact geometry the
        // server uses, scaled by the shared MAP_SCALE so the two can never
        // disagree. A static trimesh collider on the imported mesh lets the
        // client seat/predict on the same surface (via `map_ground`). Falls back
        // to the flat procedural terrain when the asset can't be loaded.
        if let Ok(map) = block_on(context.resource_manager.request::<Model>("data/map.glb")) {
            let root = map.instantiate(&mut scene);
            self.map = root;
            let s = proto::map::MAP_SCALE;
            scene.graph[root]
                .local_transform_mut()
                .set_scale(Vector3::new(s, s, s));
            // Load the Meshy albedo now; it's bound onto the map surfaces later,
            // once they've streamed in (see the collider-build block). Fyrox's
            // glTF loader doesn't map glTF `baseColorTexture` into the standard
            // shader's `diffuseTexture` slot, so the map imports flat grey and we
            // set it ourselves (same path the ground/boxes use).
            match block_on(context.resource_manager.request::<Texture>("data/map_albedo.png")) {
                Ok(tex) => self.map_material = Some(crate::textured_material(tex)),
                Err(_) => fyrox::core::log::Log::warn("[map] albedo texture load failed"),
            }
            // NOTE: the trimesh collider is NOT built here. The mesh surface data
            // streams in asynchronously, so building it now yields an *empty*
            // collider (raycasts miss → the player falls back to flat terrain and
            // floats above the map). It's built in `update` once every surface has
            // loaded — see `ensure_map_collider`.
        } else {
            fyrox::core::log::Log::warn("[map] map.glb load failed; using flat terrain");
            build_terrain(&mut scene);
        }
        // Procedural props (old town houses/trees/rocks) are disabled: they were
        // placed at the old flat-terrain height and float on the real map. No
        // visuals and no collision footprints, so nothing invisible blocks the
        // player either.
        self.footprints = Vec::new();

        // Enemies are server-authoritative — they arrive via snapshots, not
        // spawned here. (Offline / no server = peaceful sandbox.)

        // Drop the built-in blue skybox so the background clears to black
        // (Scene defaults `sky_box` to a blue sky).
        scene.set_skybox(None);
        // Default env-lighting source is SkyBox; with no skybox the flat ground
        // samples the blue sky. Use a flat ambient color instead.
        {
            let ro = scene.rendering_options.get_value_mut_silent();
            ro.environment_lighting_source = EnvironmentLightingSource::AmbientColor;
            ro.ambient_lighting_color = Color::opaque(190, 190, 190);
        }
        // Sun (dialed down — default intensity blew out flat ground).
        DirectionalLightBuilder::new(
            BaseLightBuilder::new(
                BaseBuilder::new().with_local_transform(
                    TransformBuilder::new()
                        .with_local_rotation(UnitQuaternion::face_towards(
                            &Vector3::new(-0.5, -1.0, -0.3),
                            &Vector3::y(),
                        ))
                        .build(),
                ),
            )
            .with_intensity(2.5),
        )
        .build(&mut scene.graph);

        // Character, seated on the shared terrain at the origin.
        self.char_x = 0.0;
        self.char_z = 0.0;
        // Spawn: seat on the first surface below a high starting point.
        self.char_y = map_ground(&scene, self.char_x, self.char_z, 1_000.0);
        // Rest looking straight forward from the character (level), not tilted
        // down — so the crosshair points at the horizon and aiming feels natural.
        self.cam_pitch = 0.0;
        let spawn = Vector3::new(self.char_x, self.char_y, self.char_z);
        self.models = ActorModels::load(&context.resource_manager);
        let class = net::chosen_class();
        if let Some(model) = self.models.for_class(class) {
            let mut actor = Actor::spawn(&mut scene, model, spawn, 0.0, 1.0);
            if let Some(weapon) = self.models.weapon_for_class(class) {
                actor.attach_weapon(&mut scene, weapon);
            }
            self.character = actor.root;
            self.local_actor = Some(actor);
        }

        // Follow camera, aimed at the character.
        let cam_pos = spawn + CAM_OFFSET;
        let look_dir = (spawn + Vector3::new(0.0, 1.0, 0.0)) - cam_pos;
        self.camera = CameraBuilder::new(
            BaseBuilder::new().with_local_transform(
                TransformBuilder::new()
                    .with_local_position(cam_pos)
                    .with_local_rotation(UnitQuaternion::face_towards(&look_dir, &Vector3::y()))
                    .build(),
            ),
        )
        .build(&mut scene.graph)
        .transmute();

        self.scene = context.scenes.add(scene);
    }

    /// Request a spell by id. Instant spells send a `ReleaseCast` now; a
    /// cast-time spell sends `BeginCast` and starts the local cast bar, then
    /// `ReleaseCast` when the bar completes (so e.g. the fireball leaves at the
    /// end of the bar). Each release carries the crosshair aim at that moment.
    /// The server validates everything (cast time, cooldown, cost).
    fn request_cast(&mut self, ability_id: u8) {
        let Some(ability) = self.spell(ability_id) else {
            return;
        };
        // Client-side pre-checks mirroring the server's authoritative `try_cast`
        // (cooldown + cost), so we never start/send a cast the server rejects.
        // Only enforced when connected — offline has no resource/cooldown sim.
        if self.net.is_some() {
            if self.cooldowns.get(&ability_id).copied().unwrap_or(0.0) > 0.0 {
                return; // still on cooldown
            }
            if self.player_resource < ability.cost {
                self.low_res_timer = 1.0;
                return;
            }
        }
        if ability.cast_time > 0.0 {
            if self.cast_ability.is_none() {
                self.cast_ability = Some(ability_id);
                self.cast_elapsed = 0.0;
                self.cast_total = ability.cast_time;
                self.pending_begin = Some(ability_id); // tell the server now
            }
        } else {
            self.pending_ability = Some(ability_id);
            self.cooldowns.insert(ability_id, ability.cooldown);
            // Melee-type instants (Strike, Whirlwind, Shield Slam, Frost Nova)
            // play the swing animation for visible feedback.
            if matches!(ability.kind, proto::SpellKind::Cone | proto::SpellKind::Area) {
                self.attack_timer = ATTACK_LEN;
                self.attack_rewind = true;
                self.pending_reach = Some((ability.range, ability.half_angle));
            }
        }
    }

    /// Stats of one of our spells (`MELEE_SPELL_ID` = the built-in swing).
    fn spell(&self, id: u8) -> Option<proto::SpellStats> {
        if id == proto::MELEE_SPELL_ID {
            return Some(proto::basic_melee());
        }
        self.spells.get(&id).cloned()
    }

    fn slot_name(&self, i: usize) -> Option<&str> {
        self.action_bar[i].and_then(|id| self.spell_names.get(&id)).map(String::as_str)
    }

    /// A new spellbook from the server: resolve our spells, put the first
    /// five on the action bar, and refresh the spell window.
    fn apply_spellbook(
        &mut self,
        ui: &mut UserInterface,
        spec: proto::Specialization,
        book: Vec<(u8, proto::SpellDesign)>,
    ) {
        self.spells = book
            .iter()
            .filter_map(|(id, d)| proto::resolve(d, &spec).ok().map(|s| (*id, s)))
            .collect();
        self.spell_names = book.iter().map(|(id, d)| (*id, d.name.clone())).collect();
        // The action bar is the first five spells in spellbook order.
        self.action_bar = [None; HOTBAR_SLOTS];
        for (slot, (id, _)) in self.action_bar.iter_mut().zip(&book) {
            *slot = Some(*id);
        }
        if let Some(sc) = &mut self.spellcraft {
            sc.set_spellbook(ui, spec, book);
        }
        self.refresh_action_ui(ui);
    }

    /// Tick down client-side cooldowns.
    fn tick_cooldowns(&mut self, dt: f32) {
        for cd in self.cooldowns.values_mut() {
            if *cd > 0.0 {
                *cd = (*cd - dt).max(0.0);
            }
        }
    }

    /// Fire the spell bound to hotbar slot `i`, if any (called from its keybind).
    /// Welcomed by the server and still hearing from it. There is no offline
    /// mode: until this is true the game is blocked behind the connect overlay.
    /// Estimated server clock: the last replicated version's time plus local
    /// time since it arrived (diffs only come when something changes).
    fn server_now(&self) -> f64 {
        self.server_time + (self.driver_time - self.server_time_at) as f64
    }

    fn is_online(&self) -> bool {
        self.local_id.is_some() && self.net_connected
    }

    fn cast_slot(&mut self, i: usize) {
        if !self.is_online() {
            return;
        }
        if let Some(id) = self.action_bar.get(i).copied().flatten() {
            self.request_cast(id);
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
        // Player HP bar (bottom-centre above the action bar; placed each frame).
        self.player_hp_bar =
            TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 54.0)))
                .with_text("")
                .build(&mut ctx)
                .transmute();
        // Resource (mana/rage/energy) bar, under the HP bar (placed each frame).
        self.resource_bar =
            TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 76.0)))
                .with_text("")
                .build(&mut ctx)
                .transmute();
        // Progression line (level / XP / gold), under the status line.
        self.prog_bar =
            TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 54.0)))
                .with_text("")
                .build(&mut ctx)
                .transmute();
        // Quest tracker line, under the progression line.
        self.quest_bar =
            TextBuilder::new(WidgetBuilder::new().with_desired_position(Vector2::new(10.0, 76.0)))
                .with_text("")
                .build(&mut ctx)
                .transmute();
        // Centered death message (empty while alive).
        self.center_msg = TextBuilder::new(WidgetBuilder::new())
            .with_text("")
            .build(&mut ctx)
            .transmute();

        // The action bar fills from our spellbook when the server sends it.
        self.action_bar = [None; HOTBAR_SLOTS];

        // --- Action bar: 5 large buttons near the bottom-centre ---
        // The UI root is a Canvas (positions children by `desired_position`, not
        // alignment), so `update` repositions this to bottom-centre each frame
        // from the live screen size.
        let mut bar = WidgetBuilder::new();
        for i in 0..HOTBAR_SLOTS {
            let label = TextBuilder::new(
                WidgetBuilder::new()
                    .with_horizontal_alignment(HorizontalAlignment::Center)
                    .with_vertical_alignment(VerticalAlignment::Center),
            )
            .with_text(&slot_label(self.keybinds.0[i], None))
            .build(&mut ctx);
            let btn = ButtonBuilder::new(
                WidgetBuilder::new()
                    .with_width(72.0)
                    .with_height(64.0)
                    .with_margin(Thickness::uniform(3.0)),
            )
            .with_content(label)
            .build(&mut ctx);
            self.bar_labels[i] = label.transmute();
            self.bar_buttons[i] = btn.transmute();
            bar = bar.with_child(btn);
        }
        self.bar_panel = StackPanelBuilder::new(bar)
            .with_orientation(Orientation::Horizontal)
            .build(&mut ctx)
            .transmute();

        // --- Keybind window (toggled with Esc), starts hidden ---
        let mut binds = WidgetBuilder::new();
        for i in 0..HOTBAR_SLOTS {
            let row_label = TextBuilder::new(
                WidgetBuilder::new()
                    .with_margin(Thickness::uniform(4.0))
                    .with_vertical_alignment(VerticalAlignment::Center),
            )
            .with_text(&format!("Slot {}", i + 1))
            .build(&mut ctx);
            let key_text = TextBuilder::new(
                WidgetBuilder::new().with_horizontal_alignment(HorizontalAlignment::Center),
            )
            .with_text(&key_label(self.keybinds.0[i]))
            .build(&mut ctx);
            let rbtn = ButtonBuilder::new(
                WidgetBuilder::new()
                    .with_width(70.0)
                    .with_height(26.0)
                    .with_margin(Thickness::uniform(2.0)),
            )
            .with_content(key_text)
            .build(&mut ctx);
            self.rebind_labels[i] = key_text.transmute();
            self.rebind_buttons[i] = rbtn.transmute();
            let row = StackPanelBuilder::new(
                WidgetBuilder::new().with_child(row_label).with_child(rbtn),
            )
            .with_orientation(Orientation::Horizontal)
            .build(&mut ctx);
            binds = binds.with_child(row);
        }
        let binds_body = StackPanelBuilder::new(binds).build(&mut ctx).transmute();
        // Sticky Close footer at the bottom (thumb-reachable), no title-bar
        // buttons — same as the spell window.
        let (binds_content, keybind_close) =
            crate::spellcraft_ui::menu_with_footer(&mut ctx, binds_body, None);
        self.keybind_close = keybind_close;
        self.keybind_win = WindowBuilder::new(
            WidgetBuilder::new()
                .with_width(220.0)
                .with_height(240.0)
                .with_desired_position(Vector2::new(400.0, 200.0))
                .with_visibility(false),
        )
        .with_title(WindowTitle::text("Keybindings — click a key to rebind"))
        .can_close(false)
        .can_minimize(false)
        .can_maximize(false)
        .open(true)
        .with_content(binds_content)
        .build(&mut ctx)
        .transmute();

        // --- Touch controls (joystick, look-drag, Jump/Attack/Spells/Menu) ---
        self.touch.build(&mut ctx);

        // --- Connection blocker (built last so it draws over everything) ---
        let conn_text = TextBuilder::new(WidgetBuilder::new())
            .with_horizontal_text_alignment(HorizontalAlignment::Center)
            .with_vertical_text_alignment(VerticalAlignment::Center)
            .with_font_size(36.0f32.into())
            .with_text("Connecting…")
            .build(&mut ctx);
        self.conn_text = conn_text.transmute();
        self.conn_overlay = fyrox::gui::border::BorderBuilder::new(
            WidgetBuilder::new()
                .with_background(Brush::Solid(Color::from_rgba(10, 10, 14, 235)).into())
                .with_child(conn_text),
        )
        .build(&mut ctx)
        .transmute();

        // `.open(true)` forces the windows visible at build time, so hide them
        // now (the `ctx` borrow of `ui` has ended). They toggle via B / Esc.
        let spellcraft = crate::spellcraft_ui::SpellcraftUi::build(ui);
        ui.send(spellcraft.window, WidgetMessage::Visibility(false));
        self.spellcraft = Some(spellcraft);
        ui.send(self.keybind_win, WidgetMessage::Visibility(false));
        // Phones get touch controls from the start; desktop can opt in with
        // BEVYMMO_TOUCH=1 (they also appear on the first touch anywhere).
        if cfg!(target_os = "android") || std::env::var("BEVYMMO_TOUCH").is_ok() {
            self.touch.enabled = true;
            self.touch.set_visible(ui, true);
        }
    }

    /// Refresh the action-bar slot labels and keybind-menu key labels from the
    /// current `action_bar` / `keybinds` state.
    /// Apply a key press/release — shared by real window input and the e2e
    /// driver's injected keys, so tests exercise the exact same path.
    fn handle_key(&mut self, code: KeyCode, pressed: bool, ui: &mut UserInterface) {
        // Not connected = not playing (releases still go through so keys can't
        // stick down across a reconnect).
        if pressed && !self.is_online() {
            return;
        }
        // Rebinding capture: while the keybind menu is waiting for a key,
        // the next press rebinds that slot (Escape cancels). Consumes the
        // event so the key doesn't also move/cast.
        if pressed {
            if let Some(slot) = self.rebinding {
                if code != KeyCode::Escape {
                    self.keybinds.0[slot] = code;
                }
                self.rebinding = None;
                self.refresh_action_ui(ui);
                return;
            }
        }

        // Hotbar: fire the spell in the slot whose keybind was pressed.
        if pressed {
            for i in 0..HOTBAR_SLOTS {
                if code == self.keybinds.0[i] {
                    self.cast_slot(i);
                }
            }
        }

        match code {
            KeyCode::KeyW => self.input.fwd = pressed,
            KeyCode::KeyS => self.input.back = pressed,
            KeyCode::KeyA => self.input.left = pressed,
            KeyCode::KeyD => self.input.right = pressed,
            // Basic melee is a normal (instant, cone) spell: swing animation,
            // hit-area wedge and a `ReleaseCast`, like any other.
            KeyCode::KeyR if pressed => self.request_cast(proto::MELEE_SPELL_ID),
            KeyCode::Space if pressed => self.jump_queued = true,
            // B toggles the spellbook; Esc toggles the keybind menu.
            // Opening either frees the mouse cursor.
            KeyCode::KeyB if pressed => {
                self.spellbook_open = !self.spellbook_open;
                if self.spellbook_open {
                    self.cursor_locked = false;
                }
                if let Some(sc) = &self.spellcraft {
                    ui.send(sc.window, WidgetMessage::Visibility(self.spellbook_open));
                    if self.spellbook_open {
                        sc.bring_to_front(ui);
                    }
                }
            }
            KeyCode::Escape if pressed => {
                self.cursor_locked = false;
                self.keybind_open = !self.keybind_open;
                if !self.keybind_open {
                    self.rebinding = None;
                }
                let (win, vis) = (self.keybind_win, self.keybind_open);
                ui.send(win, WidgetMessage::Visibility(vis));
                if vis {
                    ui.send(win, WidgetMessage::Topmost);
                }
            }
            _ => {}
        }
    }

    /// Answer queued e2e-driver commands (see `driver.rs`). Runs at the top of
    /// `update`, so injected input takes effect this frame.
    fn handle_driver(&mut self, context: &mut PluginContext) {
        let Some(driver) = &self.driver else { return };
        for req in driver.drain() {
            let parts: Vec<&str> = req.line.split_whitespace().collect();
            let reply = match parts.as_slice() {
                ["state"] => self.driver_state(context),
                ["key", name, dir @ ("down" | "up")] => match driver::parse_key(name) {
                    Some(code) => {
                        self.handle_key(code, *dir == "down", context.user_interfaces.first_mut());
                        "{\"ok\":true}".into()
                    }
                    None => driver::error(&format!("unknown key {name}")),
                },
                ["tab", n] => match (n.parse::<usize>(), &mut self.spellcraft) {
                    (Ok(n), Some(sc)) => {
                        sc.set_tab(context.user_interfaces.first_mut(), n);
                        "{\"ok\":true}".into()
                    }
                    _ => driver::error("tab expects 0|1|2"),
                },
                ["look", yaw, pitch] => match (yaw.parse::<f32>(), pitch.parse::<f32>()) {
                    (Ok(y), Ok(p)) => {
                        self.cam_yaw = y;
                        self.cam_pitch = p.clamp(-0.6, 1.2);
                        "{\"ok\":true}".into()
                    }
                    _ => driver::error("look expects <yaw> <pitch>"),
                },
                ["quit"] => {
                    let _ = req.reply.send("{\"ok\":true}".into());
                    std::process::exit(0);
                }
                _ => driver::error(&format!("unknown command: {}", req.line)),
            };
            let _ = req.reply.send(reply);
        }
    }

    /// JSON snapshot of everything an e2e test asserts on.
    fn driver_state(&self, context: &PluginContext) -> String {
        let pos = [self.char_x, self.char_y, self.char_z];
        // Floor beneath the character by the same rule movement uses.
        let ground = context
            .scenes
            .try_get(self.scene)
            .ok()
            .map(|scene| map_ground(scene, self.char_x, self.char_z, self.char_y + STEP_UP));
        let server_pos = self.local_snap_pos.map(|p| [p.x, p.y, p.z]);
        let (clip, sheathed) = self.local_actor.as_ref().map_or(("", None), |a| a.debug_state());
        format!(
            concat!(
                "{{\"ok\":true,\"frame\":{},\"time\":{:.3},",
                "\"map_loaded\":{},\"collider_ready\":{},\"spawned\":{},",
                "\"pos\":{},\"ground\":{},\"server_pos\":{},",
                "\"connected\":{},\"local_id\":{},\"hp\":{},\"hp_max\":{},\"dead\":{},",
                "\"cam_yaw\":{:.4},\"cam_pitch\":{:.4},",
                "\"remotes\":{},\"enemies\":{},\"clip\":{:?},\"sheathed\":{}}}"
            ),
            self.driver_frame,
            self.driver_time,
            self.map.is_some(),
            self.did_build_collider,
            self.did_spawn_drop,
            driver::vec3(Some(pos)),
            ground.map_or("null".into(), |g| format!("{g:.4}")),
            driver::vec3(server_pos),
            self.net.is_some(),
            self.local_id.map_or("null".into(), |id| id.to_string()),
            self.player_health,
            self.player_max,
            self.dead,
            self.cam_yaw,
            self.cam_pitch,
            self.remotes.len(),
            self.server_enemies.len(),
            clip,
            sheathed.map_or("null".into(), |b| b.to_string()),
        )
    }

    fn refresh_action_ui(&self, ui: &mut UserInterface) {
        for i in 0..HOTBAR_SLOTS {
            let key = self.keybinds.0[i];
            ui.send(
                self.bar_labels[i],
                TextMessage::Text(slot_label(key, self.slot_name(i))),
            );
            ui.send(self.rebind_labels[i], TextMessage::Text(key_label(key)));
        }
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

        // Opt-in e2e automation port (see driver.rs).
        if let Ok(addr) = std::env::var("BEVYMMO_DRIVER") {
            match driver::start(&addr) {
                Ok(d) => {
                    self.driver = Some(d);
                    fyrox::core::log::Log::info(format!("[driver] listening on {addr}"));
                }
                Err(e) => fyrox::core::log::Log::err(format!("[driver] bind failed: {e}")),
            }
        }

        // Networking: connect if a server address is configured, else offline.
        self.server_addr = server_address();
        if let Some(addr) = self.server_addr.clone() {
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
                    let _ = gc
                        .window
                        .set_cursor_grab(fyrox::window::CursorGrabMode::None);
                    gc.window.set_cursor_visible(true);
                }
                self.lock_applied = self.cursor_locked;
            }
            if self.cursor_locked {
                let size = gc.window.inner_size();
                let _ = gc
                    .window
                    .set_cursor_position(fyrox::dpi::PhysicalPosition::new(
                        size.width / 2,
                        size.height / 2,
                    ));
            }
        }
        let dt = context.dt;
        self.driver_frame += 1;
        self.driver_time += dt;
        self.handle_driver(context);
        self.tick_cooldowns(dt);
        // UI screen size (auto-tracks the window) — used to project world→screen.
        let screen_size = context.user_interfaces.first().screen_size();
        let mut bar_updates: Vec<(proto::PlayerId, Option<Vector2<f32>>, (i32, i32))> = Vec::new();
        // (enemy id, screen pos, (cur,max) HP, kind name) for enemy HP bars.
        let mut enemy_bar_updates: Vec<(u32, Option<Vector2<f32>>, (i32, i32), &'static str)> =
            Vec::new();
        // Floating combat numbers spawned this frame: (screen pos, text, color).
        let mut float_spawns: Vec<(Vector2<f32>, String, Color)> = Vec::new();
        // Damage dealt to each enemy since its last snapshot (id → amount).
        let mut enemy_damage: HashMap<u32, i32> = HashMap::new();
        let mut player_damage: i32 = 0;
        // Server-reported combat events this frame: (target player, amount, heal?).
        let mut combat_events: Vec<(proto::PlayerId, i32, bool)> = Vec::new();
        let Ok(scene) = context.scenes.try_get_mut(self.scene) else {
            return Ok(());
        };

        // One-time drop-in spawn: on the first frame the map exists (world
        // transforms now current), place the player above the map's centre and
        // let gravity settle them onto the first surface below. For a fully
        // enclosed map they land on the roof — acceptable for now.
        // Build the map's trimesh collider once its meshes have streamed in.
        // Deferred from `build_scene` (data isn't ready there → empty collider →
        // raycasts miss → the player floats on the old terrain fallback).
        if !self.did_build_collider && self.map.is_some() {
            let handles: Vec<_> = scene.graph.traverse_handle_iter(self.map).collect();
            let mut meshes: Vec<GeometrySource> = Vec::new();
            let mut all_loaded = true;
            for h in &handles {
                if let Some(mesh) = scene.graph[*h].cast::<Mesh>() {
                    meshes.push(GeometrySource(*h));
                    if mesh.surfaces().iter().any(|s| !s.data().is_ok()) {
                        all_loaded = false;
                    }
                }
            }
            if !meshes.is_empty() && all_loaded {
                // Fyrox bakes each mesh's global transform (incl. MAP_SCALE) into
                // the collider, so it matches the render mesh and the server.
                let body = RigidBodyBuilder::new(BaseBuilder::new())
                    .with_body_type(RigidBodyType::Static)
                    .build(&mut scene.graph);
                let collider = ColliderBuilder::new(BaseBuilder::new())
                    .with_shape(ColliderShape::Trimesh(TrimeshShape { sources: meshes }))
                    .build(&mut scene.graph);
                scene.graph.link_nodes(collider, body);
                // Surfaces have streamed in now, so bind the Meshy albedo (the
                // glTF import left them flat grey — see `build_scene`).
                if let Some(mat) = self.map_material.clone() {
                    let mut bound = 0;
                    for h in &handles {
                        if let Some(mesh) = scene.graph[*h].cast_mut::<Mesh>() {
                            for surface in mesh.surfaces_mut() {
                                surface.set_material(mat.clone());
                                bound += 1;
                            }
                        }
                    }
                    fyrox::core::log::Log::info(format!(
                        "[map] bound albedo to {bound} surface(s)"
                    ));
                }
                self.did_build_collider = true;
                fyrox::core::log::Log::info("[map] collider built (meshes loaded)");
            }
        }

        // Once the collider exists, place the player at the chosen spawn inside
        // the structure. The per-frame ground snap below seats them exactly on
        // the floor from here.
        if self.did_build_collider && !self.did_spawn_drop {
            self.char_x = proto::SPAWN_X;
            self.char_z = proto::SPAWN_Z;
            self.char_y = 5.0; // drop from just above; the ground snap seats it
            self.vy = 0.0;
            self.did_spawn_drop = true;
        }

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
        // Virtual joystick (x = strafe right, y = forward).
        dir += forward * self.touch.stick.y + right * self.touch.stick.x;
        // No control while dead (waiting to respawn).
        if self.dead || !self.is_online() {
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
            // Slows/stuns from our own statuses, so prediction matches the
            // server's movement (same shared multiplier).
            let speed_mult =
                proto::snapshot_move_mult(&self.player_statuses);
            let step = move_world * MOVE_SPEED * speed_mult * dt;
            let step_len = (step.x * step.x + step.z * step.z).sqrt();
            // Wall stop: cast a ray forward at torso height against the map
            // collider and clamp the step so the character halts a radius short
            // of any wall/pillar (mirrors the server's controller, keeping
            // prediction in step). Because the character centre stays out of the
            // wall footprint, the straight-down ground ray beside it hits the
            // floor rather than the wall top — so we no longer get snapped up.
            let t = if step_len > 1e-5 {
                const TORSO: f32 = 0.8;
                let dir = Vector3::new(step.x / step_len, 0.0, step.z / step_len);
                let mut hits = Vec::new();
                scene.graph.physics.cast_ray(
                    RayCastOptions {
                        ray_origin: Point3::new(self.char_x, self.char_y + TORSO, self.char_z),
                        ray_direction: dir,
                        max_len: step_len + obstacles::PLAYER_RADIUS,
                        groups: Default::default(),
                        sort_results: true,
                    },
                    &mut hits,
                );
                let allowed = hits
                    .first()
                    .map(|i| (i.toi - obstacles::PLAYER_RADIUS).max(0.0))
                    .unwrap_or(step_len);
                (allowed / step_len).min(1.0)
            } else {
                0.0
            };
            self.char_x += step.x * t;
            self.char_z += step.z * t;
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

        // Vertical: jump + gravity. The floor is the first surface below the
        // character (from a little above the feet, so steps are climbed but
        // ceilings/higher geometry never snap us up).
        let ground = map_ground(scene, self.char_x, self.char_z, self.char_y + STEP_UP);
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
            // Face where the camera looks (model front is +Z), so the body
            // always points at the crosshair — strafing keeps facing forward.
            let facing = Vector3::new(-sy, 0.0, -cy);
            t.set_rotation(UnitQuaternion::face_towards(&facing, &Vector3::y()));
        }
        // The hit-area wedge rides along with the character, turning with it.
        if self.reach_node.is_some() {
            let t = scene.graph[self.reach_node].local_transform_mut();
            t.set_position(Vector3::new(self.char_x, y + 0.12, self.char_z));
            t.set_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), (-sy).atan2(-cy)));
        }
        // Orbit camera: yaw/pitch (mouse-look) around the character, anchored to
        // ground height so jumps read and the camera doesn't bob.
        if self.camera.is_some() {
            let center = Vector3::new(self.char_x, ground + CAM_HEIGHT, self.char_z);
            let (sp, cp) = self.cam_pitch.sin_cos();
            let dir = Vector3::new(sy * cp, sp, cy * cp); // unit: character → camera
            // Camera collision: cast from the look-at point out toward the camera
            // and pull the boom in if a wall is in the way, so we never see
            // through geometry. Keep a minimum distance and a skin off the wall.
            const CAM_MIN: f32 = 1.0;
            const CAM_SKIN: f32 = 0.3;
            let mut dist = CAM_DISTANCE;
            let mut hits = Vec::new();
            scene.graph.physics.cast_ray(
                RayCastOptions {
                    ray_origin: Point3::new(center.x, center.y, center.z),
                    ray_direction: dir,
                    max_len: CAM_DISTANCE,
                    groups: Default::default(),
                    sort_results: true,
                },
                &mut hits,
            );
            if let Some(hit) = hits.first() {
                dist = (hit.toi - CAM_SKIN).clamp(CAM_MIN, CAM_DISTANCE);
            }
            let cam_pos = center + dir * dist;
            let t = scene.graph[self.camera].local_transform_mut();
            t.set_position(cam_pos);
            t.set_rotation(UnitQuaternion::face_towards(
                &(center - cam_pos),
                &Vector3::y(),
            ));
        }

        // Spell cast progression: channel the cast time, then trigger release.
        if self.release_timer > 0.0 {
            self.release_timer -= dt;
        }
        let mut casting = false;
        if let Some(ability_id) = self.cast_ability {
            self.cast_elapsed += dt;
            if self.cast_elapsed >= self.cast_total {
                self.cast_ability = None;
                self.pending_ability = Some(ability_id); // fire at the end of the cast
                // Start the cooldown when the cast actually fires (matches the
                // server, which begins the cooldown on accept).
                let cd = self.spell(ability_id).map_or(0.0, |a| a.cooldown);
                self.cooldowns.insert(ability_id, cd);
                self.release_timer = CAST_RELEASE_LEN;
            } else {
                casting = true;
            }
        }
        let releasing = self.release_timer > 0.0;

        // Drive animation, priority: cast > release > attack > death/air/run > idle.
        if self.attack_timer > 0.0 {
            self.attack_timer -= dt;
        }
        let attacking = self.attack_timer > 0.0;
        if let Some(actor) = &mut self.local_actor {
            if self.attack_rewind {
                actor.trigger(actors::ATTACK, ATTACK_LEN);
            }
            let clip = if self.dead {
                actors::DEATH
            } else if casting {
                actors::CAST
            } else if releasing {
                actors::RELEASE
            } else if attacking {
                actors::ATTACK
            } else if !grounded {
                actors::JUMP
            } else if moving {
                actors::RUN
            } else {
                actors::IDLE
            };
            // Spells are cast empty-handed: sheathe the weapon while channeling
            // or releasing, draw it again otherwise.
            actor.set_sheathed(scene, casting || releasing);
            actor.animate(scene, dt, clip);
        }
        self.attack_rewind = false;

        // Combat (enemies, damage, health, death) is entirely server-authoritative
        // now — it arrives via snapshots below. All we own locally is the hit
        // flash fade; the flash itself is triggered when our snapshot HP drops.
        if self.damage_flash > 0.0 {
            self.damage_flash = (self.damage_flash - dt * 2.5).max(0.0);
        }
        // Hit-area wedge: fade out (remove) after its display time.
        if self.reach_node.is_some() {
            self.reach_timer -= dt;
            if self.reach_timer <= 0.0 {
                scene.graph.remove_node(self.reach_node);
                self.reach_node = Handle::NONE;
            }
        }

        // --- Networking (opt-in): stream input up, apply snapshots down ---
        if self.net.is_some() {
            // Actions go out the frame they happen: BeginCast, then ReleaseCast
            // with the world point under the crosshair at release — cast the eye
            // ray along the camera's forward against the real map collider (a
            // far point straight ahead if it hits nothing).
            if let Some(spell_id) = self.pending_begin.take() {
                if let Some(link) = &self.net {
                    let _ = link.to_net.send(proto::ClientMessage::BeginCast { spell_id });
                }
            }
            if let Some(spell_id) = self.pending_ability.take() {
                let aim = {
                    let (sp, cp) = self.cam_pitch.sin_cos();
                    let fwd = Vector3::new(-sy * cp, -sp, -cy * cp);
                    let eye = Point3::new(self.char_x, ground + CAM_HEIGHT, self.char_z);
                    let mut hits = Vec::new();
                    scene.graph.physics.cast_ray(
                        RayCastOptions {
                            ray_origin: eye,
                            ray_direction: fwd,
                            max_len: 100.0,
                            groups: Default::default(),
                            sort_results: true,
                        },
                        &mut hits,
                    );
                    let tgt = hits
                        .first()
                        .map(|h| h.position.coords)
                        .unwrap_or_else(|| eye.coords + fwd * 100.0);
                    proto::Vec3::new(tgt.x, tgt.y, tgt.z)
                };
                if let Some(link) = &self.net {
                    let _ = link.to_net.send(proto::ClientMessage::ReleaseCast { spell_id, aim });
                }
                // Show the hit area of a melee/area release, aimed exactly as
                // the server resolves it (toward the aim point).
                if let Some((range, half)) = self.pending_reach.take() {
                    if self.reach_node.is_some() {
                        scene.graph.remove_node(self.reach_node);
                    }
                    let yaw = (aim.x - self.char_x).atan2(aim.z - self.char_z);
                    let at = Vector3::new(self.char_x, self.char_y + 0.12, self.char_z);
                    self.reach_node = spawn_reach_wedge(scene, at, yaw, range, half);
                    self.reach_timer = REACH_SHOW_SECS;
                }
            }

            // Movement streams at CLIENT_INPUT_HZ (unreliable, latest wins):
            // our world-space direction, so the server reproduces exactly the
            // movement we predicted. Frozen while dead.
            self.input_accum += dt;
            let interval = 1.0 / proto::CLIENT_INPUT_HZ as f32;
            if self.input_accum >= interval {
                self.input_accum = 0.0;
                let mv = if self.dead {
                    proto::Vec2::ZERO
                } else {
                    proto::Vec2::new(move_world.x, move_world.z)
                };
                self.input_seq += 1;
                let cmd = proto::InputCommand { seq: self.input_seq, move_dir: mv };
                if let Some(link) = &self.net {
                    let _ = link.to_net.send(proto::ClientMessage::Input(cmd));
                }
            }

            let messages: Vec<net::Incoming> = self
                .net
                .as_ref()
                .map(|link| link.from_net.lock().unwrap().try_iter().collect())
                .unwrap_or_default();
            for msg in messages {
                match msg {
                    net::Incoming::Connected(up) => {
                        self.net_connected = up;
                        if !up {
                            // A reconnect is a fresh join (new player id); the
                            // first replicated state snaps our position again.
                            self.local_id = None;
                            self.local_snap_pos = None;
                        }
                    }
                    net::Incoming::Msg(proto::ServerMessage::Welcome { your_id }) => {
                        self.local_id = Some(your_id);
                        fyrox::core::log::Log::info(format!("[net] welcomed as player {your_id}"));
                    }
                    net::Incoming::State { state, server_time } => {
                        self.server_time = server_time;
                        self.server_time_at = self.driver_time;
                        let proto::WorldState {
                            players,
                            enemies,
                            projectiles,
                            loot,
                        } = state;
                        for snap in players {
                            let pos =
                                Vector3::new(snap.position.x, snap.position.y, snap.position.z);
                            if Some(snap.id) == self.local_id {
                                // Our own avatar: authoritative health/death (we
                                // keep predicting position for responsiveness).
                                self.player_max = snap.health.max;
                                self.player_resource = snap.resource;
                                self.player_resource_max = snap.class.resource_max();
                                self.player_resource_name = match snap.class.resource_kind() {
                                    proto::ResourceKind::Mana => "Mana",
                                    proto::ResourceKind::Rage => "Rage",
                                    proto::ResourceKind::Energy => "Energy",
                                };
                                if snap.health.current < self.player_health {
                                    self.damage_flash = 1.0; // took a hit
                                    player_damage += self.player_health - snap.health.current;
                                }
                                self.player_health = snap.health.current;
                                let now_dead = snap.health.current <= 0;
                                // Snap prediction to the authoritative position on
                                // the FIRST fix (server spawns us near town, not at
                                // our local origin), on respawn, and whenever our
                                // prediction has diverged a lot from the server —
                                // e.g. a server-side Blink/Charge teleport, which
                                // local prediction wouldn't otherwise follow.
                                let first = self.local_snap_pos.is_none();
                                let dx = pos.x - self.char_x;
                                let dz = pos.z - self.char_z;
                                let diverged = (dx * dx + dz * dz).sqrt() > 3.0;
                                if first || (self.dead && !now_dead) || diverged {
                                    self.char_x = pos.x;
                                    self.char_y = pos.y;
                                    self.char_z = pos.z;
                                    self.vy = 0.0;
                                }
                                // Progression: floating feedback on gain (skip
                                // the first fix, which just seeds our values).
                                if !first {
                                    if snap.level > self.player_level {
                                        float_spawns.push((
                                            Vector2::new(
                                                screen_size.x * 0.5 - 44.0,
                                                screen_size.y * 0.44,
                                            ),
                                            "Level Up!".to_string(),
                                            Color::opaque(120, 200, 255),
                                        ));
                                    } else if snap.xp > self.player_xp {
                                        float_spawns.push((
                                            Vector2::new(
                                                screen_size.x * 0.5 - 20.0,
                                                screen_size.y * 0.62,
                                            ),
                                            format!("+{} XP", snap.xp - self.player_xp),
                                            Color::opaque(120, 230, 120),
                                        ));
                                    }
                                }
                                self.player_xp = snap.xp;
                                self.player_level = snap.level;
                                self.player_gold = snap.gold;
                                self.player_quest = Some(snap.quest);
                                self.player_statuses = snap.statuses.clone();
                                self.dead = now_dead;
                                self.local_snap_pos = Some(pos);
                                continue; // never puppet our own body's position
                            }
                            self.remote_health
                                .insert(snap.id, (snap.health.current, snap.health.max));
                            self.remote_statuses.insert(snap.id, snap.statuses.clone());
                            // Models are rooted at the feet; snapshots carry the
                            // body centre (floor + PLAYER_FEET_OFFSET).
                            let feet = pos - Vector3::new(0.0, terrain::PLAYER_FEET_OFFSET, 0.0);
                            if let Some(actor) = self.remotes.get_mut(&snap.id) {
                                // Store the target; the per-frame follow moves the node.
                                actor.target = feet;
                            } else {
                                // Clients send yaw 0 (world-space move_dir), so
                                // remotes face their motion instead (yaw None).
                                let mut actor = match self.models.for_class(snap.class) {
                                    Some(m) => {
                                        let mut a = Actor::spawn(scene, m, feet, 0.0, 1.0);
                                        if let Some(w) = self.models.weapon_for_class(snap.class) {
                                            a.attach_weapon(scene, w);
                                        }
                                        a
                                    }
                                    None => Actor::from_node(
                                        spawn_box(scene, pos, Vector3::new(0.8, 1.8, 0.8), 0.0),
                                        feet,
                                    ),
                                };
                                actor.target_yaw = None;
                                self.remotes.insert(snap.id, actor);
                                fyrox::core::log::Log::info(format!(
                                    "[net] spawned avatar for player {}",
                                    snap.id
                                ));
                            }
                        }

                        // Enemies (server-authoritative): spawn/update/remove
                        // their body nodes, sized + coloured by kind; scale up
                        // while winding up a strike.
                        let base = Vector3::new(0.8, 1.8, 0.8);
                        let mut live_enemies = std::collections::HashSet::new();
                        for en in &enemies {
                            live_enemies.insert(en.id);
                            self.enemy_kind.insert(en.id, en.kind);
                            // Damage dealt = drop in HP vs the last snapshot.
                            let mut was_hit = false;
                            if let Some(&(old_cur, _)) = self.enemy_health.get(&en.id) {
                                if en.health.current < old_cur {
                                    was_hit = true;
                                    *enemy_damage.entry(en.id).or_insert(0) +=
                                        old_cur - en.health.current;
                                }
                            }
                            self.enemy_health
                                .insert(en.id, (en.health.current, en.health.max));
                            self.enemy_statuses.insert(en.id, en.statuses.clone());
                            let pos = Vector3::new(en.position.x, en.position.y, en.position.z);
                            let ks = en.kind.scale();
                            // Models are rooted at the feet; the server seats
                            // enemies at floor + PLAYER_FEET_OFFSET.
                            let feet = pos - Vector3::new(0.0, terrain::PLAYER_FEET_OFFSET, 0.0);
                            let models = &self.models;
                            let actor = self.server_enemies.entry(en.id).or_insert_with(|| {
                                match models.for_enemy(en.kind) {
                                    Some((m, base_scale)) => {
                                        Actor::spawn(scene, m, feet, en.yaw, base_scale * ks)
                                    }
                                    None => Actor::from_node(
                                        spawn_colored_box(scene, pos, base * ks, en.yaw, en.kind.color()),
                                        feet,
                                    ),
                                }
                            });
                            actor.target = feet;
                            actor.target_yaw = Some(en.yaw);
                            // Telegraph: swing on wind-up (melee or boss slam);
                            // flinch when hit while not mid-swing.
                            if en.winding_up && !actor.one_shot_active() {
                                actor.trigger(actors::ATTACK, 1.0);
                            } else if was_hit && !actor.one_shot_active() {
                                actor.trigger(actors::HIT, 0.33);
                            }
                        }
                        // Drop enemies the server no longer reports (killed/despawned).
                        self.server_enemies.retain(|id, actor| {
                            if live_enemies.contains(id) {
                                true
                            } else {
                                scene.graph.remove_node(actor.root);
                                false
                            }
                        });
                        self.enemy_health.retain(|id, _| live_enemies.contains(id));
                        self.enemy_kind.retain(|id, _| live_enemies.contains(id));
                        self.enemy_statuses.retain(|id, _| live_enemies.contains(id));

                        // Loot drops: spawn/update/remove, coloured by kind.
                        let mut live_loot = std::collections::HashSet::new();
                        for l in &loot {
                            live_loot.insert(l.id);
                            // Drops sit on the floor (snapshot = body centre height).
                            let pos = Vector3::new(
                                l.position.x,
                                l.position.y - terrain::PLAYER_FEET_OFFSET,
                                l.position.z,
                            );
                            let (model, size, color) = match l.kind {
                                proto::LootKind::Coins(_) => {
                                    (&self.models.coins, Vector3::new(0.35, 0.35, 0.35), (235, 195, 70))
                                }
                                proto::LootKind::Potion(_) => {
                                    (&self.models.potion, Vector3::new(0.35, 0.5, 0.35), (220, 80, 95))
                                }
                            };
                            // Drops never move, so they're only placed on spawn.
                            self.loot_nodes.entry(l.id).or_insert_with(|| match model {
                                Some(m) => Actor::spawn(scene, m, pos, 0.0, 3.0).root,
                                None => spawn_colored_box(
                                    scene,
                                    pos + Vector3::new(0.0, size.y * 0.5, 0.0),
                                    size,
                                    0.0,
                                    color,
                                ),
                            });
                        }
                        self.loot_nodes.retain(|id, node| {
                            if live_loot.contains(id) {
                                true
                            } else {
                                scene.graph.remove_node(*node);
                                false
                            }
                        });

                        // Projectiles are transient: update/spawn present ones,
                        // then remove any handle no longer in the snapshot.
                        let mut live = std::collections::HashSet::new();
                        for proj in &projectiles {
                            live.insert(proj.id);
                            let p = proj.position_at(server_time);
                            let pos = Vector3::new(p.x, p.y, p.z);
                            if !self.projectiles.contains_key(&proj.id) {
                                // Colour the projectile by its power type so a
                                // fireball / frostbolt / bleeding arrow read apart.
                                let color = proj.power.color();
                                let h = spawn_colored_box(
                                    scene,
                                    pos,
                                    Vector3::new(0.5, 0.5, 0.5),
                                    0.0,
                                    color,
                                );
                                self.projectiles.insert(proj.id, (h, *proj));
                            }
                        }
                        self.projectiles.retain(|id, (h, _)| {
                            if live.contains(id) {
                                true
                            } else {
                                scene.graph.remove_node(*h);
                                false
                            }
                        });
                    }
                    net::Incoming::Msg(proto::ServerMessage::PlayerLeft { id }) => {
                        if let Some(actor) = self.remotes.remove(&id) {
                            scene.graph.remove_node(actor.root);
                        }
                        self.remote_health.remove(&id);
                        self.remote_statuses.remove(&id);
                        if let Some(bar) = self.remote_status_bars.remove(&id) {
                            bar.remove(context.user_interfaces.first_mut());
                        }
                    }
                    net::Incoming::Msg(proto::ServerMessage::CombatEvent {
                        target,
                        amount,
                        healing,
                        ..
                    }) => {
                        if amount > 0 {
                            combat_events.push((target, amount, healing));
                        }
                    }
                    net::Incoming::Msg(proto::ServerMessage::Spellbook { specialization, spells }) => {
                        self.apply_spellbook(context.user_interfaces.first_mut(), specialization, spells);
                    }
                    net::Incoming::Msg(proto::ServerMessage::SpellRejected { reason }) => {
                        if let Some(sc) = &self.spellcraft {
                            sc.show_error(context.user_interfaces.first_mut(), &reason);
                        }
                    }
                    net::Incoming::Msg(proto::ServerMessage::Announcement { text }) => {
                        fyrox::core::log::Log::info(format!("[server] {text}"));
                        self.announcement = Some((text, 6.0));
                    }
                    _ => {}
                }
            }

            // Projectiles fly in straight lines and are replicated once (origin,
            // velocity, spawn time): place them from the estimated server clock.
            let now = self.server_now();
            for (h, proj) in self.projectiles.values() {
                let p = proj.position_at(now);
                scene.graph[*h].local_transform_mut().set_position(Vector3::new(p.x, p.y, p.z));
            }

            // Smoothly follow each avatar's latest snapshot (server ticks at
            // 20Hz; this removes the teleport-between-ticks jitter) and pick
            // its clip from the measured motion.
            for (pid, actor) in self.remotes.iter_mut() {
                actor.follow(scene, dt);
                let dead = self.remote_health.get(pid).is_some_and(|&(cur, _)| cur <= 0);
                let clip = if dead { actors::DEATH } else { actor.locomotion(false) };
                actor.animate(scene, dt, clip);
            }
            for (eid, actor) in self.server_enemies.iter_mut() {
                actor.follow(scene, dt);
                let fast = self.enemy_kind.get(eid) == Some(&proto::EnemyKind::Runner);
                let clip = actor.locomotion(fast);
                actor.animate(scene, dt, clip);
            }

            // Project each remote avatar's head to screen for its HP bar.
            for (&pid, actor) in &self.remotes {
                let head = scene.graph[actor.root].global_position() + Vector3::new(0.0, 2.3, 0.0);
                let sp = scene.graph[self.camera]
                    .cast::<Camera>()
                    .and_then(|cam| cam.project(head, screen_size));
                let hp = self.remote_health.get(&pid).copied().unwrap_or((0, 0));
                bar_updates.push((pid, sp, hp));
            }

            // Project each enemy's head to screen for its HP bar, and spawn a
            // floating damage number there if it was just hit.
            for (&eid, actor) in &self.server_enemies {
                // Just above the body top (bodies scale with kind — bosses are big).
                let ks = self.enemy_kind.get(&eid).map_or(1.0, |k| k.scale());
                let head = scene.graph[actor.root].global_position() + Vector3::new(0.0, 0.5 + 1.8 * ks, 0.0);
                let sp = scene.graph[self.camera]
                    .cast::<Camera>()
                    .and_then(|cam| cam.project(head, screen_size));
                let hp = self.enemy_health.get(&eid).copied().unwrap_or((0, 0));
                let name = self
                    .enemy_kind
                    .get(&eid)
                    .map(|k| k.name())
                    .unwrap_or("Enemy");
                enemy_bar_updates.push((eid, sp, hp, name));
                if let (Some(&amt), Some(p)) = (enemy_damage.get(&eid), sp) {
                    float_spawns.push((
                        p + Vector2::new(6.0, -14.0),
                        format!("-{amt}"),
                        Color::opaque(255, 230, 90), // damage dealt = amber
                    ));
                }
            }

            // Floating number for damage we just took, near screen centre.
            if player_damage > 0 {
                float_spawns.push((
                    Vector2::new(screen_size.x * 0.5 + 24.0, screen_size.y * 0.5 - 10.0),
                    format!("-{player_damage}"),
                    Color::opaque(255, 80, 80), // damage taken = red
                ));
            }

            // Server combat events over player targets: heals/damage on remotes
            // float over their head; our own heals float near screen centre (our
            // own damage is already shown by `player_damage` above).
            let heal_col = Color::opaque(120, 230, 120);
            let dmg_col = Color::opaque(255, 90, 90);
            for &(target, amount, healing) in &combat_events {
                if Some(target) == self.local_id {
                    if healing {
                        float_spawns.push((
                            Vector2::new(screen_size.x * 0.5 + 24.0, screen_size.y * 0.5 - 40.0),
                            format!("+{amount}"),
                            heal_col,
                        ));
                    }
                } else if let Some(actor) = self.remotes.get(&target) {
                    let head = scene.graph[actor.root].global_position() + Vector3::new(0.0, 2.7, 0.0);
                    if let Some(sp) = scene.graph[self.camera]
                        .cast::<Camera>()
                        .and_then(|cam| cam.project(head, screen_size))
                    {
                        let (txt, col) = if healing {
                            (format!("+{amount}"), heal_col)
                        } else {
                            (format!("-{amount}"), dmg_col)
                        };
                        float_spawns.push((sp + Vector2::new(0.0, -18.0), txt, col));
                    }
                }
            }
        }

        let server_now = self.server_now();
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
            self.remote_status_bars.retain(|pid, bar| {
                if remotes.contains_key(pid) {
                    true
                } else {
                    bar.remove(ui);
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
                // Buff/debuff chips just above the remote player's HP bar.
                let bar = self
                    .remote_status_bars
                    .entry(pid)
                    .or_insert_with(|| StatusBar::new(ui, 14.0));
                let statuses = self.remote_statuses.get(&pid).map_or(&[][..], |v| v);
                bar.update(ui, sp.map(|p| p + Vector2::new(0.0, -18.0)), statuses, server_now);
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
            self.enemy_status_bars.retain(|id, bar| {
                if enemies_alive.contains_key(id) {
                    true
                } else {
                    bar.remove(ui);
                    false
                }
            });
            for (eid, sp, (cur, max), name) in enemy_bar_updates {
                // Bosses get a bigger, orange "[BOSS]" label.
                let boss = self.enemy_kind.get(&eid).is_some_and(|k| k.is_boss());
                let handle = *self.enemy_bars.entry(eid).or_insert_with(|| {
                    let mut ctx = ui.build_ctx();
                    let mut wb = WidgetBuilder::new();
                    if boss {
                        wb = wb.with_foreground(Brush::Solid(Color::opaque(255, 160, 60)).into());
                    }
                    let mut tb = TextBuilder::new(wb).with_text("");
                    if boss {
                        tb = tb.with_font_size(20.0f32.into());
                    }
                    tb.build(&mut ctx).transmute()
                });
                let pos = sp.unwrap_or(Vector2::new(-1000.0, -1000.0));
                ui.send(handle, WidgetMessage::DesiredPosition(pos));
                let label = if boss {
                    format!("[BOSS] {name} {cur}/{max}")
                } else {
                    format!("{name} {cur}/{max}")
                };
                ui.send(handle, TextMessage::Text(label));
                // Buff/debuff chips, sitting just above the HP bar.
                let bar = self
                    .enemy_status_bars
                    .entry(eid)
                    .or_insert_with(|| StatusBar::new(ui, 14.0));
                let statuses = self.enemy_statuses.get(&eid).map_or(&[][..], |v| v);
                bar.update(ui, sp.map(|p| p + Vector2::new(0.0, -18.0)), statuses, server_now);
            }
        }

        // Live HUD status (fyrox-ui message to the text widget).
        if self.status_text.is_some() {
            let addr = self.server_addr.as_deref().unwrap_or("-");
            let s = format!(
                "pos: {:.1}, {:.1}   {}   {}",
                self.char_x,
                self.char_z,
                if moving { "running" } else { "idle" },
                match self.local_id {
                    Some(id) => format!("#{id} @ {addr}"),
                    None => String::new(),
                }
            );
            // No offline mode: block the game until the server answers.
            let conn = if self.is_online() {
                None
            } else if self.server_addr.is_none() {
                Some("No server configured.\nPut host:port in data/server.txt".to_string())
            } else if self.net.is_none() {
                Some(format!("Can't open a socket to {addr}"))
            } else if self.local_id.is_some() {
                Some(format!("Connection to {addr} lost — reconnecting…"))
            } else if self.driver_time < 5.0 {
                Some(format!("Connecting to {addr}…"))
            } else {
                Some(format!(
                    "Can't reach {addr} — retrying…\n(server down, firewall, or a different network?)"
                ))
            };
            let ui = context.user_interfaces.first_mut();
            ui.send(self.status_text, TextMessage::Text(s));
            ui.send(self.conn_overlay, WidgetMessage::Visibility(conn.is_some()));
            if let Some(text) = conn {
                ui.send(self.conn_text, TextMessage::Text(text));
                ui.send(self.conn_overlay, WidgetMessage::DesiredPosition(Vector2::zeros()));
                ui.send(self.conn_overlay, WidgetMessage::Width(screen_size.x));
                ui.send(self.conn_overlay, WidgetMessage::Height(screen_size.y));
            }
            // Keep the crosshair centered (glyph offset so the '+' sits on centre).
            ui.send(
                self.crosshair,
                WidgetMessage::DesiredPosition(Vector2::new(
                    screen_size.x * 0.5 - 4.0,
                    screen_size.y * 0.5 - 8.0,
                )),
            );
            // Menus and touch buttons scale with the screen: big enough to tap
            // on phones (touch), a little larger on big desktop windows.
            let ui_scale = if self.touch.enabled {
                (screen_size.y / 450.0).clamp(1.0, 3.0)
            } else {
                (screen_size.y / 800.0).clamp(1.0, 1.6)
            };
            self.touch.layout(ui, ui_scale);
            if let (Some(sc), true) = (&self.spellcraft, self.spellbook_open) {
                sc.layout(ui, screen_size, ui_scale);
            }
            if self.keybind_open {
                let scale = Matrix3::new_nonuniform_scaling(&Vector2::new(ui_scale, ui_scale));
                ui.send(self.keybind_win, WidgetMessage::LayoutTransform(scale));
                // Full screen, like the spell window.
                ui.send(self.keybind_win, WidgetMessage::Width(screen_size.x));
                ui.send(self.keybind_win, WidgetMessage::Height(screen_size.y));
                ui.send(self.keybind_win, WidgetMessage::DesiredPosition(Vector2::zeros()));
            }
            // The touch grid replaces the bottom-centre hotbar.
            ui.send(self.bar_panel, WidgetMessage::Visibility(!self.touch.enabled));
            // Anchor the action bar to the bottom-centre (5 buttons ~ 390px wide).
            ui.send(
                self.bar_panel,
                WidgetMessage::DesiredPosition(Vector2::new(
                    (screen_size.x - 390.0) * 0.5,
                    screen_size.y - 84.0,
                )),
            );
            // Per-slot cooldown readout: append the remaining seconds and dim the
            // label while the slot's spell is cooling down.
            for i in 0..HOTBAR_SLOTS {
                let key = self.keybinds.0[i];
                let cd = self.action_bar[i]
                    .and_then(|id| self.cooldowns.get(&id).copied())
                    .unwrap_or(0.0);
                let (text, col) = if cd > 0.0 {
                    (
                        format!("{}\n{:.1}s", slot_label(key, self.slot_name(i)), cd),
                        Color::opaque(130, 130, 140),
                    )
                } else {
                    (slot_label(key, self.slot_name(i)), Color::WHITE)
                };
                // Touch mode mirrors the hotbar into the right-hand grid.
                for label in [self.bar_labels[i], self.touch.slot_labels[i]] {
                    ui.send(label, TextMessage::Text(text.clone()));
                    ui.send(label, WidgetMessage::Foreground(Brush::Solid(col).into()));
                }
            }
            // Cast bar (text-based) while channeling; otherwise show a brief
            // "not enough <resource>" hint after a blocked cast.
            if self.low_res_timer > 0.0 {
                self.low_res_timer -= dt;
            }
            let cast_text = if casting {
                let frac = (self.cast_elapsed / self.cast_total).clamp(0.0, 1.0);
                let filled = (frac * 20.0) as usize;
                format!(
                    "Casting [{}{}] {:.0}%",
                    "#".repeat(filled),
                    "-".repeat(20 - filled),
                    frac * 100.0
                )
            } else if self.low_res_timer > 0.0 {
                format!("Not enough {}!", self.player_resource_name)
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
                let server_now = self.server_now();
                // Bottom-centre unit frame: buff/debuff chips over the HP bar
                // over the resource bar, sitting just above the action bar
                // (or the screen edge on touch, where the hotbar is hidden).
                let bottom = if self.touch.enabled {
                    screen_size.y - 12.0
                } else {
                    screen_size.y - 92.0
                };
                let left = (screen_size.x - 280.0) * 0.5;
                ui.send(
                    self.player_hp_bar,
                    WidgetMessage::DesiredPosition(Vector2::new(left, bottom - 44.0)),
                );
                ui.send(
                    self.resource_bar,
                    WidgetMessage::DesiredPosition(Vector2::new(left, bottom - 22.0)),
                );
                let bar = self
                    .player_status_bar
                    .get_or_insert_with(|| StatusBar::new(ui, 16.0));
                bar.update(ui, Some(Vector2::new(left, bottom - 70.0)), &self.player_statuses, server_now);

                // Resource (mana/rage/energy) bar.
                let res_max = self.player_resource_max.max(1);
                let res_frac = (self.player_resource as f32 / res_max as f32).clamp(0.0, 1.0);
                let res_filled = (res_frac * 20.0).round() as usize;
                ui.send(
                    self.resource_bar,
                    TextMessage::Text(format!(
                        "{} [{}{}] {}/{}",
                        self.player_resource_name,
                        "#".repeat(res_filled),
                        "-".repeat(20 - res_filled),
                        self.player_resource,
                        self.player_resource_max
                    )),
                );
                ui.send(
                    self.resource_bar,
                    WidgetMessage::Foreground(Brush::Solid(Color::opaque(90, 150, 255)).into()),
                );

                // Progression line: level / XP-to-next / gold.
                ui.send(
                    self.prog_bar,
                    TextMessage::Text(format!(
                        "Lv {}   XP {}/{}   Gold {}",
                        self.player_level.max(1),
                        self.player_xp,
                        proto::xp_for_next_level(self.player_level.max(1)),
                        self.player_gold
                    )),
                );

                // Quest tracker line.
                if let Some(q) = self.player_quest {
                    let (mut text, col) = if q.completed {
                        (
                            "Quest: Cull the Marauders — COMPLETE".to_string(),
                            Color::opaque(120, 230, 120),
                        )
                    } else {
                        (
                            format!("Quest: Cull the Marauders  {}/{}", q.progress, q.target),
                            Color::opaque(230, 220, 140),
                        )
                    };
                    // Dungeon objective: the three bosses.
                    if q.bosses_total > 0 {
                        if q.bosses_slain >= q.bosses_total {
                            text.push_str("\nDungeon: CLEARED");
                        } else {
                            text.push_str(&format!(
                                "\nDungeon: bosses slain {}/{}",
                                q.bosses_slain, q.bosses_total
                            ));
                        }
                    }
                    ui.send(self.quest_bar, TextMessage::Text(text));
                    ui.send(
                        self.quest_bar,
                        WidgetMessage::Foreground(Brush::Solid(col).into()),
                    );
                }

                // Centered death banner (server owns the respawn timing).
                // Server announcements (boss kills) share it while alive.
                if let Some((_, left)) = &mut self.announcement {
                    *left -= dt;
                    if *left <= 0.0 {
                        self.announcement = None;
                    }
                }
                let center_text = if self.dead {
                    "You died — respawning…".to_string()
                } else if let Some((text, _)) = &self.announcement {
                    text.clone()
                } else {
                    String::new()
                };
                let half_width = center_text.chars().count() as f32 * 4.0;
                ui.send(self.center_msg, TextMessage::Text(center_text));
                ui.send(
                    self.center_msg,
                    WidgetMessage::DesiredPosition(Vector2::new(
                        screen_size.x * 0.5 - half_width,
                        screen_size.y * 0.4,
                    )),
                );
            }

            // Floating combat numbers: spawn new ones, then rise + fade the rest.
            for (pos, text, color) in float_spawns.drain(..) {
                let handle = TextBuilder::new(
                    WidgetBuilder::new()
                        .with_foreground(Brush::Solid(color).into())
                        .with_desired_position(pos),
                )
                .with_font_size(28.0f32.into())
                .with_text(text)
                .build(&mut ui.build_ctx())
                .transmute();
                self.float_texts.push(FloatText {
                    handle,
                    x: pos.x,
                    y0: pos.y,
                    age: 0.0,
                });
            }
            self.float_texts.retain_mut(|f| {
                f.age += dt;
                if f.age >= FLOAT_LIFETIME {
                    ui.send(f.handle, WidgetMessage::Remove);
                    false
                } else {
                    let t = f.age / FLOAT_LIFETIME;
                    ui.send(
                        f.handle,
                        WidgetMessage::DesiredPosition(Vector2::new(f.x, f.y0 - FLOAT_RISE * t)),
                    );
                    ui.send(f.handle, WidgetMessage::Opacity(Some(1.0 - t)));
                    true
                }
            });
        }
        Ok(())
    }

    fn on_os_event(&mut self, event: &Event<()>, context: PluginContext) -> GameResult {
        // Right-click captures the cursor for free-look (left-click stays free
        // for the UI / attacking); Escape releases it.
        if let Event::WindowEvent {
            event: WindowEvent::MouseInput { state, button, .. },
            ..
        } = event
        {
            if *button == MouseButton::Right && *state == ElementState::Pressed {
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
                // Level at rest (0); allow looking up (~35°) and down (~70°).
                self.cam_pitch = (self.cam_pitch + delta.1 as f32 * LOOK_SENS).clamp(-0.6, 1.2);
            }
        }
        // Touch: virtual joystick (left half) / camera drag (right half).
        if let Event::WindowEvent {
            event: WindowEvent::Touch(t),
            ..
        } = event
        {
            let pos = Vector2::new(t.location.x as f32, t.location.y as f32);
            let ui = context.user_interfaces.first_mut();
            if let Some((dyaw, dpitch)) = self.touch.on_touch(t.id, t.phase, pos, ui) {
                self.cam_yaw += dyaw;
                self.cam_pitch = (self.cam_pitch + dpitch).clamp(-0.6, 1.2);
            }
        }
        if let Event::WindowEvent {
            event: WindowEvent::KeyboardInput { event: ke, .. },
            ..
        } = event
        {
            if let PhysicalKey::Code(code) = ke.physical_key {
                let pressed = ke.state == ElementState::Pressed;
                // Typing a spell name: keys go to the text box, not the game.
                let typing = self.spellcraft.as_ref().is_some_and(|sc| sc.name_focused);
                if !typing || !pressed {
                    self.handle_key(code, pressed, context.user_interfaces.first_mut());
                }
            }
        }
        Ok(())
    }

    fn on_ui_message(
        &mut self,
        context: &mut PluginContext,
        message: &UiMessage,
        _ui_handle: Handle<UserInterface>,
    ) -> GameResult {
        // A window's own X button closes it — keep our open-state flags in sync
        // (the toggle keys read them). The window handles the actual hide itself.
        if message.data::<WindowMessage>() == Some(&WindowMessage::Close) {
            if self.spellcraft.as_ref().is_some_and(|sc| message.destination() == sc.window) {
                self.spellbook_open = false;
            } else if message.destination() == self.keybind_win {
                self.keybind_open = false;
                self.rebinding = None;
            }
            return Ok(());
        }

        // The spell-name box: track focus (hotkeys are ignored while typing)
        // and take its text.
        if let Some(sc) = &mut self.spellcraft {
            if message.destination() == sc.name_box && message.direction() == MessageDirection::FromWidget {
                if let Some(TextMessage::Text(name)) = message.data::<TextMessage>() {
                    sc.set_name(context.user_interfaces.first_mut(), name.clone());
                    return Ok(());
                }
                match message.data::<WidgetMessage>() {
                    Some(WidgetMessage::Focus) => sc.name_focused = true,
                    Some(WidgetMessage::Unfocus) => sc.name_focused = false,
                    _ => {}
                }
            }
        }

        // Only button clicks matter beyond this point.
        if message.data::<ButtonMessage>() != Some(&ButtonMessage::Click) {
            return Ok(());
        }
        let src = message.destination();

        // Touch buttons act exactly like their keyboard keys.
        if let Some(b) = self.touch.button_for(src) {
            use crate::touch::TouchButton;
            let code = match b {
                TouchButton::Slot(i) => {
                    self.cast_slot(i);
                    return Ok(());
                }
                TouchButton::Jump => KeyCode::Space,
                TouchButton::Attack => KeyCode::KeyR,
                TouchButton::Spells => KeyCode::KeyB,
                TouchButton::Menu => KeyCode::Escape,
            };
            self.handle_key(code, true, context.user_interfaces.first_mut());
            return Ok(());
        }

        // Spell window: send a spellbook edit (reorder, save, delete, ...),
        // or close it from its footer.
        if let Some(sc) = &mut self.spellcraft {
            let ui = context.user_interfaces.first_mut();
            match sc.click(ui, src) {
                Some(crate::spellcraft_ui::UiAction::Send(msg)) => {
                    if let Some(link) = &self.net {
                        let _ = link.to_net.send(msg);
                    }
                    return Ok(());
                }
                Some(crate::spellcraft_ui::UiAction::Close) => {
                    self.spellbook_open = false;
                    ui.send(sc.window, WidgetMessage::Visibility(false));
                    return Ok(());
                }
                None => {}
            }
        }

        // Keybind menu footer: Close.
        if src == self.keybind_close {
            self.keybind_open = false;
            self.rebinding = None;
            context
                .user_interfaces
                .first_mut()
                .send(self.keybind_win, WidgetMessage::Visibility(false));
            return Ok(());
        }

        // Action-bar slot: cast it.
        if let Some(i) = self.bar_buttons.iter().position(|h| *h == src) {
            self.cast_slot(i);
            return Ok(());
        }

        // Keybind menu: arm rebinding for the clicked slot (next key press binds).
        if let Some(i) = self.rebind_buttons.iter().position(|h| *h == src) {
            self.rebinding = Some(i);
            return Ok(());
        }

        Ok(())
    }
}
