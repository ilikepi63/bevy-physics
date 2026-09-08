use bevy_physics_common::*;

pub struct ServerPlayer {
    pub id: PlayerId,
    pub name: String,
    pub class: Class,
    pub position: Vec3,
    /// Spawn point — the player is returned here on respawn.
    pub home: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub health: Health,
    pub resource: i32,
    pub shield: i32,
    /// Remaining cooldown per hotbar slot, in seconds.
    pub cooldowns: [f32; 3],
    /// Respawn countdown while dead (0 = alive).
    pub respawn: f32,
    pub latest_input: InputCommand,
    pub last_processed_input: u32,
}

impl ServerPlayer {
    pub fn new(id: PlayerId, name: String, class: Class, position: Vec3) -> Self {
        Self {
            id,
            name,
            class,
            position,
            home: position,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            health: Health::new(class.base_health()),
            resource: class.resource_max(),
            shield: 0,
            cooldowns: [0.0; 3],
            respawn: 0.0,
            latest_input: InputCommand::default(),
            last_processed_input: 0,
        }
    }

    pub fn take_damage(&mut self, amount: i32) -> i32 {
        // Absorb with the shield first.
        let absorbed = amount.min(self.shield);
        self.shield -= absorbed;
        let to_health = amount - absorbed;
        self.health.apply_damage(to_health);
        amount
    }
}
