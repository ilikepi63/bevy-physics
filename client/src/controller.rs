use crate::character_controller::CharacterDirection;
use bevy::prelude::*;
use bevy_rapier3d::prelude::*;

pub struct CharacterControllerPlugin;

impl Plugin for CharacterControllerPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<MovementAction>()
            .add_systems(
                Update,
                (
                    keyboard_input,
                    gamepad_input,
                    debug_autowalk,
                    movement,
                    apply_controller_translation,
                )
                    .chain(),
            )
            // Vertical is resolved by the KCC's own collide-and-slide against
            // real colliders — the heightfield terrain outdoors and authored
            // meshes (dungeons, buildings) indoors. One path for both.
            .add_systems(PostUpdate, physics_grounding)
            .add_systems(Update, debug_log_position);
    }
}

#[derive(Message)]
pub enum MovementAction {
    Move(Vec2),
    Jump,
}

#[derive(Component)]
pub struct CharacterController;

#[derive(Component)]
pub struct Grounded;

#[derive(Component)]
pub struct MovementAcceleration(f32);

#[derive(Component)]
pub struct MovementDampingFactor(f32);

#[derive(Component)]
pub struct JumpImpulse(f32);

#[derive(Component)]
pub struct ControllerGravity(pub Vec3);

/// The character's own vertical velocity (gravity accumulation + jump impulse).
///
/// Deliberately *separate* from the `Velocity` component: Rapier's
/// `writeback_rigid_bodies` overwrites `Velocity` every physics step with the
/// kinematic body's position-derived value, which would clobber our integrated
/// fall/jump speed. Keeping it here isolates it from that writeback.
#[derive(Component, Default)]
pub struct VerticalVelocity(pub f32);

#[derive(Component)]
pub struct MaxSlopeAngle(f32);

#[derive(Bundle)]
pub struct CharacterControllerBundle {
    character_controller: CharacterController,
    rigid_body: RigidBody,
    collider: Collider,
    gravity: ControllerGravity,
    movement: MovementBundle,
    velocity: Velocity,
    vertical_velocity: VerticalVelocity,
    kinematic: KinematicCharacterController,
    active_collision_types: ActiveCollisionTypes,
    active_events: ActiveEvents,
}

#[derive(Bundle)]
pub struct MovementBundle {
    acceleration: MovementAcceleration,
    damping: MovementDampingFactor,
    jump_impulse: JumpImpulse,
    max_slope_angle: MaxSlopeAngle,
}

impl MovementBundle {
    pub const fn new(
        acceleration: f32,
        damping: f32,
        jump_impulse: f32,
        max_slope_angle: f32,
    ) -> Self {
        Self {
            acceleration: MovementAcceleration(acceleration),
            damping: MovementDampingFactor(damping),
            jump_impulse: JumpImpulse(jump_impulse),
            max_slope_angle: MaxSlopeAngle(max_slope_angle),
        }
    }
}

impl Default for MovementBundle {
    fn default() -> Self {
        Self::new(30.0, 0.9, 7.0, std::f32::consts::PI * 0.45)
    }
}

impl CharacterControllerBundle {
    pub fn new(collider: Collider, gravity: Vec3) -> Self {
        Self {
            character_controller: CharacterController,
            rigid_body: RigidBody::KinematicPositionBased,
            collider,
            gravity: ControllerGravity(gravity),
            movement: MovementBundle::default(),
            velocity: Velocity::default(),
            vertical_velocity: VerticalVelocity::default(),
            kinematic: KinematicCharacterController {
                up: Vec3::Y,
                offset: CharacterLength::Absolute(0.05),
                slide: true,
                // NOTE: autostep is deliberately disabled — on a terrain trimesh it
                // can pop the capsule violently upward at triangle seams. Snapping
                // keeps the character glued to slopes on the way down.
                autostep: None,
                snap_to_ground: Some(CharacterLength::Absolute(0.5)),
                max_slope_climb_angle: 50.0_f32.to_radians(),
                min_slope_slide_angle: 30.0_f32.to_radians(),
                ..default()
            },
            active_collision_types: ActiveCollisionTypes::default() | ActiveCollisionTypes::KINEMATIC_STATIC,
            active_events: ActiveEvents::COLLISION_EVENTS,
        }
    }

    pub fn with_movement(
        mut self,
        acceleration: f32,
        damping: f32,
        jump_impulse: f32,
        max_slope_angle: f32,
    ) -> Self {
        self.movement = MovementBundle::new(acceleration, damping, jump_impulse, max_slope_angle);
        self
    }
}

fn keyboard_input(
    mut movement_event_writer: MessageWriter<MovementAction>,
    keyboard_input: Res<ButtonInput<KeyCode>>,
    character_query: Query<&CharacterDirection>,
) {
    let up = keyboard_input.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]);
    let down = keyboard_input.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]);
    let left = keyboard_input.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]);
    let right = keyboard_input.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]);

    let char = character_query.single().unwrap();
    let char_forward = char.forward;
    let char_right = char.right;

    let horizontal = (right as i8 as f32 * char_right) - (left as i8 as f32 * char_right);
    let vertical = (up as i8 as f32 * char_forward) - (down as i8 as f32 * char_forward);

    let movement = horizontal + vertical;

    let direction = Vec2::new(movement.x, movement.z).clamp_length_max(1.0);

    if direction != Vec2::ZERO {
        movement_event_writer.write(MovementAction::Move(direction));
    }

    if keyboard_input.just_pressed(KeyCode::Space) {
        movement_event_writer.write(MovementAction::Jump);
    }
}

fn gamepad_input(
    mut movement_event_writer: MessageWriter<MovementAction>,
    gamepads: Query<&Gamepad>,
) {
    for gamepad in &gamepads {
        let stick = gamepad.left_stick();
        if stick != Vec2::ZERO {
            movement_event_writer.write(MovementAction::Move(stick.clamp_length_max(1.0)));
        }

        if gamepad.just_pressed(GamepadButton::South) {
            movement_event_writer.write(MovementAction::Jump);
        }
    }
}

/// Set the horizontal velocity directly from input (framerate-independent) and
/// trigger jumps. Idle input produces zero horizontal velocity. The vertical
/// axis (`linear.y`) is owned by [`terrain_vertical`].
fn movement(
    mut movement_event_reader: MessageReader<MovementAction>,
    move_res: Res<crate::MovementResource>,
    mut controllers: Query<(
        &JumpImpulse,
        &mut Velocity,
        &mut VerticalVelocity,
        Has<Grounded>,
        Option<&crate::auras::Auras>,
    )>,
) {
    let mut desired = Vec2::ZERO;
    let mut jump = false;
    for event in movement_event_reader.read() {
        match event {
            MovementAction::Move(direction) => desired += *direction,
            MovementAction::Jump => jump = true,
        }
    }
    desired = desired.clamp_length_max(1.0);

    for (jump_impulse, mut velocity, mut vertical_velocity, is_grounded, auras) in &mut controllers {
        // Slow/haste auras scale movement speed.
        let speed = move_res.speed * auras.map(|a| a.speed_multiplier()).unwrap_or(1.0);
        velocity.linear.x = desired.x * speed;
        velocity.linear.z = desired.y * speed;
        if jump && is_grounded {
            vertical_velocity.0 = jump_impulse.0;
        }
    }
}

/// Feed the requested motion to the kinematic character controller. We integrate
/// gravity into the vertical velocity and send the full 3D translation, so the
/// KCC's collide-and-slide walks the character over whatever collider is beneath
/// it — the heightfield terrain outdoors, authored meshes indoors. The grounded
/// reset happens after the physics step in [`physics_grounding`].
///
/// The overworld terrain uses a [`Collider::heightfield`] (not a trimesh) so
/// this collide-and-slide behaves: heightfields have continuous, well-defined
/// normals, so the capsule no longer launches off the ambiguous edge normals a
/// triangle-soup collider produces on steep faces (river banks).
fn apply_controller_translation(
    time: Res<Time>,
    mut controllers: Query<(
        &mut KinematicCharacterController,
        &Velocity,
        &mut VerticalVelocity,
        &ControllerGravity,
    )>,
) {
    let dt = time.delta_secs();
    for (mut controller, velocity, mut vertical_velocity, gravity) in &mut controllers {
        vertical_velocity.0 += gravity.0.y * dt;
        controller.translation = Some(Vec3::new(
            velocity.linear.x * dt,
            vertical_velocity.0 * dt,
            velocity.linear.z * dt,
        ));
    }
}

/// KCC-driven grounding: read Rapier's collide-and-slide result and use its
/// `grounded` flag to cancel downward velocity and toggle [`Grounded`]. Runs in
/// `PostUpdate`, after the physics step has produced the output.
fn physics_grounding(
    mut commands: Commands,
    mut query: Query<
        (Entity, &mut VerticalVelocity, &KinematicCharacterControllerOutput),
        With<CharacterController>,
    >,
) {
    for (entity, mut vertical_velocity, output) in &mut query {
        if output.grounded {
            // Standing/landed: cancel accumulated fall (keep upward jump speed).
            if vertical_velocity.0 < 0.0 {
                vertical_velocity.0 = 0.0;
            }
            commands.entity(entity).insert(Grounded);
        } else {
            commands.entity(entity).remove::<Grounded>();
        }
    }
}

// --- temporary verification helpers (gated by env vars) ---
fn debug_autowalk(mut writer: MessageWriter<MovementAction>) {
    if std::env::var("BEVYMMO_AUTOWALK").is_ok() {
        writer.write(MovementAction::Move(Vec2::new(1.0, 0.0)));
    }
}

fn debug_log_position(
    time: Res<Time>,
    mut acc: Local<f32>,
    query: Query<&Transform, With<crate::character_controller::Player>>,
) {
    if std::env::var("BEVYMMO_AUTOWALK").is_err() {
        return;
    }
    *acc += time.delta_secs();
    if *acc >= 0.5 {
        *acc = 0.0;
        if let Ok(t) = query.single() {
            // Feet rest at terrain surface + capsule half-height(0.5)+radius(0.4).
            let expected = crate::map::terrain_height(t.translation.x, t.translation.z) + 0.9;
            info!(
                "PLAYERPOS {:.2} {:.2} {:.2} | ground+0.9={:.2} dy={:.2}",
                t.translation.x, t.translation.y, t.translation.z, expected,
                t.translation.y - expected
            );
        }
    }
}
