# E2E Game Verification Plan

Automate "does the game actually work" the way web apps use Playwright: launch
the real server and the real Fyrox client, have a bot **play** it with real key
presses and mouse movement, and assert on what happens (state + screenshots).

Status: **plan only.** One piece already exists: the in-process driver port
(`fyrox-client/game/src/driver.rs`, opt-in via `BEVYMMO_DRIVER`). It's reused
below as a read-only state probe.

---

## Goals

- Cover the full path: OS input event → winit → game → network → server sim →
  snapshot → render. Nothing mocked.
- Never touch the user's desktop: no keystrokes leak into other apps, and no
  focus stealing. (An earlier XTEST experiment once sent `R` keys into an
  unrelated form.)
- Tests read like Playwright scripts and run with one command, both locally and
  in CI.
- Failures leave useful artifacts: screenshots, a video, client/server logs and
  a state trace.

## Non-goals (for now)

- Pixel-perfect golden-image comparison of the whole frame (too brittle while
  art changes).
- Android/WASM targets.
- Load/soak testing (that's a separate headless-bot job against the server).

---

## Architecture

```
 e2e runner (Python)
   │  spawns ──► Xvfb :99            private virtual display (GLX via Mesa llvmpipe)
   │  spawns ──► server :<rand port> cwd = repo root (so MAP_PATH resolves)
   │  spawns ──► executor            DISPLAY=:99, BEVYMMO_SERVER=..., BEVYMMO_DRIVER=...
   │
   ├─ input ────► xdotool / python-xlib XTEST on :99 only   (real key + mouse events)
   ├─ eyes ─────► screenshots of :99 (xwd / ffmpeg x11grab); video for the whole run
   └─ probe ────► driver port: `state` (read-only JSON: pos, ground, server_pos, hp, …)
```

- **Isolation comes from the display.** XTEST on `:99` can only reach windows
  on `:99`, so the bot can use real, unrestricted input without risk. This also
  means it can run while the user keeps working.
- **Input is real.** The driver's `key`/`look` commands stay available for unit
  debugging, but e2e tests must **not** use them. All gameplay input goes
  through X events so the winit/input path is tested too.
- **State probe is read-only.** Asserting on positions from pixels alone is too
  fragile, so tests read `state` for exact numbers and use screenshots for
  "does it look right".

### Dependencies

`sudo apt install xvfb xdotool` (plus `ffmpeg` and `xwd`, which are already
installed). `Xephyr` (installed) is a fallback with a visible nested window,
handy for watching a test run.

⚠️ **Assumption:** Fyrox's GL renderer runs on Mesa llvmpipe under Xvfb.
Verify in Phase 1. If it's too slow or GL fails, run the client in release mode
and/or use Xephyr on the real GPU.

---

## Test API (what a test looks like)

```python
def test_walk_forward_stays_on_map(game):
    game.wait_for(lambda s: s.collider_ready and s.local_id is not None, timeout=60)
    start = game.state().pos

    game.click_window()                 # captures mouse, like a player would
    game.mouse_move(dx=300, dy=0)       # turn camera right
    game.hold("w", seconds=2.0)         # real key-down … key-up

    s = game.state()
    assert dist_xz(s.pos, start) > 4.0
    assert abs(s.pos.y - s.ground) < 0.1                  # seated on the mesh
    game.wait_for(lambda s: dist(s.pos, s.server_pos) < 0.5, timeout=2)  # client ≈ server
    game.screenshot("after_walk")
```

Primitives:
- **Input:** `press(key)`, `hold(key, s)`, `key_down/up`, `type(text)`,
  `click(x, y)`, `click_window()`, `mouse_move(dx, dy)`.
- **Observe:** `state()`, `wait_for(pred, timeout)`, `screenshot(name)`,
  `pixel(x, y)`, `region_changed(rect, before, after)`.
- **Lifecycle:** fixtures `server`, `game` (client on server), `game_offline`,
  and `second_player` for multiplayer tests (a second executor on the same
  display).

Runner: plain Python plus pytest (`pip install pytest`). Fixtures own the
process lifetimes and always tear down. Artifacts go to `e2e/out/<test>/`.

---

## Phases

### Phase 1: harness skeleton
- `e2e/harness.py`: start Xvfb on a free display number, start the server on a
  free UDP port, start the client with `DISPLAY`, `BEVYMMO_SERVER` and
  `BEVYMMO_DRIVER`. Wait for the driver port. Kill everything on exit, even
  after a crash.
- Smoke test: the client boots, `map_loaded && collider_ready`, connects, gets
  `local_id`. Save one screenshot.
- Settle the Xvfb + llvmpipe question (frame rate and correctness).

### Phase 2: input
- An input layer over xdotool (or python-xlib XTEST) bound to the test display.
- Find the window (`xdotool search --sync --class executor`) and focus it.
- Tests: W moves forward, A/D strafe, mouse motion changes `cam_yaw`, Space
  jumps (y rises then lands), Esc opens the keybind menu (screenshot shows the
  window).

### Phase 3: physics-plan verification (the reason we're doing this)
This automates the map-physics plan's "Verifying agreement" step.
- Spawn seats on the mesh: `|pos.y − ground| < 0.1`.
- Walk a scripted route (several legs, turns, slopes). At every sample, the
  client stays grounded and `client ≈ server` within a tolerance.
- Walk into a known wall: position stops on both sides and doesn't tunnel.
- Long walk away from the origin: any drift that grows with distance would show
  a `MAP_SCALE` mismatch.

### Phase 4: gameplay
- Cast: press `1` → cast bar visible (screenshot region) → projectile appears
  in `state` → training dummy HP drops.
- Melee `R` on the dummy → damage number.
- Death and respawn (needs a hostile enemy; possibly a server test flag to
  spawn one).
- Spellbook `B`: drag/assign a spell to a slot via real mouse clicks.

### Phase 5: multiplayer
- Two clients on the same Xvfb display. Player A moves; player B's
  `remotes` count and the remote's position follow within the interpolation
  delay.

### Phase 6: CI and polish
- A `make e2e` / `just e2e` entry point.
- A GitHub Actions job on ubuntu with xvfb + mesa. Upload `e2e/out/` on failure.
- Record an ffmpeg video per test, deleted when the test passes.
- Optional: per-region golden images for HUD elements, with a tolerance.

---

## Driver changes needed

The probe already reports `frame, time, map_loaded, collider_ready, spawned,
pos, ground, server_pos, connected, local_id, hp, hp_max, dead, cam_yaw,
cam_pitch, remotes, enemies`. To add:
- Window/UI state: `spellbook_open`, `keybind_open`, `cursor_locked`,
  `casting` (spell id and progress).
- Per-enemy list (id, kind, pos, hp) and projectile list, for combat
  assertions.
- Optional: `screenshot <path>` rendered by the engine itself, which avoids
  X capture and gives exact frames.
- Keep it opt-in and off in release builds shipped to players (the env var
  gate, or a cargo feature `e2e`).

---

## Risks / open questions

- **Software GL speed:** if llvmpipe gives single-digit FPS, movement tests get
  timing-sensitive. Mitigations: release build, larger timeouts, assert on
  distances rather than frame counts.
- **winit + XTEST:** winit reads X11 input via XInput2. XTEST-generated events
  do go through XI2, but this needs verifying early. Note that `xdotool
  --window` uses XSendEvent, which winit may ignore. Use global XTEST on the
  isolated display instead.
- **Cursor capture:** the client re-centres the cursor every frame while it's
  captured. Relative `mouse_move` must work with that (raw `DeviceEvent::
  MouseMotion` should still fire).
- **Flakiness:** network timing and interpolation. Always use `wait_for` with
  a tolerance, never fixed sleeps followed by exact equality.
