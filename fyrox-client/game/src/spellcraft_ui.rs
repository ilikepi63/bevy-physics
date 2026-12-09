//! The spell window (opened with B). Full-screen, button-driven (works on
//! touch), with three tabs:
//!
//! - **Spellbook** — your spells, in order. The first five are the action
//!   bar; ^ / v move a spell up or down. Tap a name for its stats; Edit opens
//!   it in the Builder; Delete removes it.
//! - **Builder** — design a spell: kind (shape) + up to 3 power types + tuning
//!   bought with a point budget, with a live preview of the resulting stats.
//! - **Specialization** — spend the fixed pool of points across power types.
//!
//! The server owns the spellbook (and its order). Edits go out as
//! `SaveSpell` / `DeleteSpell` / `MoveSpell` / `SetSpecialization` (returned to the game as a [`UiAction::Send`]) and the
//! server answers with a fresh `Spellbook` (→ [`SpellcraftUi::set_spellbook`])
//! or a `SpellRejected` (→ [`SpellcraftUi::show_error`]). Spell rules and
//! numbers live in `common/src/spells.rs`; the design is in `SPELLCRAFT.md`.
//!
//! How the file is laid out:
//!  1. Settings           — sizes you can tweak
//!  2. What the game gets — `UiAction`
//!  3. Widget handles     — one struct per tab, plus the window itself
//!  4. Widget helpers     — small builders for text / buttons / rows
//!  5. Building           — creating every widget once, at startup
//!  6. Game-facing API    — layout, spellbook updates, errors, the name box
//!     (plus `menu_with_footer`, the sticky Close footer, in section 4)
//!  7. Clicks             — what each button does, per tab
//!  8. Redrawing          — pushing the current state into the widgets, per tab
//!
//! Fyrox note: widgets are created once and never destroyed. Things that come
//! and go (spellbook rows, tuning rows, tabs) are shown/hidden with
//! `WidgetMessage::Visibility`, and text is changed with `TextMessage::Text`.

use fyrox::{
    core::{
        algebra::{Matrix3, Vector2},
        color::Color,
        pool::Handle,
    },
    gui::{
        brush::Brush,
        button::ButtonBuilder,
        grid::{Column, GridBuilder, Row},
        scroll_viewer::ScrollViewerBuilder,
        stack_panel::StackPanelBuilder,
        text::{TextBuilder, TextMessage},
        text_box::{TextBoxBuilder, TextCommitMode},
        widget::{WidgetBuilder, WidgetMessage},
        window::{WindowBuilder, WindowTitle},
        wrap_panel::WrapPanelBuilder,
        BuildContext, HorizontalAlignment, Orientation, Thickness, UiNode, UserInterface,
        VerticalAlignment,
    },
};

use bevy_physics_common as proto;
use proto::{PowerType, SpellDesign, SpellKind, Specialization, TuneStat};

// ===========================================================================
// 1. Settings
// ===========================================================================
// All sizes are *logical* px: the whole window is scaled by the UI scale
// (see `layout` and `ui_scale` in game.rs), so these read the same on a phone
// and on a desktop window of the same aspect ratio.

/// How many spells the Spellbook tab can list.
const MAX_ROWS: usize = 14;
/// Height of every button.
const BUTTON_H: f32 = 36.0;
/// Width of the tab buttons along the top.
const TAB_W: f32 = 130.0;
/// Spellbook tab: width of a spell's name button, of the ^ / v buttons, and
/// of Edit / Delete.
const SPELL_NAME_W: f32 = 260.0;
const SPELL_MOVE_W: f32 = 40.0;
const SPELL_ACTION_W: f32 = 60.0;
/// How many spells sit on the action bar (the top of the spellbook).
const BAR_SLOTS: usize = 5;
/// Builder tab: width of the kind / power-type buttons.
const CHOICE_W: f32 = 105.0;
/// Width of a stat label next to its [-][+] buttons (Builder and
/// Specialization tabs), and of the [-] / [+] buttons themselves.
const STAT_LABEL_W: f32 = 300.0;
const STEP_BUTTON_W: f32 = 32.0;
/// Builder tab: width of the name text box.
const NAME_BOX_W: f32 = 260.0;
/// Width of the Save / Save as new / New spell / Apply buttons.
const ACTION_W: f32 = 115.0;
/// Width of the Close button in the sticky footer (shared with the keybind
/// menu — see `menu_with_footer`).
pub const CLOSE_W: f32 = 200.0;

// ===========================================================================
// 2. What the game gets back from a click
// ===========================================================================

/// What a click asks the game to do (returned by [`SpellcraftUi::click`]).
pub enum UiAction {
    /// Send this to the server (a spellbook / specialization edit).
    Send(proto::ClientMessage),
    /// The footer's Close button: hide the window.
    Close,
}

// ===========================================================================
// 3. Widget handles
// ===========================================================================

/// One spell in the Spellbook tab: `[ [1] name ][^][v][ Edit ][ Delete ]`.
struct SpellRow {
    /// The whole row (hidden when there's no spell for it).
    panel: Handle<UiNode>,
    /// The name button (tap = show its stats) and its label.
    pick: Handle<UiNode>,
    pick_label: Handle<UiNode>,
    /// Move one place up / down (the top five are the action bar).
    up: Handle<UiNode>,
    down: Handle<UiNode>,
    edit: Handle<UiNode>,
    delete: Handle<UiNode>,
}

/// One tunable stat in the Builder tab: `Cast time: 1.00s (+2 pts) [-][+]`.
struct StatRow {
    /// The whole row (hidden when the stat doesn't apply to the spell).
    panel: Handle<UiNode>,
    label: Handle<UiNode>,
    minus: Handle<UiNode>,
    plus: Handle<UiNode>,
}

/// Spellbook tab: your spells.
struct SpellbookTab {
    panel: Handle<UiNode>,
    /// Hint line / details of the last tapped spell.
    detail: Handle<UiNode>,
    rows: Vec<SpellRow>,
}

/// Builder tab: the spell editor. `(button, label)` pairs so labels can be
/// re-written (e.g. to mark the selected kind with `>`).
struct BuilderTab {
    panel: Handle<UiNode>,
    /// One button per `SpellKind::ALL` / `PowerType::ALL` (same order).
    kinds: [(Handle<UiNode>, Handle<UiNode>); 4],
    types: [(Handle<UiNode>, Handle<UiNode>); 6],
    /// Spell name text box (public via `SpellcraftUi::name_box`).
    name_box: Handle<UiNode>,
    /// "Budget [####------] 4/10 pts".
    budget: Handle<UiNode>,
    /// One row per `TuneStat::ALL` (same order).
    stats: Vec<StatRow>,
    /// Summary of the resulting spell, or why it isn't valid.
    preview: Handle<UiNode>,
    /// Save (overwrite the spell being edited — only shown while editing),
    /// Save as new, and New spell (start a fresh draft).
    save: Handle<UiNode>,
    save_new: Handle<UiNode>,
    new_spell: Handle<UiNode>,
}

/// Specialization tab: points per power type.
struct SpecTab {
    panel: Handle<UiNode>,
    /// One `(label, [-], [+])` per `PowerType::ALL` (same order).
    rows: [(Handle<UiNode>, Handle<UiNode>, Handle<UiNode>); 6],
    /// "Points left: 3   (Apply to save)".
    left: Handle<UiNode>,
    apply: Handle<UiNode>,
}

pub struct SpellcraftUi {
    /// The window (the game shows/hides it and lays it out every frame).
    pub window: Handle<UiNode>,
    /// The name text box — the game ignores hotkeys while it has focus, so
    /// typing "b" doesn't close the window.
    pub name_box: Handle<UiNode>,
    pub name_focused: bool,

    // --- widgets ---
    /// Tab buttons along the top: (button, label).
    tabs: [(Handle<UiNode>, Handle<UiNode>); 3],
    book: SpellbookTab,
    builder: BuilderTab,
    spec_tab: SpecTab,
    /// Sticky footer: status line ("Saved." / "Rejected: …") and Close.
    status: Handle<UiNode>,
    close: Handle<UiNode>,

    // --- state ---
    /// Which tab is showing (0 Spellbook, 1 Builder, 2 Specialization).
    tab: usize,
    /// Specialization and spells as the server last sent them.
    spec: Specialization,
    spells: Vec<(u8, SpellDesign)>,
    /// Specialization being edited (sent on Apply).
    spec_draft: Specialization,
    /// Spell being built in the Builder tab.
    draft: SpellDesign,
    /// Spell being edited (Save overwrites it); `None` = a new spell.
    editing: Option<u8>,
    /// The player typed a name (otherwise it follows the auto name, e.g.
    /// Projectile + Fire → "Fireball").
    custom_name: bool,
}

impl std::fmt::Debug for SpellcraftUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpellcraftUi")
    }
}

// ===========================================================================
// 4. Widget helpers
// ===========================================================================

/// A line of text.
fn text(ctx: &mut BuildContext, s: &str) -> Handle<UiNode> {
    TextBuilder::new(WidgetBuilder::new().with_margin(Thickness::uniform(2.0)))
        .with_text(s)
        .build(ctx)
        .transmute()
}

/// A fixed-width text label, vertically centred (for "label [-][+]" rows).
fn label(ctx: &mut BuildContext, width: f32) -> Handle<UiNode> {
    TextBuilder::new(
        WidgetBuilder::new()
            .with_width(width)
            .with_vertical_alignment(VerticalAlignment::Center)
            .with_margin(Thickness::uniform(2.0)),
    )
    .with_text("")
    .build(ctx)
    .transmute()
}

/// A button with a separate label, so the label can be changed later.
/// Returns `(button, label)`.
fn button(ctx: &mut BuildContext, width: f32, s: &str) -> (Handle<UiNode>, Handle<UiNode>) {
    let label = TextBuilder::new(
        WidgetBuilder::new()
            .with_horizontal_alignment(HorizontalAlignment::Center)
            .with_vertical_alignment(VerticalAlignment::Center),
    )
    .with_text(s)
    .build(ctx);
    let btn = ButtonBuilder::new(
        WidgetBuilder::new()
            .with_width(width)
            .with_height(BUTTON_H)
            .with_margin(Thickness::uniform(2.0)),
    )
    .with_content(label)
    .build(ctx);
    (btn.transmute(), label.transmute())
}

/// Children side by side.
fn hrow(ctx: &mut BuildContext, children: &[Handle<UiNode>]) -> Handle<UiNode> {
    let mut wb = WidgetBuilder::new();
    for &c in children {
        wb = wb.with_child(c);
    }
    StackPanelBuilder::new(wb)
        .with_orientation(Orientation::Horizontal)
        .build(ctx)
        .transmute()
}

/// Children stacked top to bottom.
fn vstack(ctx: &mut BuildContext, children: &[Handle<UiNode>]) -> Handle<UiNode> {
    let mut wb = WidgetBuilder::new();
    for &c in children {
        wb = wb.with_child(c);
    }
    StackPanelBuilder::new(wb).build(ctx).transmute()
}

/// A menu's content: `body` scrolls, and a footer bar stays pinned to the
/// bottom of the window (easy to reach with a thumb on a phone) with
/// `footer_extra` (e.g. a status line) and a Close button. Returns the window
/// content and the Close button. Used for the spell window and the keybind
/// menu (game.rs), which have no title-bar buttons.
pub fn menu_with_footer(
    ctx: &mut BuildContext,
    body: Handle<UiNode>,
    footer_extra: Option<Handle<UiNode>>,
) -> (Handle<UiNode>, Handle<UiNode>) {
    // Row 0 (stretch): the scrolling body.
    let scroll = ScrollViewerBuilder::new(WidgetBuilder::new().on_row(0))
        .with_content(body)
        .build(ctx);
    // Row 1 (auto height): the footer.
    let (close, _) = button(ctx, CLOSE_W, "Close");
    let mut footer = WidgetBuilder::new()
        .on_row(1)
        .with_margin(Thickness::uniform(4.0))
        .with_child(close);
    if let Some(extra) = footer_extra {
        footer = footer.with_child(extra);
    }
    let footer = StackPanelBuilder::new(footer).with_orientation(Orientation::Horizontal).build(ctx);
    let content = GridBuilder::new(WidgetBuilder::new().with_child(scroll).with_child(footer))
        .add_row(Row::stretch())
        .add_row(Row::auto())
        .add_column(Column::stretch())
        .build(ctx)
        .transmute();
    (content, close)
}

/// Recolour a text widget.
fn set_color(ui: &mut UserInterface, h: Handle<UiNode>, (r, g, b): (u8, u8, u8)) {
    ui.send(h, WidgetMessage::Foreground(Brush::Solid(Color::opaque(r, g, b)).into()));
}

/// The value a Builder tuning row shows for `stat` (e.g. "1.00s", "48 dmg").
fn stat_value(stat: TuneStat, s: &proto::SpellStats) -> String {
    let effect = |kind: proto::StatusKind| s.enemy_effects.iter().chain(&s.ally_effects).find(|e| e.kind == kind);
    let dot = effect(proto::StatusKind::Bleed).or_else(|| effect(proto::StatusKind::Burn));
    match stat {
        TuneStat::CastTime if s.cast_time > 0.0 => format!("{:.2}s", s.cast_time),
        TuneStat::CastTime => "instant".into(),
        TuneStat::Instant if s.heal > 0 && s.total_damage() > 0 => format!("{} dmg / {} heal", s.total_damage(), s.heal),
        TuneStat::Instant if s.heal > 0 => format!("{} heal", s.heal),
        TuneStat::Instant => format!("{} dmg", s.total_damage()),
        TuneStat::OverTime => dot.map_or("-".into(), |e| format!("{:.0}/s", e.magnitude())),
        TuneStat::Slow => effect(proto::StatusKind::Chilled).map_or("-".into(), |e| format!("{:.0}%", e.magnitude() * 100.0)),
        TuneStat::Defense => effect(proto::StatusKind::Protected).map_or("-".into(), |e| format!("-{:.0}% dmg", e.magnitude() * 100.0)),
        TuneStat::Duration => s
            .enemy_effects
            .iter()
            .chain(&s.ally_effects)
            .next()
            .map_or("-".into(), |e| format!("{:.0}s", e.duration)),
        TuneStat::Cost => format!("{}", s.cost),
        TuneStat::Cooldown => format!("{:.0}s", s.cooldown),
        TuneStat::Range => format!("{:.1}m", s.range),
        TuneStat::Width => format!("{:.0}°", (s.half_angle * 2.0).to_degrees()),
    }
}

// ===========================================================================
// 5. Building (once, at startup)
// ===========================================================================

/// Spellbook tab:
/// ```text
/// The top 5 spells are your action bar. Use ^ / v to reorder.
/// [ [1] Fireball        ][^][v][ Edit ][ Delete ]
/// [ [2] Frost Nova      ][^][v][ Edit ][ Delete ]
/// …
/// [ Bleeding Arrow      ][^][v][ Edit ][ Delete ]   … up to MAX_ROWS
/// ```
fn build_spellbook_tab(ctx: &mut BuildContext) -> SpellbookTab {
    let detail = text(ctx, "");
    let mut children = vec![detail];
    let mut rows = Vec::new();
    for _ in 0..MAX_ROWS {
        let (pick, pick_label) = button(ctx, SPELL_NAME_W, "");
        let (up, _) = button(ctx, SPELL_MOVE_W, "^");
        let (down, _) = button(ctx, SPELL_MOVE_W, "v");
        let (edit, _) = button(ctx, SPELL_ACTION_W, "Edit");
        let (delete, _) = button(ctx, SPELL_ACTION_W, "Delete");
        let panel = hrow(ctx, &[pick, up, down, edit, delete]);
        children.push(panel);
        rows.push(SpellRow { panel, pick, pick_label, up, down, edit, delete });
    }
    SpellbookTab { panel: vstack(ctx, &children), detail, rows }
}

/// Builder tab, two columns that wrap into one on narrow screens:
/// ```text
/// Kind: [>Projectile][Cone][Area][Movement]     | Tuning (…):
/// Power types: [Power][Bleeding][>Fire 100%]    | Cast time: 1.00s     [-][+]
///              [Frost][Holy][Defense]           | Instant: 48 dmg      [-][+]
/// Name: [Fireball            ]                  | Over time: 5/s       [-][+]
/// Budget [----------] 0/10 pts                  | …one row per stat that applies
/// 48 dmg · burns 5/s for 3s · 1.00s cast · …    |
/// [Save][Save as new][New spell]                |
/// ```
fn build_builder_tab(ctx: &mut BuildContext) -> BuilderTab {
    // Left column: shape, types, name, budget, preview, save buttons.
    let kind_title = text(ctx, "Kind:");
    let kinds = SpellKind::ALL.map(|k| button(ctx, CHOICE_W, k.name()));
    let kind_row = hrow(ctx, &kinds.map(|k| k.0));
    let types_title = text(ctx, "Power types (up to 3, equal shares):");
    let types = PowerType::ALL.map(|t| button(ctx, CHOICE_W, t.name()));
    let type_row1 = hrow(ctx, &[types[0].0, types[1].0, types[2].0]);
    let type_row2 = hrow(ctx, &[types[3].0, types[4].0, types[5].0]);
    let name_label = text(ctx, "Name:");
    let name_box: Handle<UiNode> = TextBoxBuilder::new(
        WidgetBuilder::new()
            .with_width(NAME_BOX_W)
            .with_height(BUTTON_H * 0.75)
            .with_margin(Thickness::uniform(2.0)),
    )
    // Report every keystroke (`TextMessage::Text`), not just on Enter.
    .with_text_commit_mode(TextCommitMode::Immediate)
    .build(ctx)
    .transmute();
    let name_row = hrow(ctx, &[name_label, name_box]);
    let budget = text(ctx, "");
    let preview = text(ctx, "");
    let (save, _) = button(ctx, ACTION_W, "Save");
    let (save_new, _) = button(ctx, ACTION_W, "Save as new");
    let (new_spell, _) = button(ctx, ACTION_W, "New spell");
    let save_row = hrow(ctx, &[save, save_new, new_spell]);
    let left = vstack(
        ctx,
        &[kind_title, kind_row, types_title, type_row1, type_row2, name_row, budget, preview, save_row],
    );

    // Right column: one "label [-][+]" row per tunable stat.
    let mut right_children = vec![text(ctx, "Tuning (each step = 1 point, drawbacks refund):")];
    let mut stats = Vec::new();
    for _ in TuneStat::ALL {
        let label = label(ctx, STAT_LABEL_W);
        let (minus, _) = button(ctx, STEP_BUTTON_W, "-");
        let (plus, _) = button(ctx, STEP_BUTTON_W, "+");
        let panel = hrow(ctx, &[label, minus, plus]);
        right_children.push(panel);
        stats.push(StatRow { panel, label, minus, plus });
    }
    let right = vstack(ctx, &right_children);

    // The two columns, wrapping when the window is too narrow for both.
    let panel = WrapPanelBuilder::new(WidgetBuilder::new().with_child(left).with_child(right))
        .with_orientation(Orientation::Horizontal)
        .build(ctx)
        .transmute();

    BuilderTab { panel, kinds, types, name_box, budget, stats, preview, save, save_new, new_spell }
}

/// Specialization tab:
/// ```text
/// Each point: +10% to that type. …
/// Points left: 0
/// Power     [##--------] 2     [-][+]
/// …one row per power type
/// [Apply]
/// ```
fn build_spec_tab(ctx: &mut BuildContext) -> SpecTab {
    let note = text(ctx, "Each point: +10% to that type. Spreading points is as strong as stacking.");
    let left = text(ctx, "");
    let rows = PowerType::ALL.map(|_| {
        let label = label(ctx, STAT_LABEL_W);
        let (minus, _) = button(ctx, STEP_BUTTON_W, "-");
        let (plus, _) = button(ctx, STEP_BUTTON_W, "+");
        (label, minus, plus)
    });
    let (apply, _) = button(ctx, ACTION_W, "Apply");
    let mut children = vec![note, left];
    children.extend(rows.iter().map(|&(l, m, p)| hrow(ctx, &[l, m, p])));
    children.push(apply);
    SpecTab { panel: vstack(ctx, &children), rows, left, apply }
}

impl SpellcraftUi {
    /// Create the window and all three tabs (starts on the Spellbook tab).
    /// The game hides it straight after (it's toggled with B).
    pub fn build(ui: &mut UserInterface) -> Self {
        let ctx = &mut ui.build_ctx();

        // Tab buttons along the top.
        let tabs = ["Spellbook", "Builder", "Specialization"].map(|name| button(ctx, TAB_W, name));
        let tab_row = hrow(ctx, &tabs.map(|t| t.0));

        let book = build_spellbook_tab(ctx);
        let builder = build_builder_tab(ctx);
        let spec_tab = build_spec_tab(ctx);
        let status = TextBuilder::new(
            WidgetBuilder::new()
                .with_vertical_alignment(VerticalAlignment::Center)
                .with_margin(Thickness::left(8.0)),
        )
        .with_text("")
        .build(ctx)
        .transmute();

        // The tabs stacked in a scrolling body (the builder doesn't fit a
        // short phone screen); all three tab panels are in the stack, only
        // the current one is visible (see `refresh`). Below it, a sticky
        // footer with Close and the status line. No title-bar buttons.
        let body = vstack(ctx, &[tab_row, book.panel, builder.panel, spec_tab.panel]);
        let (content, close) = menu_with_footer(ctx, body, Some(status));
        let window = WindowBuilder::new(WidgetBuilder::new()) // sized by `layout`
            .with_title(WindowTitle::text("Spells"))
            .can_close(false)
            .can_minimize(false)
            .can_maximize(false)
            .open(true)
            .with_content(content)
            .build(ctx)
            .transmute();

        Self {
            window,
            name_box: builder.name_box,
            name_focused: false,
            tabs,
            book,
            builder,
            spec_tab,
            status,
            close,
            tab: 0,
            spec: Specialization::default(),
            spells: Vec::new(),
            spec_draft: Specialization::default(),
            draft: SpellDesign::new(SpellKind::Projectile, &[PowerType::Fire]),
            editing: None,
            custom_name: false,
        }
    }

    // =======================================================================
    // 6. Game-facing API
    // =======================================================================

    /// Make the window fill the screen at UI scale `scale`. Called every
    /// frame while open (the UI root is a Canvas, so nothing auto-anchors).
    /// The layout transform scales the contents (text, buttons and their tap
    /// areas); the window's own box is in screen px.
    pub fn layout(&self, ui: &mut UserInterface, screen: Vector2<f32>, scale: f32) {
        let scaling = Matrix3::new_nonuniform_scaling(&Vector2::new(scale, scale));
        ui.send(self.window, WidgetMessage::LayoutTransform(scaling));
        ui.send(self.window, WidgetMessage::Width(screen.x));
        ui.send(self.window, WidgetMessage::Height(screen.y));
        ui.send(self.window, WidgetMessage::DesiredPosition(Vector2::zeros()));
    }

    /// Draw (and take input) above everything else, e.g. the touch buttons.
    /// Called when the window opens.
    pub fn bring_to_front(&self, ui: &mut UserInterface) {
        ui.send(self.window, WidgetMessage::Topmost);
    }

    /// Switch tab (0 Spellbook, 1 Builder, 2 Specialization) — used by the
    /// e2e driver's `tab` command.
    pub fn set_tab(&mut self, ui: &mut UserInterface, tab: usize) {
        self.tab = tab.min(2);
        self.refresh(ui);
    }

    /// The server sent a fresh spellbook (on join and after every edit).
    pub fn set_spellbook(&mut self, ui: &mut UserInterface, spec: Specialization, spells: Vec<(u8, SpellDesign)>) {
        self.spec = spec;
        self.spec_draft = spec;
        self.spells = spells;
        // The spell we were editing was deleted → the draft becomes new.
        if self.editing.is_some_and(|id| !self.spells.iter().any(|(i, _)| *i == id)) {
            self.editing = None;
        }
        self.refresh(ui);
    }

    /// The server (or our own pre-check) refused an edit.
    pub fn show_error(&self, ui: &mut UserInterface, reason: &str) {
        set_color(ui, self.status, (255, 110, 90));
        ui.send(self.status, TextMessage::Text(format!("Rejected: {reason}")));
    }

    fn show_info(&self, ui: &mut UserInterface, msg: &str) {
        set_color(ui, self.status, (180, 220, 180));
        ui.send(self.status, TextMessage::Text(msg.to_owned()));
    }

    /// The player typed in the name box (the game forwards the box's
    /// `TextMessage::Text`). Clearing it goes back to the auto name.
    pub fn set_name(&mut self, ui: &mut UserInterface, name: String) {
        if name == self.draft.name {
            return;
        }
        self.custom_name = !name.trim().is_empty();
        self.draft.name = if self.custom_name {
            name
        } else {
            proto::default_name(self.draft.kind, &self.draft.types)
        };
        self.refresh_builder(ui, false);
    }

    // =======================================================================
    // 7. Clicks
    // =======================================================================

    /// A button was clicked (the game forwards every click). Returns what the
    /// game should do, if anything. Each tab's handler checks its own buttons.
    pub fn click(&mut self, ui: &mut UserInterface, src: Handle<UiNode>) -> Option<UiAction> {
        // Footer: Close.
        if src == self.close {
            return Some(UiAction::Close);
        }
        // Tab buttons.
        if let Some(i) = self.tabs.iter().position(|(b, _)| *b == src) {
            self.tab = i;
            self.refresh(ui);
            return None;
        }
        if let Some(result) = self.click_spellbook(ui, src) {
            return result;
        }
        if let Some(result) = self.click_builder(ui, src) {
            return result;
        }
        self.click_spec(ui, src).flatten()
    }

    /// Spellbook tab. `Some(..)` = the click was one of ours.
    fn click_spellbook(&mut self, ui: &mut UserInterface, src: Handle<UiNode>) -> Option<Option<UiAction>> {
        for (i, row) in self.book.rows.iter().enumerate() {
            let Some((id, design)) = self.spells.get(i).cloned() else {
                continue;
            };
            // Name: show its stats.
            if src == row.pick {
                let line = match proto::resolve(&design, &self.spec) {
                    Ok(s) => format!("{} — {}", design.name, s.summary()),
                    Err(e) => format!("{} — can't be cast: {e}", design.name),
                };
                ui.send(self.book.detail, TextMessage::Text(line));
                return Some(None);
            }
            // ^ / v: move it (the server reorders and sends the spellbook back).
            if src == row.up || src == row.down {
                let up = src == row.up;
                return Some(Some(UiAction::Send(proto::ClientMessage::MoveSpell { id, up })));
            }
            // Edit: load it into the Builder and switch there.
            if src == row.edit {
                self.draft = design;
                self.editing = Some(id);
                self.custom_name = self.draft.name != proto::default_name(self.draft.kind, &self.draft.types);
                self.tab = 1;
                self.refresh(ui);
                return Some(None);
            }
            // Delete: ask the server.
            if src == row.delete {
                return Some(Some(UiAction::Send(proto::ClientMessage::DeleteSpell { id })));
            }
        }
        None
    }

    /// Builder tab. `Some(..)` = the click was one of ours.
    fn click_builder(&mut self, ui: &mut UserInterface, src: Handle<UiNode>) -> Option<Option<UiAction>> {
        let b = &self.builder;

        // Kind: switch shape; drop tuning that no longer applies (e.g. Width
        // when leaving Cone).
        if let Some(k) = b.kinds.iter().position(|(btn, _)| *btn == src) {
            self.draft.kind = SpellKind::ALL[k];
            self.drop_inapplicable_tuning();
            self.refresh_builder(ui, true);
            return Some(None);
        }

        // Power type: toggle it on/off (at least 1, at most MAX_TYPES, and
        // only types we have specialization points in).
        if let Some(t) = b.types.iter().position(|(btn, _)| *btn == src) {
            let t = PowerType::ALL[t];
            if let Some(i) = self.draft.types.iter().position(|x| *x == t) {
                if self.draft.types.len() > 1 {
                    self.draft.types.remove(i);
                }
            } else if self.draft.types.len() < proto::MAX_TYPES && self.spec.get(t) > 0 {
                self.draft.types.push(t);
            }
            self.drop_inapplicable_tuning();
            self.refresh_builder(ui, true);
            return Some(None);
        }

        // Tuning [-] / [+]: one step (= one point) on that stat.
        for (i, row) in b.stats.iter().enumerate() {
            let delta = if src == row.plus {
                1
            } else if src == row.minus {
                -1
            } else {
                continue;
            };
            let stat = TuneStat::ALL[i];
            let v = (self.draft.tuning.get(stat) + delta).clamp(-proto::MAX_STEPS, proto::MAX_STEPS);
            // Cooldown starts at 0 and can only be added (a drawback).
            let v = if stat == TuneStat::Cooldown { v.min(0) } else { v };
            self.draft.tuning.set(stat, v);
            self.refresh_builder(ui, false);
            return Some(None);
        }

        // Save / Save as new: check it ourselves first (same rules as the
        // server), then send it.
        if src == b.save || src == b.save_new {
            let id = if src == b.save { self.editing } else { None };
            if let Err(e) = proto::resolve(&self.draft, &self.spec) {
                self.show_error(ui, &e);
                return Some(None);
            }
            self.show_info(ui, "Saved.");
            return Some(Some(UiAction::Send(proto::ClientMessage::SaveSpell { id, design: self.draft.clone() })));
        }

        // New spell: a fresh Projectile draft with our first usable type.
        if src == b.new_spell {
            let t = PowerType::ALL.into_iter().find(|t| self.spec.get(*t) > 0).unwrap_or(PowerType::Power);
            self.draft = SpellDesign::new(SpellKind::Projectile, &[t]);
            self.editing = None;
            self.custom_name = false;
            self.refresh_builder(ui, true);
            return Some(None);
        }
        None
    }

    /// Reset tuning on stats that don't apply to the current kind/types.
    fn drop_inapplicable_tuning(&mut self) {
        for s in TuneStat::ALL {
            if !s.applies(self.draft.kind, &self.draft.types) {
                self.draft.tuning.set(s, 0);
            }
        }
    }

    /// Specialization tab. `Some(..)` = the click was one of ours.
    fn click_spec(&mut self, ui: &mut UserInterface, src: Handle<UiNode>) -> Option<Option<UiAction>> {
        // [-] / [+]: move a point (local draft until Apply).
        for (i, &(_, minus, plus)) in self.spec_tab.rows.iter().enumerate() {
            if src == plus && self.spec_draft.total() < proto::SPEC_POOL as u32 {
                self.spec_draft.points[i] += 1;
            } else if src == minus && self.spec_draft.points[i] > 0 {
                self.spec_draft.points[i] -= 1;
            } else {
                continue;
            }
            self.refresh_spec(ui);
            return Some(None);
        }
        // Apply: send the new specialization to the server.
        if src == self.spec_tab.apply {
            return Some(Some(UiAction::Send(proto::ClientMessage::SetSpecialization(self.spec_draft))));
        }
        None
    }

    // =======================================================================
    // 8. Redrawing (state → widgets)
    // =======================================================================

    /// Redraw everything: tab buttons, which panel shows, and every tab.
    fn refresh(&mut self, ui: &mut UserInterface) {
        // Tab buttons: mark the current one with ">".
        for (i, &(_, label)) in self.tabs.iter().enumerate() {
            let name = ["Spellbook", "Builder", "Specialization"][i];
            let text = if i == self.tab { format!("> {name}") } else { name.to_owned() };
            ui.send(label, TextMessage::Text(text));
        }
        // Only the current tab's panel is visible.
        let panels = [self.book.panel, self.builder.panel, self.spec_tab.panel];
        for (i, &panel) in panels.iter().enumerate() {
            ui.send(panel, WidgetMessage::Visibility(i == self.tab));
        }
        self.refresh_spellbook(ui);
        self.refresh_builder(ui, true);
        self.refresh_spec(ui);
    }

    /// Spellbook tab: one row per spell, in order (spare rows hidden). The top
    /// five show their action-bar slot ("[1] Fireball"); spells our
    /// specialization can't cast are marked "(unusable)".
    fn refresh_spellbook(&self, ui: &mut UserInterface) {
        let hint = format!("The top {BAR_SLOTS} spells are your action bar. Use ^ / v to reorder.");
        ui.send(self.book.detail, TextMessage::Text(hint));
        for (i, row) in self.book.rows.iter().enumerate() {
            match self.spells.get(i) {
                Some((_, d)) => {
                    let slot = if i < BAR_SLOTS { format!("[{}] ", i + 1) } else { String::new() };
                    let ok = proto::resolve(d, &self.spec).is_ok();
                    let unusable = if ok { "" } else { " (unusable)" };
                    let label = format!("{slot}{}{unusable}", d.name);
                    ui.send(row.pick_label, TextMessage::Text(label));
                    ui.send(row.panel, WidgetMessage::Visibility(true));
                }
                None => ui.send(row.panel, WidgetMessage::Visibility(false)),
            }
        }
    }

    /// Builder tab, from the draft. `sync_name`: also push the name into the
    /// text box (after the kind/types changed the auto name) — skipped while
    /// the player is typing so we don't fight their cursor.
    fn refresh_builder(&mut self, ui: &mut UserInterface, sync_name: bool) {
        let b = &self.builder;

        // Name: follows the auto name unless the player typed one.
        if !self.custom_name {
            self.draft.name = proto::default_name(self.draft.kind, &self.draft.types);
        }
        if sync_name {
            ui.send(b.name_box, TextMessage::Text(self.draft.name.clone()));
        }

        // Kind buttons: ">" on the selected one.
        for (i, &(_, label)) in b.kinds.iter().enumerate() {
            let k = SpellKind::ALL[i];
            let text = if k == self.draft.kind { format!("> {}", k.name()) } else { k.name().to_owned() };
            ui.send(label, TextMessage::Text(text));
        }

        // Power-type buttons: in the type's colour; selected ones show their
        // share ("> Fire 50%"); types without points say "(0 pts)".
        let share = 100 / self.draft.types.len().max(1);
        for (i, &(_, label)) in b.types.iter().enumerate() {
            let t = PowerType::ALL[i];
            let text = if self.draft.types.contains(&t) {
                format!("> {} {share}%", t.name())
            } else if self.spec.get(t) == 0 {
                format!("{} (0 pts)", t.name())
            } else {
                t.name().to_owned()
            };
            set_color(ui, label, t.color());
            ui.send(label, TextMessage::Text(text));
        }

        // Budget bar.
        let points = self.draft.tuning.points();
        let filled = points.clamp(0, proto::SPELL_BUDGET) as usize;
        let editing = if self.editing.is_some() { "   (editing)" } else { "" };
        ui.send(
            b.budget,
            TextMessage::Text(format!(
                "Budget [{}{}] {points}/{} pts{editing}",
                "#".repeat(filled),
                "-".repeat(proto::SPELL_BUDGET as usize - filled),
                proto::SPELL_BUDGET,
            )),
        );

        // Tuning rows: hidden if the stat doesn't apply; otherwise "Stat:
        // value (±n pts)". Values come from `resolve_preview`, which ignores
        // the budget so they still show while over it.
        let preview = proto::resolve_preview(&self.draft, &self.spec);
        for (i, row) in b.stats.iter().enumerate() {
            let stat = TuneStat::ALL[i];
            let applies = stat.applies(self.draft.kind, &self.draft.types);
            ui.send(row.panel, WidgetMessage::Visibility(applies));
            if !applies {
                continue;
            }
            let value = preview.as_ref().map_or("?".into(), |s| stat_value(stat, s));
            let steps = self.draft.tuning.get(stat);
            let pts = if steps == 0 { String::new() } else { format!("   ({steps:+} pts)") };
            ui.send(row.label, TextMessage::Text(format!("{}: {value}{pts}", stat.label(self.draft.kind))));
        }

        // Preview line: the spell's summary, plus why it can't be saved yet.
        let line = match (&preview, proto::resolve(&self.draft, &self.spec)) {
            (_, Ok(s)) => s.summary(),
            (Ok(s), Err(e)) => format!("{}\n! {e}", s.summary()),
            (Err(e), _) => format!("! {e}"),
        };
        ui.send(b.preview, TextMessage::Text(line));

        // "Save" (overwrite) only makes sense while editing an existing spell.
        ui.send(b.save, WidgetMessage::Visibility(self.editing.is_some()));
    }

    /// Specialization tab, from the local draft.
    fn refresh_spec(&self, ui: &mut UserInterface) {
        // One bar per type: "Fire      [##--------] 2", in the type's colour.
        for (i, &(label, _, _)) in self.spec_tab.rows.iter().enumerate() {
            let t = PowerType::ALL[i];
            let p = self.spec_draft.points[i] as usize;
            let bar = format!("{}{}", "#".repeat(p), "-".repeat(proto::SPEC_POOL as usize - p));
            set_color(ui, label, t.color());
            ui.send(label, TextMessage::Text(format!("{:<9} [{bar}] {p}", t.name())));
        }
        // Points left, and a reminder if there are unapplied changes.
        let left = proto::SPEC_POOL as u32 - self.spec_draft.total();
        let changed = if self.spec_draft != self.spec { "   (Apply to save)" } else { "" };
        ui.send(self.spec_tab.left, TextMessage::Text(format!("Points left: {left}{changed}")));
    }
}
