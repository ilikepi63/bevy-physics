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
Right-click captures + hides cursor (Esc releases; left-click never captures); while captured the hidden
cursor is re-centered each frame (X11 has no `Locked` grab) and raw
`MouseMotion` drives look (`LOOK_SENS=0.005`). Pitch rests **level**
(`cam_pitch=0`), clamps `-0.6..1.2`. Orbit camera at `CAM_DISTANCE=4.5`,
`CAM_HEIGHT=2.3` (orbit/look-at point ~0.5 m above the head, WoW style, so the character sits low and the centre crosshair has a clear line; the aim ray starts there), anchored to ground height. Keys: WASD (camera-relative), Space,
**R** melee, **1/2/3** abilities, Esc.

## Movement prediction
The character model always faces the camera's forward direction (strafing
keeps it facing the crosshair); remotes still face their motion.
WASD → world dir relative to `cam_yaw` @`MOVE_SPEED=7`; same `obstacles::resolve`
as the server; jump/gravity (`JUMP_IMPULSE=7`, `GRAVITY=-19.62`) with
`terrain::height` as floor. Lockstep with server: send **world-space** `move_dir`;
snap predicted pos to authoritative on the **first** replicated state (server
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

**No offline mode:** until the server has welcomed us (and while the renet
connection is down) a full-screen overlay blocks play and input is ignored;
`net.rs` retries the connection every 1 s, so it auto-connects / reconnects (a
reconnect is a fresh join).

## E2E driver (`driver.rs`)
Opt-in TCP automation port (`BEVYMMO_DRIVER=127.0.0.1:7777`): one text command
per line (`state`, `key <Name> down|up`, `look <yaw> <pitch>`, `quit`) → one
JSON reply, drained on the game thread each frame. See `e2e-testing-plan.md`.

## Networking (`net.rs`)
A background thread runs renet (`renet_netcode`, unsecure) and owns the
`common::Replica`: it applies `FullState`/`Diff`s in version order (requesting
gaps), and hands the game `Incoming::State{state, server_time}` whenever the
world advances, `Incoming::Msg` for other messages and `Incoming::Connected`.
Engine-free. Server address = `BEVYMMO_SERVER` env (desktop override), else the
first non-`#` line of bundled `data/server.txt` (read via `fyrox::core::io`, so
it resolves from APK assets on Android); neither = offline. Each `update`:
1. Send `BeginCast` / `ReleaseCast{aim}` the frame they happen (aim = crosshair
   ray hit at release), movement `Input` @30 Hz (world `move_dir`).
2. Apply: `Welcome`→`local_id`; `State`→reconcile lists by id;
   `PlayerLeft`→drop that remote; `Announcement`→6 s centre banner.
3. Projectiles and status timers are placed from the estimated server clock
   (`server_now()` = last version's `server_time` + local elapsed).

**Rendering from snapshots:** own player → health/xp/level/gold/quest to HUD
(position stays predicted); remotes → male-body `Actor`s that follow the
snapshot (face their motion — clients send yaw 0) + HP bars; enemies → model
`Actor`s by kind (Grunt/Runner = Puglin, Dummy = dummy prop, Brute + bosses =
Imp) scaled `base·kind.scale()`, facing `en.yaw`, HP bar `kind.name()` at
`0.5+1.8·scale` above the feet (bosses: bigger orange `[BOSS] name` label), HP
diffs → floating numbers; projectiles → small boxes; loot → coin-pile / potion
props on the floor. Snapshot Y is body centre, so models (rooted at the feet)
sit at `y − PLAYER_FEET_OFFSET`. World-anchored UI via `Camera::project`.

## Spell window (`spellcraft_ui.rs`, B)
Tabs: **Spellbook** (rows in spellbook order: the top 5 are the action bar,
^ / v reorder via `MoveSpell`; tap a name for its stats; Edit; Delete),
**Builder** (kind buttons, up to 3 power types, name box, budget bar, a
`[-][+]` row per applicable `TuneStat` showing the resolved value, live
`resolve_preview` summary, Save / Save as new / New spell) and
**Specialization** (`[-][+]` per type, Apply). Edits go out as
`SaveSpell`/`DeleteSpell`/`SetSpecialization`; the server's `Spellbook` reply
refreshes everything (`apply_spellbook` resolves our spells and fills an empty
action bar), `SpellRejected` shows in the window. Hotkeys are ignored while
the name box has focus. Full-screen, scaled by `ui_scale`, scrolling body with
a sticky footer (Close + status) from `menu_with_footer` — also used by the
keybind menu; no title-bar buttons.
Driver: `tab 0|1|2`.

## Status bars (`status_bar.rs`)
`StatusBar` = up to 6 coloured text chips (`+SHD 80`, `BRN 2s`, `SNDx3 6s`;
buffs first, `+` prefix, absorb left or seconds). One per remote player and
enemy (above its HP bar), one for us right of the HP bar. Our own statuses also
scale predicted movement via `status_move_mult`.

## Strike reach
Melee (R) and Cone/MeleeAoe casts queue `pending_reach = (range, half_angle)`;
when that input packet goes out, `spawn_reach_wedge` draws a flat red wedge at
our feet (it then rides along with the character and turns with the camera)
toward the same aim point the server uses (`CONE_MIN_DOT.acos()` for
cones, full circle for AoEs) for `REACH_SHOW_SECS` (0.6 s). Enemies' body
reach (big bosses) extends slightly past it.

## HUD & floating numbers
fyrox-ui text: instructions, live status, crosshair `+`, cast bar, player HP bar
(colour by flash/low-HP; bottom-centre with resource bar + our status chips above the action bar), progression `Lv/XP/Gold`, quest tracker (kill quest + second line "Dungeon:
bosses slain n/3" / "CLEARED"), centre banner (death message, else the latest
server `Announcement`).
`FloatText` (`FLOAT_LIFETIME=1s`, `FLOAT_RISE=55px`) from HP diffs — amber `-N`
dealt, red `-N` taken, green `+N XP`, blue `Level Up!` — rise + fade
(`WidgetMessage::Opacity`).

## Aiming (`crosshair_target`)
Raymarch the camera look-ray in 0.5 m steps until below `terrain::height`; that
ground point (or 90 m fallback above horizon) is sent as the release `aim`. So the shot
goes exactly where the crosshair points.

## Abilities / animation
`request_cast`: instant → `ReleaseCast` now; cast-time (Fireball 1 s, Smite
1.5 s, Heal 1.25 s) → `BeginCast` + cast bar, `ReleaseCast` on completion
(fireball leaves at bar end). R = `request_cast(BASIC_MELEE)` (a normal instant
cone spell) + swing anim.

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
`MOVE_SPEED 7 · JUMP_IMPULSE 7 · GRAVITY −19.62 · CAM_DISTANCE 4.5 · CAM_HEIGHT 2.3 ·
LOOK_SENS 0.005 · ATTACK_LEN 1.0 · CAST_RELEASE_LEN 0.5 · Fireball cast 1.0 / Heal 1.25 (all spell cooldowns 0) ·
FLOAT_LIFETIME 1.0 · FLOAT_RISE 55`.
