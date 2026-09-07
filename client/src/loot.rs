//! Loot system.
//!
//! When an enemy dies it drops a lootable container at the corpse. When the
//! player *looks at* a container within range (crosshair roughly on it), a
//! prompt appears; pressing `E` opens a window listing everything inside, and
//! `E` again takes it all into the [`Inventory`] (`Esc` closes without taking).

use std::collections::HashMap;

use bevy::prelude::*;

use crate::{character_controller::Player, enemy::EnemyDied, health_bars::PrimaryCamera};

/// How far the player can be from a container to loot it.
const INTERACT_RANGE: f32 = 6.0;
/// How centred on the crosshair the container must be (dot of view dir vs dir to
/// container); ~0.93 ≈ within ~21°.
const LOOK_DOT: f32 = 0.93;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Gold,
    Leather,
    Cloth,
    OgreTooth,
}

/// Stable display order for the UIs.
const ITEM_ORDER: [ItemKind; 4] = [
    ItemKind::Gold,
    ItemKind::Leather,
    ItemKind::Cloth,
    ItemKind::OgreTooth,
];

impl ItemKind {
    fn name(self) -> &'static str {
        match self {
            ItemKind::Gold => "Gold",
            ItemKind::Leather => "Leather",
            ItemKind::Cloth => "Linen Cloth",
            ItemKind::OgreTooth => "Ogre Tooth",
        }
    }
}

/// The player's collected loot (running totals).
#[derive(Resource, Default)]
pub struct Inventory {
    pub items: HashMap<ItemKind, u32>,
}

/// A lootable object in the world (a fallen enemy's spoils).
#[derive(Component)]
pub struct LootContainer {
    pub items: Vec<(ItemKind, u32)>,
    bob: f32,
    base_y: f32,
}

/// The container the player is currently looking at (if any).
#[derive(Resource, Default)]
struct LootTarget(Option<Entity>);

/// The open loot window, if any.
#[derive(Resource, Default)]
struct LootWindow {
    open: bool,
    container: Option<Entity>,
}

/// Tiny dependency-free xorshift RNG for loot rolls.
#[derive(Resource)]
struct LootRng(u64);

impl LootRng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x.max(1);
        self.0
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next() % (hi - lo + 1) as u64) as u32
    }
    fn chance(&mut self, p: f32) -> bool {
        (self.next() % 1000) as f32 / 1000.0 < p
    }
}

pub struct LootPlugin;

impl Plugin for LootPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Inventory>()
            .init_resource::<LootTarget>()
            .init_resource::<LootWindow>()
            .insert_resource(LootRng(0x9E37_79B9_7F4A_7C15))
            .add_systems(Startup, setup_loot_ui)
            .add_systems(
                Update,
                (
                    drop_loot,
                    debug_spawn_loot,
                    animate_loot,
                    target_loot,
                    loot_interact,
                    update_loot_ui,
                    update_inventory_ui,
                ),
            );
    }
}

/// Roll a loot table when an enemy dies and spawn a container for it.
fn drop_loot(
    mut died: MessageReader<EnemyDied>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rng: ResMut<LootRng>,
) {
    for ev in died.read() {
        // Vary the RNG stream by where the corpse fell.
        rng.0 ^= ev.position.x.to_bits() as u64 | ((ev.position.z.to_bits() as u64) << 32);
        rng.0 = rng.0.max(1);

        let mut items: Vec<(ItemKind, u32)> = Vec::new();
        if ev.large {
            items.push((ItemKind::Gold, rng.range(40, 90)));
            items.push((ItemKind::Leather, rng.range(2, 5)));
            items.push((ItemKind::OgreTooth, 1)); // guaranteed boss drop
        } else {
            items.push((ItemKind::Gold, rng.range(3, 15)));
            if rng.chance(0.6) {
                items.push((ItemKind::Leather, 1));
            }
            if rng.chance(0.35) {
                items.push((ItemKind::Cloth, rng.range(1, 3)));
            }
        }

        let base_y = crate::map::terrain_height(ev.position.x, ev.position.z) + 0.5;
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(0.5, 0.4, 0.5))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.45, 0.30, 0.14),
                emissive: LinearRgba::rgb(0.25, 0.18, 0.02), // faint glow so it's spottable
                ..default()
            })),
            Transform::from_xyz(ev.position.x, base_y, ev.position.z),
            LootContainer {
                items,
                bob: 0.0,
                base_y,
            },
        ));
    }
}

/// Debug hook: drop a loot container a few metres in front of the player so the
/// look-at prompt / window can be eyeballed without killing anything. Enabled
/// with `BEVYMMO_LOOT=1`; spawns once.
fn debug_spawn_loot(
    mut done: Local<bool>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut window: ResMut<LootWindow>,
    cameras: Query<&GlobalTransform, With<PrimaryCamera>>,
) {
    if *done || std::env::var("BEVYMMO_LOOT").is_err() {
        return;
    }
    let Ok(cam) = cameras.single() else {
        return;
    };
    *done = true;
    // Along the view ray so it lands centred on the crosshair.
    let p = cam.translation() + *cam.forward() * 12.0;
    let base_y = crate::map::terrain_height(p.x, p.z) + 0.5;
    let container = commands
        .spawn((
            Mesh3d(meshes.add(Cuboid::new(0.5, 0.4, 0.5))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.45, 0.30, 0.14),
                emissive: LinearRgba::rgb(0.25, 0.18, 0.02),
                ..default()
            })),
            Transform::from_xyz(p.x, base_y, p.z),
            LootContainer {
                items: vec![
                    (ItemKind::Gold, 12),
                    (ItemKind::Leather, 2),
                    (ItemKind::OgreTooth, 1),
                ],
                bob: 0.0,
                base_y,
            },
        ))
        .id();

    // Also open the window immediately so the contents UI can be eyeballed.
    if std::env::var("BEVYMMO_LOOT_OPEN").is_ok() {
        window.open = true;
        window.container = Some(container);
    }
}

/// Gentle bob + spin so containers read as interactable.
fn animate_loot(time: Res<Time>, mut q: Query<(&mut Transform, &mut LootContainer)>) {
    for (mut tf, mut c) in &mut q {
        c.bob += time.delta_secs();
        tf.rotation = Quat::from_rotation_y(c.bob * 1.5);
        tf.translation.y = c.base_y + (c.bob * 2.5).sin() * 0.12;
    }
}

/// Pick the container the player is looking at (closest to the crosshair within
/// range). Frozen while a window is open.
fn target_loot(
    mut target: ResMut<LootTarget>,
    window: Res<LootWindow>,
    players: Query<&Transform, With<Player>>,
    cameras: Query<&GlobalTransform, With<PrimaryCamera>>,
    containers: Query<(Entity, &Transform), With<LootContainer>>,
) {
    if window.open {
        return;
    }
    let (Ok(player), Ok(cam)) = (players.single(), cameras.single()) else {
        target.0 = None;
        return;
    };
    let player_pos = player.translation;
    let cam_pos = cam.translation();
    let cam_fwd = *cam.forward();

    // Range is measured from the PLAYER (the camera orbits several metres back).
    // A container counts as targeted if it's roughly under the crosshair, OR is
    // close enough to grab regardless of angle (e.g. dropped at your feet).
    let mut best: Option<(Entity, f32)> = None;
    for (entity, tf) in &containers {
        let dist = tf.translation.distance(player_pos);
        if dist > INTERACT_RANGE {
            continue;
        }
        let dot = (tf.translation - cam_pos).normalize_or_zero().dot(cam_fwd);
        let looked_at = dot >= LOOK_DOT;
        let close = dist <= 3.0;
        if !(looked_at || close) {
            continue;
        }
        // Prefer the most centred; closeness gives a small bonus.
        let score = dot + if close { 1.0 } else { 0.0 };
        if best.map_or(true, |(_, s)| score > s) {
            best = Some((entity, score));
        }
    }
    target.0 = best.map(|(e, _)| e);
}

/// `E` opens the looked-at container / takes all; `Esc` closes.
fn loot_interact(
    keys: Res<ButtonInput<KeyCode>>,
    target: Res<LootTarget>,
    mut window: ResMut<LootWindow>,
    mut commands: Commands,
    mut inventory: ResMut<Inventory>,
    containers: Query<&LootContainer>,
) {
    if window.open {
        if keys.just_pressed(KeyCode::Escape) {
            window.open = false;
            window.container = None;
        } else if keys.just_pressed(KeyCode::KeyE) {
            if let Some(c) = window.container {
                if let Ok(container) = containers.get(c) {
                    for (kind, amount) in &container.items {
                        *inventory.items.entry(*kind).or_insert(0) += *amount;
                    }
                }
                commands.entity(c).try_despawn();
            }
            window.open = false;
            window.container = None;
        }
    } else if keys.just_pressed(KeyCode::KeyE) {
        if let Some(t) = target.0 {
            window.open = true;
            window.container = Some(t);
        }
    }
}

// --- UI ---------------------------------------------------------------------

#[derive(Component)]
struct LootPrompt;
#[derive(Component)]
struct LootWindowPanel;
#[derive(Component)]
struct LootWindowText;
#[derive(Component)]
struct InventoryText;

fn setup_loot_ui(mut commands: Commands, asset_server: Res<AssetServer>) {
    let font = asset_server.load("Rosela.ttf");

    // "Press E to loot" prompt, just under the crosshair.
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: Val::Percent(56.0),
            left: Val::Percent(50.0),
            margin: UiRect::left(Val::Px(-80.0)),
            ..default()
        },
        Text::new("[E] Loot"),
        TextFont {
            font: font.clone().into(),
            font_size: FontSize::Px(20.0),
            ..default()
        },
        TextColor(Color::srgb(1.0, 0.9, 0.4)),
        Visibility::Hidden,
        LootPrompt,
    ));

    // Loot window (centred), hidden until opened.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Percent(30.0),
                left: Val::Percent(50.0),
                margin: UiRect::left(Val::Px(-150.0)),
                width: Val::Px(300.0),
                padding: UiRect::all(Val::Px(14.0)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.05, 0.08, 0.92)),
            Visibility::Hidden,
            LootWindowPanel,
        ))
        .with_children(|p| {
            p.spawn((
                Text::new(""),
                TextFont {
                    font: font.clone().into(),
                    font_size: FontSize::Px(18.0),
                    ..default()
                },
                TextColor(Color::WHITE),
                LootWindowText,
            ));
        });

    // Inventory totals, bottom-left.
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            bottom: Val::Px(16.0),
            left: Val::Px(16.0),
            ..default()
        },
        Text::new("Inventory: empty"),
        TextFont {
            font: font.into(),
            font_size: FontSize::Px(16.0),
            ..default()
        },
        TextColor(Color::srgb(0.85, 0.85, 0.9)),
        InventoryText,
    ));
}

fn update_loot_ui(
    target: Res<LootTarget>,
    window: Res<LootWindow>,
    containers: Query<&LootContainer>,
    mut prompt: Query<&mut Visibility, (With<LootPrompt>, Without<LootWindowPanel>)>,
    mut panel: Query<&mut Visibility, (With<LootWindowPanel>, Without<LootPrompt>)>,
    mut window_text: Query<&mut Text, With<LootWindowText>>,
) {
    // Prompt visible only when looking at a container and no window open.
    if let Ok(mut vis) = prompt.single_mut() {
        *vis = if target.0.is_some() && !window.open {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }

    // Window panel + contents.
    if let Ok(mut vis) = panel.single_mut() {
        *vis = if window.open {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }

    if window.open {
        if let (Some(c), Ok(mut text)) = (window.container, window_text.single_mut()) {
            if let Ok(container) = containers.get(c) {
                let mut body = String::from("Loot\n\n");
                for (kind, amount) in &container.items {
                    body.push_str(&format!("{} x{}\n", kind.name(), amount));
                }
                body.push_str("\n[E] Take All   [Esc] Close");
                *text = Text::new(body);
            }
        }
    }
}

fn update_inventory_ui(
    inventory: Res<Inventory>,
    mut text: Query<&mut Text, With<InventoryText>>,
) {
    if !inventory.is_changed() {
        return;
    }
    let Ok(mut text) = text.single_mut() else {
        return;
    };

    let parts: Vec<String> = ITEM_ORDER
        .iter()
        .filter_map(|k| inventory.items.get(k).map(|n| format!("{} {}", k.name(), n)))
        .collect();

    *text = Text::new(if parts.is_empty() {
        "Inventory: empty".to_string()
    } else {
        format!("Inventory: {}", parts.join("  ·  "))
    });
}
