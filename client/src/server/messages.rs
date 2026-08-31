use super::movement::Movement;
use bevy::prelude::*;


#[derive(Message)]
pub enum ClientMessages {
    Movement(Movement),
}

#[derive(Message)]
pub enum ServerMessages {
    Movement(Movement),
}
