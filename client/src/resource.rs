use bevy::{
    input::mouse::*,
    prelude::*,
};

#[derive(Default, Resource)]
pub struct MouseEventState {
    // pub mouse_motion_event_reader: MessageReader<MouseMotion>,
    // pub mouse_wheel_event_reader: MessageReader<MouseWheel>,
}


#[derive(Default)]
pub struct InputBindingPlugin;

impl Plugin for InputBindingPlugin {
    fn build(&self, app: &mut App) {
        app
            .init_resource::<InputBindings>()
            .add_systems(Update, update_input);
    }
}

#[derive(Debug, Default, Resource)]
pub struct InputBindings {
    movement: Vec2,
    look: Vec2,
    do_jump: bool,
    scroll: f32,
}

impl InputBindings {
    pub fn movement(&self) -> Vec2 { self.movement }
    pub fn look(&self) -> Vec2 { self.look }
    pub fn do_jump(&self) -> bool { self.do_jump }
    pub fn scroll(&self) -> f32 { self.scroll }
}


fn update_input(
    mut input: ResMut<InputBindings>,
    keyboard_input: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<MouseEventState>,
    mut motion_events: MessageReader<MouseMotion>,
    mut wheel_events: MessageReader<MouseWheel>,
) {
    input.movement = Vec2::ZERO;

    if keyboard_input.pressed(KeyCode::KeyW) {
        input.movement.y += 1.;
    }
    if keyboard_input.pressed(KeyCode::KeyS) {
        input.movement.y -= 1.;
    }
    if keyboard_input.pressed(KeyCode::KeyD) {
        input.movement.x += 1.;
    }
    if keyboard_input.pressed(KeyCode::KeyA) {
        input.movement.x -= 1.;
    }

    if input.movement.length_squared() != 0.0 {
        input.movement = input.movement.normalize();
    }

    input.do_jump = keyboard_input.just_pressed(KeyCode::Space);

    // input.look = Vec2::ZERO;
    // for event in motion_events.read() {
    //     input.look += event.delta;
    // }
    // input.look.y = -input.look.y;

    // input.scroll = 0.;
    // for event in wheel_events.read() {
    //     input.scroll -= event.y;
    // }
}
