# TODO: protocol

The redesign below was implemented on 2026-12-06 — see `docs/protocol.md` for
how it works now. What's left is listed at the end.

## Done
1. **Casting:** `BeginCast { spell_id }` / `ReleaseCast { spell_id, aim }`
   (aim required at release; instants send only the release). The server
   enforces cast time (±0.2 s), cost and cooldown; death/stun cancel a cast.
   `InputCommand` is movement only (`seq`, world-space `move_dir`).
2. **MELEE button removed:** basic melee is a normal instant spell
   (`BASIC_MELEE`) sent as a `ReleaseCast`. `Buttons` (incl. the unused
   JUMP/DODGE/AIM/SPRINT flags), `try_melee`, `melee_cd`, `melee_held`,
   `melee_pending` and `yaw` are gone.
3. **Versioned diffs:** actions batched per tick (arrival order); each client
   has a `ClientFeed` whose version goes up only when its view changes;
   `Diff` / `FullState` / `RequestDiffs`; the client `Replica` fills gaps in
   order; 128-diff history with full-state fallback. Quantized positions,
   status expiry times and extrapolated projectiles keep idle things out of
   diffs.
4. **renet over UDP:** reliable-ordered channel for actions, diffs and events;
   unreliable for movement. Connection timeouts remove ghost players.
   Both clients (Fyrox + legacy Bevy) reconnect automatically.

## Still open
- **Field-level diffs:** a changed entity is sent whole; only the changed
  fields (with a bitmask) would be smaller.
- **Area of interest:** every client still sees the whole world (fine while
  it's small). Per-client feeds already make this a filter on `world_state()`.
- **Authentication / encryption:** netcode runs in unsecure mode (no connect
  tokens). Secure mode needs a token service and a private key.
- **WASM transport:** browsers can't do raw UDP; the WASM build needs a
  WebTransport/WebSocket renet transport.
- **Movement reconciliation:** `last_processed_input` was removed (it was
  unused); own movement still snaps only when >3 m off. Proper reconciliation
  would replay unacknowledged inputs.
- **Remote facing:** other players are shown facing their motion, not where
  they look (no facing is sent).
