# WoW-Inspired TPS Mobile MMO – Development Plan

## Overview
Convert the existing Bevy 0.12 physics prototype into a full multiplayer third-person shooter MMO inspired by World of Warcraft, targeting mobile devices.

## Architecture
- **Client:** Bevy (Rust, ECS, wgpu) – rendering, input, UI, client-side prediction
- **Server:** Plain Rust + rapier + tokio + quinn – authoritative physics, combat validation, world state
- **Shared:** `common` crate with data types (Position, Health, Player, Ability)

## Phase 1: Foundation (Weeks 1-2)
### 1.1 Upgrade Bevy to 0.19
- Update `Cargo.toml`: `bevy = "0.19"`
- Migrate APIs: `bevy_xpbd_3d` → `bevy_rapier3d` (or update xpbd to 0.4+)
- Update `bevy_mod_raycast` to 0.18+
- Fix breaking changes (ECS queries, render pipeline, asset system)

### 1.2 Restructure into Workspace
```
bevy-physics/
├── Cargo.toml          # workspace root
├── common/             # shared types
│   ├── Cargo.toml
│   └── src/lib.rs
├── server/             # authoritative server
│   ├── Cargo.toml
│   └── src/main.rs
└── client/             # Bevy frontend (move existing src/ here)
    ├── Cargo.toml
    └── src/
```

### 1.3 Create `common` Crate
- Define: `Position`, `Health`, `Player`, `Class`, `Ability`, `Projectile`
- Serialization: `serde` + `bincode` for network messages

## Phase 2: Server (Weeks 3-4)
### 2.1 Authoritative Physics Server
- Use `rapier3d` for collision detection and movement validation
- UDP networking with `quinn` (QUIC protocol)
- Game loop at 20 Hz: receive inputs → simulate physics → broadcast state

### 2.2 Player Management
- Connection/disconnection handling
- Spawn players with class selection
- Validate position, velocity, and ability usage

### 2.3 Combat Validation
- Raycast/ projectile hit detection server-side
- Damage calculation and broadcast
- Cooldown enforcement

## Phase 3: Client Networking (Weeks 5-6)
### 3.1 Network Integration
- Add `lightyear` or `bevy_replicon` to client
- Send inputs (move, aim, shoot, ability) at 30 Hz
- Receive and interpolate world state at 20 Hz
- Client-side prediction for movement

### 3.2 TPS Shooter Mechanics
- Crosshair with aim assist (mobile-friendly)
- Dodge roll (i-frame mechanic)
- Aim-down-sights (zoom)
- Projectile visual feedback (trails, impacts)

## Phase 4: WoW Class System (Weeks 7-8)
### 4.1 Class Design
- **Warrior:** Charge (dash), Shield Slam (cone AoE), Whirlwind (melee AoE)
- **Mage:** Fireball (projectile), Blink (teleport), Frost Nova (AoE freeze)
- **Priest:** Heal (targeted beam), Smite (ranged projectile), Shield (absorb)

### 4.2 Ability System
- Hotbar UI with cooldown indicators
- Resource management (mana/rage/energy)
- Talent tree (simplified for mobile)

## Phase 5: Mobile Build (Weeks 9-10)
### 5.1 Touch Controls
- Left joystick for movement
- Right joystick for aiming (or tap-to-aim)
- Ability buttons (4-6 buttons)
- Auto-aim assist for casual players

### 5.2 Performance Optimization
- Low-poly art style
- Dynamic LOD system (`bevy_lod` or manual)
- Texture atlasing
- Reduce draw calls (instancing, batching)
- Target 30 FPS on mid-range Android/iOS

### 5.3 Build Pipeline
- Android: `cargo apk` with `bevy` mobile features
- iOS: `cargo bundle` with Xcode
- Web: `wasm-pack` for browser testing

## Phase 6: Polish & Content (Weeks 11-12)
### 6.1 UI
- Health bars (player, target, party)
- Minimap
- Chat system
- Inventory (simplified)

### 6.2 World
- Dungeon instances (1-5 players)
- AI mobs with basic behavior (aggro, patrol, flee)
- Loot system

### 6.3 Testing
- Local network test (2-4 players)
- Mobile device testing (Android/iOS)
- Latency compensation tuning

## Risks & Mitigations
| Risk | Mitigation |
|------|------------|
| Bevy API instability | Pin to 0.19, avoid upgrades until after release |
| Mobile performance | Low-poly art, LODs, target 30 FPS |
| Network latency | Client-side prediction + server reconciliation |
| Physics sync | Deterministic rapier on server, simplified client physics |

## Tools & Dependencies
- **Bevy 0.19** – client framework
- **rapier3d** – server physics
- **quinn** – UDP networking (server)
- **lightyear** – client-server sync (client)
- **serde + bincode** – serialization
- **cargo-apk** – Android build
- **Blender** – low-poly assets

## Milestones
1. [x] Bevy 0.19 upgrade + workspace restructure (`common` / `server` / `client`)
2. [~] Authoritative server + UDP — 20 Hz sim, movement/combat validation, snapshots.
       Uses `std::net::UdpSocket` (flat ground); rapier physics + QUIC/`quinn` still TODO.
3. [~] Client-server sync — client connects, streams input, receives snapshots and
       spawns remote avatars. Client-side prediction / reconciliation still TODO.
4. [~] 3 classes with abilities — data + server resolution (projectile/AoE/cone/dash/
       heal/shield) done and tested. Client hotbar UI + VFX still TODO.
5. [ ] Mobile touch controls
6. [ ] Android APK build
7. [ ] Dungeon with AI mobs

## Current status (2026-08-31)
**Done & tested**
- Workspace: `common` (shared types, 4 tests), `server` (sim + UDP, 3 unit + 1 e2e
  netcode test), `client` (Bevy 0.19.1 + rapier 0.36).
- **World:** procedural Elwynn-Forest overworld in `client/src/map.rs` (`WorldPlugin`) —
  vertex-coloured rolling hills, carved river + water, dirt road, wooden bridge,
  Goldshire village + Northshire abbey, low-poly trees/rocks, warm sun + distance fog.
- **Characters:** low-poly WoW-style humans (`client/src/character_model.rs`) replace the
  capsule — Stormwind footman (player) / Defias bandit (enemies).
- **Netcode:** authoritative server binary (`cargo run -p bevy-physics-server -- [port]`);
  client opts in with `BEVYMMO_SERVER=host:port` (also `BEVYMMO_CLASS`, `BEVYMMO_NAME`).
  Verified: real client connects, is welcomed, streams input, server simulates it.
- Fixed a pre-existing `B0001` query-conflict panic that prevented the app from running.

**Next**
- Client-side prediction + reconciliation (server already returns `last_processed_input`).
- Share the terrain height field with the server (currently flat ground at y=5).
- Hotbar UI with cooldown/resource indicators; ability VFX; class selection screen.
- Mobile: touch joysticks + ability buttons; `cargo apk` build; LOD/perf pass.
- Content: dungeon instances, AI mobs (aggro/patrol/flee), loot.
