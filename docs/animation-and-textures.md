# Animating Characters & Texturing the World

A practical guide grounded in this codebase (Bevy **0.19.1**, `bevy_rapier3d` 0.36).
All API names/signatures below were checked against the installed crates.

---

## 1. Where things stand today

**Characters** — `client/src/character_model.rs`
Each humanoid is a bag of **static primitive meshes** (cuboids/spheres/cylinders)
spawned as child entities (`ChildOf(parent)`) under the physics capsule. There is
**no skeleton, no skinning, and no animation** — the limbs never move relative to
the body. `spawn_humanoid` places each part at a fixed local `Transform`.

**World** — `client/src/map.rs`
The terrain is a procedural mesh that already has **positions, normals, vertex
colours (`ATTRIBUTE_COLOR`) and UVs (`ATTRIBUTE_UV_0`)**. But every material is a
flat `StandardMaterial` with only `base_color` set — **no `base_color_texture`**.
So the UVs are generated but unused; biome look comes entirely from vertex colours
(`ground_color()` picks colour by height/slope). Props/buildings use solid-colour
`matte()` materials.

The upshot: the world is *ready* for textures (UVs exist), and the characters need
either procedural limb motion or a switch to skinned glTF meshes.

---

## 2. Animating the characters

Two viable paths. They are not mutually exclusive — do A now, migrate to B later.

### Approach A — Procedural "puppet" animation (works with the current model, zero assets)

Because the limbs are already separate child entities, you can just **rotate them
over time**. A walk cycle is a sine wave: swing arms and legs opposite to each
other, scaled by how fast the body is actually moving.

**Steps**

1. When spawning parts in `spawn_humanoid`, tag the animatable ones and record
   their rest pose so the animation can offset from it:

   ```rust
   #[derive(Component)]
   pub struct Limb {
       pub kind: LimbKind,   // ArmL, ArmR, LegL, LegR
       pub rest: Quat,       // the pose authored in spawn_humanoid
   }

   #[derive(Clone, Copy, PartialEq)]
   pub enum LimbKind { ArmL, ArmR, LegL, LegR }
   ```

   e.g. for the arms currently spawned in the `for sx in [-1.0, 1.0]` loop, insert
   `Limb { kind: if sx < 0.0 { LimbKind::ArmL } else { LimbKind::ArmR }, rest: tilt }`
   on that child entity.

2. Add a `Locomotion` component to the *root* body carrying its planar speed
   (you already compute velocity in `controller.rs`; for enemies use the AI's
   movement delta). Then a system swings limbs about the **X axis** (forward/back):

   ```rust
   fn animate_limbs(
       time: Res<Time>,
       mut phase: Local<f32>,
       bodies: Query<(&Children, &Velocity)>,          // or an AI speed component
       mut limbs: Query<(&Limb, &mut Transform)>,
   ) {
       for (children, vel) in &bodies {
           let speed = Vec2::new(vel.linear.x, vel.linear.z).length();
           // Advance the walk phase only while moving; ease amplitude with speed.
           *phase += time.delta_secs() * speed * 2.0;
           let amp = (speed * 0.15).min(0.6);           // radians
           let swing = phase.sin() * amp;
           for &child in children {
               if let Ok((limb, mut tf)) = limbs.get_mut(child) {
                   let dir = match limb.kind {
                       LimbKind::ArmL | LimbKind::LegR =>  1.0,
                       LimbKind::ArmR | LimbKind::LegL => -1.0,
                   };
                   tf.rotation = limb.rest * Quat::from_rotation_x(swing * dir);
               }
           }
       }
   }
   ```

3. Layer one-shot motions the same way (an attack = a short arm-raise curve
   triggered on `CastSpellFire`; a "hit" flinch on damage). Idle = a tiny
   breathing bob on the torso.

**Pros:** ships today, no art pipeline, keeps the blocky WoW look, cheap.
**Cons:** manual per-motion; no fingers/faces; pivots are the part centres (arms
rotate about their middle, not the shoulder — see tip below).

> **Pivot tip:** primitives rotate about their own origin. To make an arm swing
> from the *shoulder*, wrap each limb in an empty parent entity placed at the
> shoulder joint, put the mesh as a child offset downward, and rotate the parent.
> This is a small refactor of `spawn_humanoid` but makes the motion read correctly.

### Approach B — Skinned glTF meshes + `AnimationPlayer` (the production path)

Model + rig + animate in **Blender**, export **glTF (.glb)**, and let Bevy play the
clips. You already have `assets/character_controller_demo.glb` and `assets/map.glb`
in the repo — inspect the demo for existing rigs/clips.

**Load the scene and drive an animation (Bevy 0.19 API, verified):**

```rust
use bevy::prelude::*;

#[derive(Resource)]
struct PlayerAnims { graph: Handle<AnimationGraph>, walk: AnimationNodeIndex }

fn spawn_character(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
) {
    // Clip 0 from the glTF file (GltfAssetLabel::Animation(usize)).
    let walk_clip = asset_server
        .load(GltfAssetLabel::Animation(0).from_asset("models/human.glb"));
    let (graph, walk) = AnimationGraph::from_clip(walk_clip);
    let graph_handle = graphs.add(graph);
    commands.insert_resource(PlayerAnims { graph: graph_handle, walk });

    // The visible skinned mesh.
    commands.spawn(SceneRoot(
        asset_server.load(GltfAssetLabel::Scene(0).from_asset("models/human.glb")),
    ));
}

// When Bevy spawns the glTF it adds an `AnimationPlayer` on the armature entity.
// Attach the graph handle and start a clip once the player appears.
fn start_anim(
    mut commands: Commands,
    anims: Res<PlayerAnims>,
    mut players: Query<(Entity, &mut AnimationPlayer), Added<AnimationPlayer>>,
) {
    for (entity, mut player) in &mut players {
        commands.entity(entity).insert(AnimationGraphHandle(anims.graph.clone()));
        player.play(anims.walk).repeat();   // ActiveAnimation::repeat() loops it
    }
}
```

To transition idle/walk/attack, build the graph from multiple clips
(`AnimationGraph::from_clips([...])` returns a `Vec<AnimationNodeIndex>`) and
`player.play(node)` the one matching the entity's state; use
`ActiveAnimation` weights for cross-fades.

**Pros:** full-quality motion, faces, additive layers, reuse across mobs.
**Cons:** needs a Blender rig+animation pipeline; larger assets; the physics
capsule still drives collision (keep the visual mesh parented to it, exactly like
the current primitive model).

### Recommendation
Do **Approach A now** — it's a few hours and makes the prototype feel alive with the
existing meshes. Move to **Approach B** when you commit to real character art (it
also unlocks the mobile-quality look the plan targets).

---

## 3. Texturing the world

The terrain already has UVs, so texturing is mostly *material* work, not mesh work.

### 3.0 One-time setup: a tiling sampler

By default textures clamp, so a tiled ground needs a **repeat** sampler. Either set
it globally, or per-image. Global (simplest) — in `main.rs` where `DefaultPlugins`
is added:

```rust
use bevy::image::{ImageAddressMode, ImagePlugin, ImageSamplerDescriptor};

DefaultPlugins.set(ImagePlugin {
    default_sampler: ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        address_mode_w: ImageAddressMode::Repeat,
        ..ImageSamplerDescriptor::linear()   // or ::nearest() for a crisp pixel look
    },
    ..default()
})
```

Put textures under `assets/textures/`. Use **PNG/JPEG** for now (KTX2/Basis later
for mobile). Colour textures must stay sRGB (Bevy defaults handle this); normal/
roughness maps must be linear.

### 3.1 Quick win: modulate vertex colours with a detail texture

`StandardMaterial` **multiplies** `base_color_texture` × `base_color` × vertex
colour. Since the terrain already carries per-vertex biome colours, dropping in a
single grey-ish tiling "ground detail" texture instantly adds surface detail while
**keeping** the grass/dirt/rock tinting for free.

In `map.rs::setup_map`, change the terrain material:

```rust
let terrain_material = materials.add(StandardMaterial {
    base_color: Color::WHITE,                       // let vertex colour + texture drive it
    base_color_texture: Some(asset_server.load("textures/ground_detail.png")),
    perceptual_roughness: 0.95,
    ..default()
});
```

You'll need to pass `asset_server` into `setup_map` (add `asset_server: Res<AssetServer>`).
To control tiling density, scale the UVs when you build the mesh in `build_terrain`
(multiply each UV by e.g. `world_size / tile_meters`) — the UVs are written at
`map.rs:218`.

### 3.2 Proper terrain: splat / triplanar blending (grass ↔ dirt ↔ rock)

For distinct textures per biome you blend several by slope/height. Two routes:

- **Vertex-colour-as-mask (no shader):** stash the biome weight in the vertex
  colour channels (R=grass, G=dirt, B=rock) and use a custom material to blend —
  needs a shader.
- **Custom material via `ExtendedMaterial<StandardMaterial, MyExt>`:** extend the
  standard PBR material with a small WGSL that samples 2–3 tiling textures and
  `mix()`es them by the mask you already compute in `ground_color()`. This keeps
  Bevy's lighting/fog while giving true multi-texture terrain. **Triplanar**
  sampling (project on X/Y/Z and blend by normal) avoids stretching on the steep
  riverbanks — worth it here because the terrain has real slopes.

This is the higher-effort option; do it once the single-texture pass (3.1) proves
the pipeline.

### 3.3 Props & buildings

Primitive meshes (`Cuboid`, `Cylinder`, …) come with UVs, so the same trick works:
give the wood/stone/roof `matte()` materials in `Palette` a `base_color_texture`
(planks, cut stone, shingles). Because they're small and repeat-tiled, one 512² per
material is plenty. For crisp low-poly, prefer `nearest` sampling + small textures
or hand-painted atlases.

### 3.4 Water

The water plane (`map.rs:675`) is a good candidate for a scrolling normal map
(offset UVs over time in a system, or a tiny WGSL) plus some `metallic`/low
`perceptual_roughness` for a reflective sheen — cheap and high-impact.

---

## 4. Suggested order of work

| Step | Task | Effort | Payoff |
|------|------|--------|--------|
| 1 | Procedural limb walk cycle (§2A) | ~half day | Characters feel alive immediately |
| 2 | Repeat sampler + single ground detail texture (§3.0–3.1) | ~1–2 hrs | Terrain stops looking flat-shaded |
| 3 | Textures on props/buildings/water (§3.3–3.4) | ~half day | World reads as "built", not primitives |
| 4 | Attack/hit/idle procedural motions (§2A) | ~half day | Combat has feedback |
| 5 | Splat/triplanar terrain material (§3.2) | 1–2 days | Real biome surfaces |
| 6 | Migrate characters to skinned glTF (§2B) | multi-day + art | Production-quality animation |

Steps 1–4 need **no external art** and can be done right now against the existing
meshes. Steps 5–6 introduce the shader/art pipeline.

---

## 5. API cheat-sheet (Bevy 0.19.1, verified against installed crates)

- `AnimationGraph::from_clip(Handle<AnimationClip>) -> (AnimationGraph, AnimationNodeIndex)`
- `AnimationGraph::from_clips(iter) -> (AnimationGraph, Vec<AnimationNodeIndex>)`
- `AnimationPlayer::play(AnimationNodeIndex) -> &mut ActiveAnimation`
- `ActiveAnimation::repeat(&mut self) -> &mut Self`
- `AnimationGraphHandle(Handle<AnimationGraph>)` — component you insert on the player entity
- `GltfAssetLabel::Animation(usize)`, `GltfAssetLabel::Scene(usize)`, `.from_asset("file.glb")`
- `SceneRoot(Handle<Scene>)` — component to spawn a glTF scene
- `ImagePlugin { default_sampler: ImageSamplerDescriptor { address_mode_u/v/w: ImageAddressMode::Repeat, .. }, .. }`
- `StandardMaterial { base_color, base_color_texture, normal_map_texture, metallic_roughness_texture, perceptual_roughness, metallic, .. }`
- Vertex colours: `mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors)` — multiplied with `base_color` and `base_color_texture` at shading time.
