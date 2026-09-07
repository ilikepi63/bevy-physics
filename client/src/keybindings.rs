//! Data-driven keybindings: map keyboard keys to spells. Instead of hard-coding
//! "Q casts fireball, R melees", the mapping lives in the [`Keybindings`]
//! resource, so keys can be rebound at runtime (e.g. from a settings menu) by
//! mutating the resource.

use std::collections::HashMap;
use std::time::Duration;

use bevy::prelude::*;

use crate::spells::{CastSpellInit, CastTime};

/// A spell attached to a key.
#[derive(Clone)]
pub struct SpellBinding {
    pub spell_id: String,
    pub cast_time: CastTime,
    pub damage: u32,
}

impl SpellBinding {
    pub fn new(spell_id: &str, cast_time: CastTime, damage: u32) -> Self {
        Self {
            spell_id: spell_id.to_string(),
            cast_time,
            damage,
        }
    }
}

/// The active key -> spell map.
#[derive(Resource)]
pub struct Keybindings {
    pub binds: HashMap<KeyCode, SpellBinding>,
}

impl Default for Keybindings {
    fn default() -> Self {
        let mut binds = HashMap::new();
        // Fireball on Q (2s cast), basic melee on R (instant).
        binds.insert(
            KeyCode::KeyQ,
            SpellBinding::new("s", CastTime::Duration(Duration::from_secs(2)), 10),
        );
        binds.insert(KeyCode::KeyR, SpellBinding::new("a", CastTime::Instant, 10));
        Self { binds }
    }
}

impl Keybindings {
    /// Attach (or replace) the spell bound to `key`.
    pub fn bind(&mut self, key: KeyCode, binding: SpellBinding) {
        self.binds.insert(key, binding);
    }

    /// Remove any spell bound to `key`.
    pub fn unbind(&mut self, key: KeyCode) {
        self.binds.remove(&key);
    }
}

/// Fire the bound spell whenever its key is pressed this frame.
fn cast_from_keybindings(
    keys: Res<ButtonInput<KeyCode>>,
    bindings: Res<Keybindings>,
    mut spell_writer: MessageWriter<CastSpellInit>,
) {
    for (key, binding) in bindings.binds.iter() {
        if keys.just_pressed(*key) {
            spell_writer.write(CastSpellInit {
                spell_id: binding.spell_id.clone(),
                cast_time: binding.cast_time,
                damage: binding.damage,
                apply_auras: vec![],
            });
        }
    }
}

pub struct KeybindingsPlugin;

impl Plugin for KeybindingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Keybindings>()
            .add_systems(Update, cast_from_keybindings);
    }
}
