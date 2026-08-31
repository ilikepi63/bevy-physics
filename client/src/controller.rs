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
                    update_grounded,
                    apply_gravity,
                    movement,
                    apply_movement_damping,
                )
                    .chain(),
            );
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
    damping: Damping,
    gravity_scale: GravityScale,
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
            damping: Damping { linear_damping: 0.0, angular_damping: 0.0 },
            gravity_scale: GravityScale(1.0),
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

fn update_grounded(
    mut commands: Commands,
    query: Query<(Entity, &Transform), With<CharacterController>>,
    rapier_context: ReadRapierContext,
) {
    let Ok(context) = rapier_context.single() else {
        return;
    };

    for (entity, transform) in &query {
        // Cast a short ray straight down from the character's origin. If it hits
        // any collider (other than itself) within reach, we consider it grounded.
        let filter = QueryFilter::default().exclude_collider(entity);
        let is_grounded = context
            .cast_ray(
                transform.translation,
                Vec3::NEG_Y,
                1.2,
                true,
                filter,
            )
            .is_some();

        if is_grounded {
            commands.entity(entity).insert(Grounded);
        } else {
            commands.entity(entity).remove::<Grounded>();
        }
    }
}

fn movement(
    time: Res<Time>,
    mut movement_event_reader: MessageReader<MovementAction>,
    mut controllers: Query<(
        &MovementAcceleration,
        &JumpImpulse,
        &mut Velocity,
        Has<Grounded>,
    )>,
) {
    let delta_time = time.delta_secs();

    for event in movement_event_reader.read() {
        for (movement_acceleration, jump_impulse, mut velocity, is_grounded) in
            &mut controllers
        {
            match event {
                MovementAction::Move(direction) => {
                    velocity.linear.x += direction.x * movement_acceleration.0 * delta_time;
                    velocity.linear.z += direction.y * movement_acceleration.0 * delta_time;
                }
                MovementAction::Jump => {
                    if is_grounded {
                        velocity.linear.y = jump_impulse.0;
                    }
                }
            }
        }
    }
}

fn apply_gravity(
    time: Res<Time>,
    mut controllers: Query<(&ControllerGravity, &mut Velocity)>,
) {
    let delta_time = time.delta_secs();

    for (gravity, mut velocity) in &mut controllers {
        velocity.linear += gravity.0 * delta_time;
    }
}

fn apply_movement_damping(mut query: Query<(&MovementDampingFactor, &mut Velocity)>) {
    for (damping_factor, mut velocity) in &mut query {
        velocity.linear.x *= damping_factor.0;
        velocity.linear.z *= damping_factor.0;
    }
}
