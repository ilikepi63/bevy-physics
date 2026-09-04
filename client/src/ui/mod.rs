use bevy::prelude::*;

use self::{
    action_bar::setup_action_bar,
    cast_bar::{
        setup_cast_bar, update_cast_bar, update_cast_bar_invisible, update_cast_bar_visible,
    },
    tooltip::{mouseover_system, setup_tooltip, tooltip_events, TooltipState},
};

mod action_bar;
mod cast_bar;
mod tooltip;

static BUTTON_SIZE: f32 = 30.0;

#[derive(Component)]
pub struct RootNode;

fn setup_ui(mut commands: Commands, asset_server: Res<AssetServer>) {
    // root node
    commands
        .spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::End,
                ..default()
            },
            RootNode,
        ))
        .with_children(|parent| setup_action_bar(parent, &asset_server));

    setup_tooltip(&mut commands, &asset_server);
    setup_crosshair(&mut commands);
}

#[derive(Component)]
pub struct Crosshair;

/// A simple screen-centred "+" crosshair, built from a horizontal and a vertical
/// bar. Purely decorative — it carries no `Interaction`, so it never intercepts
/// mouse input used for camera control or ability targeting.
fn setup_crosshair(commands: &mut Commands) {
    const ARM: f32 = 14.0; // length of each crosshair arm (px)
    const THICK: f32 = 2.0; // bar thickness (px)
    let color = Color::srgba(1.0, 1.0, 1.0, 0.85);

    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            Crosshair,
        ))
        .with_children(|parent| {
            // Wrapper the size of the crosshair so the two bars can be centred
            // over one another.
            parent
                .spawn(Node {
                    width: Val::Px(ARM),
                    height: Val::Px(ARM),
                    position_type: PositionType::Relative,
                    ..default()
                })
                .with_children(|c| {
                    // Horizontal bar.
                    c.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            top: Val::Px((ARM - THICK) / 2.0),
                            left: Val::Px(0.0),
                            width: Val::Px(ARM),
                            height: Val::Px(THICK),
                            ..default()
                        },
                        BackgroundColor(color),
                    ));
                    // Vertical bar.
                    c.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px((ARM - THICK) / 2.0),
                            top: Val::Px(0.0),
                            width: Val::Px(THICK),
                            height: Val::Px(ARM),
                            ..default()
                        },
                        BackgroundColor(color),
                    ));
                });
        });
}

pub struct UIPlugin;

impl Plugin for UIPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<TooltipState>();
        app.add_systems(Startup, (setup_ui, setup_cast_bar));

        app.add_systems(
            Update,
            (
                tooltip_events,
                mouseover_system,
                update_cast_bar,
                update_cast_bar_visible,
                update_cast_bar_invisible,
            ),
        );
    }
}
