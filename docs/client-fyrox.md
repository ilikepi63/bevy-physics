# The Fyrox client

Fyrox 1.0.1, its own workspace under `fyrox-client/`. The whole game is one
plugin in `game/src/lib.rs` (+ transport in `game/src/net.rs`); other members
are Fyrox scaffolding (`executor` desktop runner, `editor`, `executor-wasm/-android`,
`game-dylib`, `export-cli`). It's a **renderer** — the only local sim is
own-avatar movement prediction.

## Lifecycle (`impl Plugin for Game`)
`register` no-op · `init` build scene + (if a server address is configured) connect · `update`
per-frame · `on_os_event` input · `on_ui_message` no-op. Runtime state lives on
`Game` as `#[visit(skip)] #[reflect(hidden)]` fields.

## Scene (`build_scene`, programmatic)
- Terrain mesh from `terrain::height` (100×100) + procedural grass texture; flat
  ambient + a sun. *(Triangles wound faces-up or the flat ground backface-culls.)*
- Props: a box per `obstacles::props()` (+ abbey/well).
- Local character = the male base body (all classes) via `actors.rs`.
- Orbit follow-camera. Helpers: `spawn_box`, `spawn_colored_box` (+
  `solid_color_material`, a 1×1 diffuse texture).

## Input & camera
Left-click captures + hides cursor (Esc releases); while captured the hidden
cursor is re-centered each frame (X11 has no `Locked` grab) and raw
`MouseMotion` drives look (`LOOK_SENS=0.005`). Pitch rests **level**
(`cam_pitch=0`), clamps `-0.6..1.2`. Orbit camera at `CAM_DISTANCE=7`,
`CAM_HEIGHT=2`, anchored to ground height. Keys: WASD (camera-relative), Space,
**R** melee, **1/2/3** abilities, Esc.

## Movement prediction
WASD → world dir relative to `cam_yaw` @`MOVE_SPEED=7`; same `obstacles::resolve`
as the server; jump/gravity (`JUMP_IMPULSE=7`, `GRAVITY=-19.62`) with
`terrain::height` as floor. Lockstep with server: send **world-space** `move_dir`
+ `yaw=0`; snap predicted pos to authoritative on the **first** snapshot (server
spawns near town, not client origin) and on **respawn**. Frozen while `dead`.
No continuous reconciliation yet.

## Touch controls (`touch.rs`)
On by default on Android (or `BEVYMMO_TOUCH=1`, or the first touch). Left half =
floating virtual joystick (`touch.stick`, added to the WASD direction); right
half = drag to orbit the camera. Bottom-right 2x4 grid (180 px buttons):
`[1][2] / [3][4] / [5][Spells] / [Attack][Jump]` replaces the hotbar; Menu sits
top-right. Spells / Attack / Jump / Menu map to B / R / Space / Esc through
`handle_key`; slots call `cast_slot`. Touches that start on a button or window
are left to the UI.

**No offline mode:** until the server has welcomed us (and sent something in
the last 3 s) a full-screen overlay blocks play and input is ignored; `net.rs`
re-sends `Hello` every 1 s while the server is silent, so it auto-connects /
reconnects.

## E2E driver (`driver.rs`)
Opt-in TCP automation port (`BEVYMMO_DRIVER=127.0.0.1:7777`): one text command
per line (`state`, `key <Name> down|up`, `look <yaw> <pitch>`, `quit`) → one
JSON reply, drained on the game thread each frame. See `e2e-testing-plan.md`.

## Networking (`net.rs`)
Pure-`std` UDP transport (mpsc channels + background threads + `Hello`),
engine-free. Server address = `BEVYMMO_SERVER` env (desktop override), else
the first non-`#` line of bundled `data/server.txt` (read via `fyrox::core::io`,
so it resolves from APK assets on Android); neither = offline. Each `update` when connected:
1. Send input @30 Hz (world `move_dir`, `yaw=0`, queued `ability_slot`, one-shot
   `MELEE`, crosshair `aim_point`).
2. Apply messages: `Welcome`→`local_id`; `Snapshot`→reconcile lists by id;
   `PlayerLeft`→drop that remote; `Announcement`→6 s centre banner (boss kills).

**Rendering from snapshots:** own player → health/xp/level/gold/quest to HUD
(position stays predicted); remotes → male-body `Actor`s that follow the
snapshot (face their motion — clients send yaw 0) + HP bars; enemies → model
`Actor`s by kind (Grunt/Runner = Puglin, Dummy = dummy prop, Brute + bosses =
Imp) scaled `base·kind.scale()`, facing `en.yaw`, HP bar `kind.name()` at
`0.5+1.8·scale` above the feet (bosses: bigger orange `[BOSS] name` label), HP
diffs → floating numbers; projectiles → small boxes; loot → coin-pile / potion
props on the floor. Snapshot Y is body centre, so models (rooted at the feet)
sit at `y − PLAYER_FEET_OFFSET`. World-anchored UI via `Camera::project`.

## HUD & floating numbers
fyrox-ui text: instructions, live status, crosshair `+`, cast bar, player HP bar
(colour by flash/low-HP), progression `Lv/XP/Gold`, quest tracker (kill quest + second line "Dungeon:
bosses slain n/3" / "CLEARED"), centre banner (death message, else the latest
server `Announcement`).
`FloatText` (`FLOAT_LIFETIME=1s`, `FLOAT_RISE=55px`) from HP diffs — amber `-N`
dealt, red `-N` taken, green `+N XP`, blue `Level Up!` — rise + fade
(`WidgetMessage::Opacity`).

## Aiming (`crosshair_target`)
Raymarch the camera look-ray in 0.5 m steps until below `terrain::height`; that
ground point (or 90 m fallback above horizon) is sent as `aim_point`. So the shot
goes exactly where the crosshair points.

## Abilities / animation
`request_ability`: instant → `pending_ability` now; cast-time (slot 0 = 2 s) →
start cast bar, send slot on completion (fireball leaves at bar end). R queues a
`MELEE` packet + swing anim.

**Models (`actors.rs`):** Quaternius Universal Base Characters + Bestiary
monsters + Fantasy Props, all built by `scripts/build_characters.py` (Blender
headless) into `data/characters/*.glb` / `data/props/*.glb`. Every character
shares the UE-mannequin skeleton, so the same Universal Animation Library clips
are baked into each GLB by name. `Actor` = instance root + its own
`AnimationPlayer` (found in the instance subtree); `animate(base)` enables one
clip (one-shot `trigger(clip, secs)` overrides it); `follow` smooths replicated
actors toward their 20 Hz target and measures speed for run/idle.
Local priority: death > cast (`Spell_Simple_Idle_Loop`) > release
(`Spell_Simple_Shoot`) > attack (`Sword_Attack` @1.5×) > air (`Jump_Loop`) >
run (`Jog_Fwd_Loop`) > idle. Enemies: `winding_up` → attack, HP drop → `Hit_Chest`,
Runners sprint. **Weapons:** `Actor::attach_weapon` instantiates the class
weapon (`data/props/sword.glb`, all classes for now) and links it to a bone
socket — `hand_r` (drawn) or `spine_03` (sheathed across the back); socket
offsets are glTF joint-space TRS fitted in Blender against the rest pose.
`set_sheathed` re-links between them: the local player sheathes while
casting/releasing; remotes keep it drawn. To add a clip: add it to `CLIPS` in the script + a const in
`actors.rs`, re-run the script.

## Offline
Removed — the client won't play without a server (see Touch controls → No offline mode).

## Constants
`MOVE_SPEED 7 · JUMP_IMPULSE 7 · GRAVITY −19.62 · CAM_DISTANCE 7 · CAM_HEIGHT 2 ·
LOOK_SENS 0.005 · ATTACK_LEN 1.0 · CAST_RELEASE_LEN 0.5 · cast_time(0)=2.0 ·
FLOAT_LIFETIME 1.0 · FLOAT_RISE 55`.
