// use bevy_healu
use bevy::prelude::*;

use crate::character_controller::Player;

#[derive(Component)]
pub struct Health {
    pub max: u32,
    pub current: u32,
}

/// Despawn anything that has been reduced to 0 HP — except the player. The
/// player entity is assumed to always exist by input/camera/spell systems (they
/// `single()` it), so despawning it would panic those. A proper death/respawn
/// flow is future work; for now the player simply survives at 0 HP.
pub fn health_system(
    mut commands: Commands,
    entities: Query<(Entity, &Health), Without<Player>>,
) {
    for (entity, health) in entities.iter() {
        if health.current == 0 {
            commands.entity(entity).try_despawn();
        }
    }
}
