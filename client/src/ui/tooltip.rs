use bevy::prelude::*;

#[derive(Message)]
pub struct TooltipState {
    title: String,
    description: String,
    shown: bool,
}

impl Default for TooltipState {
    fn default() -> Self {
        TooltipState {
            title: String::with_capacity(128),
            description: String::with_capacity(256),
            shown: false,
        }
    }
}

#[derive(Component)]
pub struct Tooltip;

pub fn setup_tooltip(commands: &mut Commands, asset_server: &Res<AssetServer>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(1.0),
                bottom: Val::Px(1.0),
                padding: UiRect::all(Val::Px(10.0)),
                flex_direction: FlexDirection::Column,
                ..Default::default()
            },
            BackgroundColor(Color::srgb(0.0, 0.0, 0.0)),
            Visibility::Hidden,
            Tooltip,
        ))
        .with_children(|parent| {
            parent.spawn((
                Text::new(""),
                TextFont {
                    font: asset_server.load("Rosela.ttf").into(),
                    font_size: FontSize::Px(18.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 1.0, 1.0)),
                Node {
                    flex_wrap: FlexWrap::Wrap,
                    ..Default::default()
                },
            ));

            parent.spawn((
                Text::new(""),
                TextFont {
                    font: asset_server.load("Rosela.ttf").into(),
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 1.0, 1.0)),
                Node {
                    max_width: Val::Px(200.0),
                    ..Default::default()
                },
            ));
        });
}

pub fn tooltip_events(
    mut tooltip: MessageReader<TooltipState>,
    mut ui_tooltip: Query<(&mut Visibility, &mut Node, &Children), With<Tooltip>>,
    mut text_query: Query<&mut Text>,
) {
    for event in tooltip.read() {
        for (mut visibility, _style, children) in &mut ui_tooltip {
            if event.shown {
                *visibility = Visibility::Visible;

                if let Ok(mut text) = text_query.get_mut(children[0]) {
                    text.0 = event.title.clone();
                }
                if let Ok(mut text) = text_query.get_mut(children[1]) {
                    text.0 = event.description.clone();
                }
            } else {
                *visibility = Visibility::Hidden;
            }
        }
    }
}

#[derive(Component)]
pub struct ShowsTooltip {
    pub title: String,
    pub description: String,
}

pub fn mouseover_system(
    mut interactions: Query<
        (&Interaction, &ShowsTooltip),
        (Changed<Interaction>, With<ShowsTooltip>),
    >,
    mut event_writer: MessageWriter<TooltipState>,
) {
    for (interaction, shows_tooltip) in &mut interactions {
        match *interaction {
            Interaction::Hovered => {
                event_writer.write(TooltipState {
                    title: shows_tooltip.title.clone(),
                    description: shows_tooltip.description.clone(),
                    shown: true,
                });
            }
            Interaction::None => {
                event_writer.write(TooltipState {
                    title: "".to_string(),
                    description: "".to_string(),
                    shown: false,
                });
            }
            _ => {}
        }
    }
}
