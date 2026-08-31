use bevy::prelude::*;

use super::{tooltip::ShowsTooltip, BUTTON_SIZE};

fn spawn_action_bar_button(
    parent: &mut ChildSpawnerCommands,
    button: &str,
    tooltip: ShowsTooltip,
    asset_server: &Res<AssetServer>,
) {
    parent
        .spawn((
            Node {
                width: Val::Px(BUTTON_SIZE),
                height: Val::Px(BUTTON_SIZE),
                margin: UiRect::all(Val::Px(1.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..Default::default()
            },
            BackgroundColor(Color::srgb(0.0, 0.0, 0.0)),
            tooltip,
            Interaction::Hovered,
        ))
        .with_children(|parent| {
            parent.spawn((
                Text::new(String::from(button)),
                TextFont {
                    font: asset_server.load("Rosela.ttf").into(),
                    font_size: FontSize::Px(18.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 1.0, 1.0)),
            ));
        });
}

pub fn setup_action_bar(parent: &mut ChildSpawnerCommands, asset_server: &Res<AssetServer>) {
    parent
        .spawn(Node {
            border: UiRect::all(Val::Px(2.)),
            flex_direction: FlexDirection::Row,
            ..default()
        })
        .with_children(|parent| {
            spawn_action_bar_button(parent, "R", ShowsTooltip { title: "Attack".to_string(), description: "Attack the target, causing 100% weapon damage".to_string() }, asset_server);
            spawn_action_bar_button(parent, "Q", ShowsTooltip { title: "Cast Spell".to_string(), description: "Cast a spell that moves outward from the caster, causing 100% spell damage to the first target it hits.".to_string() }, asset_server);
        });
}
