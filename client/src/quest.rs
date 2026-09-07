//! A tiny quest system: a linear chain of "kill N of X" objectives shown in a
//! top-left quest log. Killing the bandits unlocks (and spawns) the ogre boss;
//! killing the ogre finishes the chain.

use bevy::prelude::*;

use crate::enemy::{spawn_large_monster, EnemyDied};

/// One kill objective.
pub struct Quest {
    pub title: String,
    pub description: String,
    /// Whether this objective counts boss kills (`true`) or trash kills (`false`).
    pub large: bool,
    pub needed: u32,
    pub current: u32,
}

impl Quest {
    fn is_complete(&self) -> bool {
        self.current >= self.needed
    }
}

/// The player's quest chain and progress through it.
#[derive(Resource)]
pub struct QuestLog {
    pub quests: Vec<Quest>,
    /// Index of the active quest; equals `quests.len()` when the chain is done.
    pub active: usize,
    ogre_spawned: bool,
}

impl Default for QuestLog {
    fn default() -> Self {
        Self {
            quests: vec![
                Quest {
                    title: "Cull the Defias".into(),
                    description: "Bandits have overrun the road to Goldshire. Thin their ranks.".into(),
                    large: false,
                    needed: 3,
                    current: 0,
                },
                Quest {
                    title: "The Ogre of Elwynn".into(),
                    description: "A hulking ogre answered the bandits' cries. Put it down.".into(),
                    large: true,
                    needed: 1,
                    current: 0,
                },
            ],
            active: 0,
            ogre_spawned: false,
        }
    }
}

#[derive(Component)]
struct QuestLogText;

pub struct QuestPlugin;

impl Plugin for QuestPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<QuestLog>()
            .add_systems(Startup, setup_quest_ui)
            .add_systems(Update, (advance_quests, update_quest_ui));
    }
}

fn setup_quest_ui(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(16.0),
                left: Val::Px(16.0),
                width: Val::Px(320.0),
                padding: UiRect::all(Val::Px(10.0)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
        ))
        .with_children(|p| {
            p.spawn((
                Text::new("Quest Log"),
                TextFont {
                    font: asset_server.load("Rosela.ttf").into(),
                    font_size: FontSize::Px(20.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.85, 0.3)),
                QuestLogText,
            ));
        });
}

/// Consume [`EnemyDied`] events, advance the active quest, and spawn the ogre
/// the moment the bandit quest is done.
fn advance_quests(
    mut died: MessageReader<EnemyDied>,
    mut log: ResMut<QuestLog>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for EnemyDied { large, .. } in died.read() {
        let active = log.active;
        let Some(quest) = log.quests.get_mut(active) else {
            continue; // chain already complete
        };

        // Only tally kills of the type this objective wants.
        if quest.large != *large {
            continue;
        }
        quest.current = (quest.current + 1).min(quest.needed);

        if quest.is_complete() {
            log.active += 1;

            // Completing the bandit quest summons the ogre for the next one.
            if log.active < log.quests.len() && log.quests[log.active].large && !log.ogre_spawned {
                spawn_large_monster(&mut commands, &mut meshes, &mut materials, 8.0, -28.0);
                log.ogre_spawned = true;
            }
        }
    }
}

fn update_quest_ui(
    log: Res<QuestLog>,
    mut text: Query<&mut Text, With<QuestLogText>>,
) {
    if !log.is_changed() {
        return;
    }
    let Ok(mut text) = text.single_mut() else {
        return;
    };

    let body = if let Some(quest) = log.quests.get(log.active) {
        format!(
            "Quest Log\n\n{}\n{}\nProgress: {}/{}",
            quest.title, quest.description, quest.current, quest.needed
        )
    } else {
        "Quest Log\n\nAll quests complete!\nElwynn Forest is safe... for now.".to_string()
    };

    *text = Text::new(body);
}
