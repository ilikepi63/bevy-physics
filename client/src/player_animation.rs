//! Drives the player glTF character's animations
//! (`Meshy_AI_Meshy_Merged_Animations.glb`).
//!
//! We build an [`AnimationGraph`] from every clip (node index == glTF clip
//! index) and pick one each frame with the following priority:
//!
//!   1. Casting  — while the player has a [`Casting`] component (the Q fireball's
//!      2s channel), play the lean-forward cast clip.
//!   2. Release  — a one-shot upright clip fired when the cast completes
//!      (`CastSpellFire` for the fireball), held for [`RELEASE_LEN`].
//!   3. Attacking — a one-shot sword "cut" clip triggered by pressing R, held
//!      for [`ATTACK_LEN`].
//!   4. Locomotion — running / walking by horizontal speed, otherwise a looping
//!      breathing idle when stationary.
//!
//! Clip indices (order in the glTF file):
//!   0  = baselayer (rest/T-pose)      6  = <uuid> upright   (release)
//!   1  = Running                      7  = <uuid> upright   (2.0s)
//!   2  = Walking                      8  = Archery_Shot_1
//!   3  = <uuid> lean-forward (cast)   9  = Long_Breathe_and_Look_Around (idle)
//!   4  = <uuid> (0.07s)               10 = Sword_Parry (attack)
//!   5  = <uuid> lean-forward (3.0s)

use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::animation::AnimationPlayer;
use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;

use crate::{
    character_controller::Player,
    spells::{Casting, CastSpellFire},
};

const MODEL: &str = "Meshy_AI_Meshy_Merged_Animations.glb";
/// Horizontal speed (m/s) above which we play the run cycle.
const RUN_SPEED: f32 = 2.5;
/// Horizontal speed (m/s) above which we play the walk cycle.
const WALK_SPEED: f32 = 0.3;
/// How long the one-shot attack clip holds before locomotion resumes.
/// Clip 3 (the weapon-swing / "fighting" clip) is 3.0s; hold a snappy slice.
const ATTACK_LEN: f32 = 1.2;
/// How long the one-shot spell-release clip holds after the fireball fires.
const RELEASE_LEN: f32 = 1.5;
/// glTF clip id whose `CastSpellFire` should trigger the release animation
/// (the Q fireball; the R melee uses id "a" and its own attack clip).
const FIREBALL_SPELL_ID: &str = "s";

#[derive(Resource)]
struct PlayerAnimations {
    graph: Handle<AnimationGraph>,
    /// Looping breathing idle, played while stationary.
    stand: AnimationNodeIndex,
    walking: AnimationNodeIndex,
    running: AnimationNodeIndex,
    /// Attack — one-shot on R.
    attack: AnimationNodeIndex,
    /// Lean-forward channel — held while a `Casting` is in progress.
    cast: AnimationNodeIndex,
    /// Upright discharge — one-shot when the cast fires.
    release: AnimationNodeIndex,
    /// All clips, indexed by glTF clip number (for the debug cycler).
    clips: Vec<AnimationNodeIndex>,
}

/// Clip names by glTF index, for the debug cycler's log output.
const CLIP_NAMES: [&str; 11] = [
    "0 baselayer",
    "1 Running",
    "2 Walking",
    "3 <uuid>",
    "4 <uuid 0.07s>",
    "5 <uuid>",
    "6 <uuid>",
    "7 <uuid>",
    "8 Archery_Shot_1",
    "9 Long_Breathe_and_Look_Around",
    "10 Sword_Parry",
];

pub struct PlayerAnimationPlugin;

impl Plugin for PlayerAnimationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, build_graph)
            .add_systems(Update, (attach_player, drive_animation, debug_clip_cycle));
    }
}

/// Whether the debug clip cycler is active (either env var enables it).
fn anim_debug() -> bool {
    std::env::var("BEVYMMO_ANIMDEBUG").is_ok() || std::env::var("BEVYMMO_ANIMCLIP").is_ok()
}

/// DEBUG: with `BEVYMMO_ANIMDEBUG=1`, force-play a single clip and cycle through
/// them with `[` / `]` (logging the index + name), so unnamed clips can be
/// identified live. Pair with `BEVYMMO_FREEZE_FACING=1` to keep the character
/// facing the camera. Takes over clip selection from `drive_animation`.
fn debug_clip_cycle(
    keys: Res<ButtonInput<KeyCode>>,
    anims: Res<PlayerAnimations>,
    mut idx: Local<usize>,
    mut started: Local<bool>,
    mut players: Query<&mut AnimationPlayer>,
) {
    if !anim_debug() {
        return;
    }
    // On first run, seed the index from BEVYMMO_ANIMCLIP (for scripted surveys).
    if !*started {
        if let Ok(v) = std::env::var("BEVYMMO_ANIMCLIP") {
            if let Ok(n) = v.trim().parse::<usize>() {
                *idx = n.min(anims.clips.len().saturating_sub(1));
            }
        }
    }
    let mut changed = !*started;
    if keys.just_pressed(KeyCode::BracketRight) {
        *idx = (*idx + 1) % anims.clips.len();
        changed = true;
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        *idx = (*idx + anims.clips.len() - 1) % anims.clips.len();
        changed = true;
    }
    if !changed {
        return;
    }
    *started = true;
    info!("[anim-debug] clip {}", CLIP_NAMES.get(*idx).copied().unwrap_or("?"));
    if let Some(&node) = anims.clips.get(*idx) {
        for mut player in &mut players {
            player.stop_all();
            player.play(node).repeat();
        }
    }
}

/// Build the animation graph from every clip (node[i] == glTF clip i).
fn build_graph(
    asset_server: Res<AssetServer>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut commands: Commands,
) {
    let (graph, nodes) = AnimationGraph::from_clips(
        (0..=10)
            .map(|i| asset_server.load(GltfAssetLabel::Animation(i).from_asset(MODEL)))
            .collect::<Vec<_>>(),
    );
    commands.insert_resource(PlayerAnimations {
        graph: graphs.add(graph),
        stand: nodes[9],
        walking: nodes[2],
        running: nodes[1],
        attack: nodes[3],
        cast: nodes[3],
        release: nodes[6],
        clips: nodes,
    });
}

/// When Bevy spawns the glTF armature it adds an `AnimationPlayer`; give it our
/// graph and start the breathing idle.
fn attach_player(
    mut commands: Commands,
    anims: Res<PlayerAnimations>,
    mut players: Query<(Entity, &mut AnimationPlayer), Added<AnimationPlayer>>,
) {
    for (entity, mut player) in &mut players {
        commands
            .entity(entity)
            .insert(AnimationGraphHandle(anims.graph.clone()));
        player.play(anims.stand).repeat();
    }
}

/// Select the clip each frame from cast / release / attack / movement state.
fn drive_animation(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    anims: Res<PlayerAnimations>,
    mut fire_events: MessageReader<CastSpellFire>,
    mut prev_pos: Local<Option<Vec3>>,
    mut attack_remaining: Local<f32>,
    mut release_remaining: Local<f32>,
    mut current: Local<Option<AnimationNodeIndex>>,
    player: Query<(&Transform, Option<&Casting>), With<Player>>,
    mut players: Query<&mut AnimationPlayer>,
) {
    // The debug clip cycler owns the AnimationPlayer when active.
    if anim_debug() {
        return;
    }

    let Ok((transform, casting)) = player.single() else {
        return;
    };

    let dt = time.delta_secs().max(1e-4);

    // Tick down the one-shot timers.
    if *attack_remaining > 0.0 {
        *attack_remaining -= dt;
    }
    if *release_remaining > 0.0 {
        *release_remaining -= dt;
    }

    // Retrigger the attack one-shot on R.
    if keys.just_pressed(KeyCode::KeyR) {
        *attack_remaining = ATTACK_LEN;
    }
    // Trigger the release one-shot when the fireball actually fires.
    for fire in fire_events.read() {
        if fire.id == FIREBALL_SPELL_ID {
            *release_remaining = RELEASE_LEN;
        }
    }

    // Estimate horizontal speed from the change in position.
    let pos = transform.translation;
    let previous = prev_pos.unwrap_or(pos);
    *prev_pos = Some(pos);
    let horizontal = Vec2::new(pos.x - previous.x, pos.z - previous.z).length() / dt;

    // Priority: cast > release > attack > locomotion. (No jump clip exists, so
    // airborne falls through to speed-based selection.)
    let desired = if casting.is_some() {
        anims.cast
    } else if *release_remaining > 0.0 {
        anims.release
    } else if *attack_remaining > 0.0 {
        anims.attack
    } else if horizontal > RUN_SPEED {
        anims.running
    } else if horizontal > WALK_SPEED {
        anims.walking
    } else {
        anims.stand
    };

    // Only (re)issue when the target changes — this lets one-shot clips (attack,
    // release) run to their end and hold the final frame instead of restarting
    // every frame once `is_playing_animation` reports them finished.
    if *current == Some(desired) {
        return;
    }
    *current = Some(desired);

    // Looping states repeat; one-shots (attack, release) play through once.
    let repeat = desired == anims.running
        || desired == anims.walking
        || desired == anims.stand
        || desired == anims.cast;
    for mut player in &mut players {
        player.stop_all();
        let active = player.play(desired);
        if repeat {
            active.repeat();
        }
    }
}
