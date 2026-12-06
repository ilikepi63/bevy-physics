//! Skinned character models (Quaternius Universal Base Characters + Bestiary
//! monsters) driven by the Universal Animation Library clips baked into each
//! GLB (see `scripts/build_characters.py`). Every model shares the same
//! UE-mannequin skeleton and the same clip names, so one small state picker
//! drives players, remotes and enemies alike.

use fyrox::{
    asset::manager::ResourceManager,
    core::{
        algebra::{Quaternion, UnitQuaternion, Vector3},
        futures::executor::block_on,
        pool::Handle,
    },
    graph::SceneGraph,
    resource::model::{Model, ModelResource, ModelResourceExtension},
    scene::{animation::AnimationPlayer, node::Node, Scene},
};

use bevy_physics_common as proto;

// Clip names as exported (Fyrox keeps glTF animation names verbatim).
pub const IDLE: &str = "Idle_Loop";
pub const RUN: &str = "Jog_Fwd_Loop";
pub const SPRINT: &str = "Sprint_Loop";
pub const ATTACK: &str = "Sword_Attack";
pub const CAST: &str = "Spell_Simple_Idle_Loop";
pub const RELEASE: &str = "Spell_Simple_Shoot";
pub const HIT: &str = "Hit_Chest";
pub const DEATH: &str = "Death01";
pub const JUMP: &str = "Jump_Loop";

/// Playback speed per clip (Sword_Attack is 1.5 s raw — too slow for combat).
fn clip_speed(clip: &str) -> f32 {
    match clip {
        ATTACK => 1.5,
        _ => 1.0,
    }
}

/// Clips that hold their last frame instead of looping.
fn clip_loops(clip: &str) -> bool {
    !matches!(clip, ATTACK | RELEASE | HIT | DEATH)
}

/// A weapon socket: the bone it hangs off and the weapon's local pose relative
/// to it (glTF joint space). Fitted in Blender against the base body's rest
/// pose — grip in the right fist, blade forward / sheathed diagonally across
/// the back, handle over the right shoulder.
struct Socket {
    bone: &'static str,
    pos: [f32; 3],
    /// Quaternion as glTF stores it: [x, y, z, w].
    rot: [f32; 4],
}

const HAND_SOCKET: Socket = Socket {
    bone: "hand_r",
    pos: [-0.0295, 0.0695, 0.1004],
    rot: [0.5, -0.5, -0.5, 0.5],
};

const BACK_SOCKET: Socket = Socket {
    bone: "spine_03",
    pos: [-0.16, 0.146, -0.1479],
    rot: [0.02596, 0.10998, -0.96702, 0.22828],
};

/// Planar speed (m/s) above which a replicated actor plays its run cycle.
const RUN_THRESHOLD: f32 = 0.6;

/// All loaded model resources (each instantiated per actor).
#[derive(Default, Debug)]
pub struct ActorModels {
    male: Option<ModelResource>,
    imp: Option<ModelResource>,
    puglin: Option<ModelResource>,
    dummy: Option<ModelResource>,
    sword: Option<ModelResource>,
    pub coins: Option<ModelResource>,
    pub potion: Option<ModelResource>,
}

fn load(rm: &ResourceManager, path: &str) -> Option<ModelResource> {
    match block_on(rm.request::<Model>(path)) {
        Ok(m) => Some(m),
        Err(e) => {
            fyrox::core::log::Log::warn(format!("[actors] {path} failed to load: {e:?}"));
            None
        }
    }
}

impl ActorModels {
    pub fn load(rm: &ResourceManager) -> Self {
        Self {
            male: load(rm, "data/characters/player_male.glb"),
            imp: load(rm, "data/characters/imp.glb"),
            puglin: load(rm, "data/characters/puglin.glb"),
            dummy: load(rm, "data/props/dummy.glb"),
            sword: load(rm, "data/props/sword.glb"),
            coins: load(rm, "data/props/coins.glb"),
            potion: load(rm, "data/props/potion.glb"),
        }
    }

    /// Every class uses the male base body for now.
    pub fn for_class(&self, _class: proto::Class) -> Option<&ModelResource> {
        self.male.as_ref()
    }

    /// The weapon a class carries (every class has the sword for now).
    pub fn weapon_for_class(&self, _class: proto::Class) -> Option<&ModelResource> {
        self.sword.as_ref()
    }

    /// Model + base scale (normalising each model's authored height so that
    /// `kind.scale() == 1` reads like the old 1.8 m box).
    pub fn for_enemy(&self, kind: proto::EnemyKind) -> Option<(&ModelResource, f32)> {
        use proto::EnemyKind::*;
        match kind {
            Dummy => self.dummy.as_ref().map(|m| (m, 1.0)),
            Grunt | Runner => self.puglin.as_ref().map(|m| (m, 1.9)),
            _ => self.imp.as_ref().map(|m| (m, 1.25)),
        }
    }
}

/// A weapon instance re-parented between the hand and back sockets.
#[derive(Debug)]
struct Weapon {
    node: Handle<Node>,
    hand: Handle<Node>,
    back: Handle<Node>,
    sheathed: bool,
}

fn place(scene: &mut Scene, node: Handle<Node>, bone: Handle<Node>, socket: &Socket) {
    scene.graph.link_nodes(node, bone);
    let [x, y, z, w] = socket.rot;
    let t = scene.graph[node].local_transform_mut();
    t.set_position(Vector3::from(socket.pos));
    t.set_rotation(UnitQuaternion::from_quaternion(Quaternion::new(w, x, y, z)));
}

/// One instantiated, animated model.
#[derive(Debug)]
pub struct Actor {
    pub root: Handle<Node>,
    anim: Handle<Node>,
    /// Clip currently enabled ("" forces a restart on the next `play`).
    clip: &'static str,
    /// One-shot clip overriding the base state, and its remaining time.
    one_shot: Option<(&'static str, f32)>,
    /// Replicated actors: latest snapshot pose to smooth toward.
    pub target: Vector3<f32>,
    pub target_yaw: Option<f32>,
    /// Smoothed planar speed, measured from the follow motion.
    pub speed: f32,
    weapon: Option<Weapon>,
}

impl Actor {
    pub fn spawn(
        scene: &mut Scene,
        model: &ModelResource,
        pos: Vector3<f32>,
        yaw: f32,
        scale: f32,
    ) -> Self {
        let root = model.instantiate(scene);
        let t = scene.graph[root].local_transform_mut();
        t.set_position(pos);
        t.set_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw));
        t.set_scale(Vector3::repeat(scale));
        // Search only this instance's subtree — every actor has its own player.
        let anim = scene
            .graph
            .find(root, &mut |n: &Node| n.cast::<AnimationPlayer>().is_some())
            .map(|(h, _)| h)
            .unwrap_or_default();
        Self {
            root,
            anim,
            clip: "",
            one_shot: None,
            target: pos,
            target_yaw: Some(yaw),
            speed: 0.0,
            weapon: None,
        }
    }

    /// Wrap a plain (unanimated) node, e.g. a fallback box when a model is missing.
    pub fn from_node(root: Handle<Node>, pos: Vector3<f32>) -> Self {
        Self {
            root,
            anim: Handle::NONE,
            clip: "",
            one_shot: None,
            target: pos,
            target_yaw: None,
            speed: 0.0,
            weapon: None,
        }
    }

    /// Give the actor a weapon, drawn (in the right hand). No-op if the model
    /// lacks the socket bones (e.g. a fallback box).
    pub fn attach_weapon(&mut self, scene: &mut Scene, model: &ModelResource) {
        let bone = |scene: &Scene, name| {
            scene.graph.find_by_name(self.root, name).map(|(h, _)| h)
        };
        let (Some(hand), Some(back)) = (bone(scene, HAND_SOCKET.bone), bone(scene, BACK_SOCKET.bone))
        else {
            return;
        };
        let node = model.instantiate(scene);
        place(scene, node, hand, &HAND_SOCKET);
        self.weapon = Some(Weapon { node, hand, back, sheathed: false });
    }

    /// Move the weapon between the hand (drawn) and the back (sheathed).
    pub fn set_sheathed(&mut self, scene: &mut Scene, sheathed: bool) {
        if let Some(w) = &mut self.weapon {
            if w.sheathed != sheathed {
                w.sheathed = sheathed;
                let (bone, socket) = if sheathed {
                    (w.back, &BACK_SOCKET)
                } else {
                    (w.hand, &HAND_SOCKET)
                };
                place(scene, w.node, bone, socket);
            }
        }
    }

    /// Play a one-shot clip for `secs`, restarting it if already playing.
    pub fn trigger(&mut self, clip: &'static str, secs: f32) {
        self.one_shot = Some((clip, secs));
        self.clip = "";
    }

    /// Currently enabled clip + whether the weapon is sheathed (driver probe).
    pub fn debug_state(&self) -> (&'static str, Option<bool>) {
        (self.clip, self.weapon.as_ref().map(|w| w.sheathed))
    }

    pub fn one_shot_active(&self) -> bool {
        self.one_shot.is_some()
    }

    /// Advance one-shot timers and enable `base` (or the active one-shot).
    pub fn animate(&mut self, scene: &mut Scene, dt: f32, base: &'static str) {
        let mut want = base;
        if let Some((clip, left)) = &mut self.one_shot {
            *left -= dt;
            if *left > 0.0 {
                want = *clip;
            } else {
                self.one_shot = None;
            }
        }
        self.play(scene, want);
    }

    fn play(&mut self, scene: &mut Scene, clip: &'static str) {
        if clip == self.clip || self.anim.is_none() {
            return;
        }
        self.clip = clip;
        if let Some(player) = scene.graph[self.anim].cast_mut::<AnimationPlayer>() {
            for anim in player.animations_mut().get_value_mut_and_mark_modified().iter_mut() {
                let on = anim.name() == clip;
                anim.set_enabled(on);
                if on {
                    anim.set_loop(clip_loops(clip));
                    anim.set_speed(clip_speed(clip));
                    anim.rewind();
                }
            }
        }
    }

    /// Smooth a replicated actor toward its snapshot pose (20 Hz → per frame),
    /// measuring planar speed and facing the motion when no yaw is given.
    pub fn follow(&mut self, scene: &mut Scene, dt: f32) {
        let a = (dt * 12.0).min(1.0);
        let cur = scene.graph[self.root].local_transform().position().get_value_ref().clone();
        let next = cur + (self.target - cur) * a;
        let step = Vector3::new(next.x - cur.x, 0.0, next.z - cur.z);
        if dt > 0.0 {
            let inst = step.norm() / dt;
            self.speed += (inst - self.speed) * (dt * 8.0).min(1.0);
        }
        let t = scene.graph[self.root].local_transform_mut();
        t.set_position(next);
        let yaw = self
            .target_yaw
            .or_else(|| (step.norm() > 1e-3).then(|| step.x.atan2(step.z)));
        if let Some(yaw) = yaw {
            t.set_rotation(UnitQuaternion::from_axis_angle(&Vector3::y_axis(), yaw));
        }
    }

    /// Run/idle from the measured follow speed.
    pub fn locomotion(&self, fast: bool) -> &'static str {
        if self.speed > RUN_THRESHOLD {
            if fast {
                SPRINT
            } else {
                RUN
            }
        } else {
            IDLE
        }
    }
}
