//! The spellbook window (B): three tabs — **Spellbook** (your spells: pick
//! one then an action-bar slot to assign it; edit; delete), **Builder** (kind
//! + power types + point-bought tuning, with a live preview) and
//! **Specialization** (spend the fixed point pool across power types).
//! Button-driven so it works on touch. The server owns the spellbook: edits
//! go out as `SaveSpell` / `DeleteSpell` / `SetSpecialization` and come back
//! as a fresh `Spellbook` (or `SpellRejected`). See `SPELLCRAFT.md`.

use fyrox::{
    core::{
        algebra::{Matrix3, Vector2},
        color::Color,
        pool::Handle,
    },
    gui::{
        brush::Brush,
        button::ButtonBuilder,
        scroll_viewer::ScrollViewerBuilder,
        stack_panel::StackPanelBuilder,
        text::{TextBuilder, TextMessage},
        text_box::{TextBoxBuilder, TextCommitMode},
        widget::{WidgetBuilder, WidgetMessage},
        wrap_panel::WrapPanelBuilder,
        window::{WindowBuilder, WindowTitle},
        BuildContext, HorizontalAlignment, Orientation, Thickness, UiNode, UserInterface,
        VerticalAlignment,
    },
};

use bevy_physics_common as proto;
use proto::{PowerType, SpellDesign, SpellKind, Specialization, TuneStat};

/// Most spellbook rows shown.
const MAX_ROWS: usize = 14;
/// Initial window width (logical px); `layout` makes it full-screen.
const MAX_WINDOW_W: f32 = 1000.0;
/// Button height (logical px) — comfortable to tap once scaled.
const BUTTON_H: f32 = 36.0;

/// What a click asks the game to do.
pub enum UiAction {
    /// Send this to the server.
    Send(proto::ClientMessage),
    /// The player picked a spell to put on the action bar (next slot click).
    PickForSlot(u8),
}

struct Row {
    panel: Handle<UiNode>,
    pick: Handle<UiNode>,
    pick_label: Handle<UiNode>,
    edit: Handle<UiNode>,
    delete: Handle<UiNode>,
}

struct StatRow {
    panel: Handle<UiNode>,
    label: Handle<UiNode>,
    minus: Handle<UiNode>,
    plus: Handle<UiNode>,
}

pub struct SpellcraftUi {
    pub window: Handle<UiNode>,
    /// The name text box — the game ignores hotkeys while it has focus.
    pub name_box: Handle<UiNode>,
    pub name_focused: bool,
    tabs: [(Handle<UiNode>, Handle<UiNode>); 3],
    panels: [Handle<UiNode>; 3],
    tab: usize,
    status: Handle<UiNode>,
    // Spellbook tab.
    rows: Vec<Row>,
    detail: Handle<UiNode>,
    // Builder tab.
    kinds: [(Handle<UiNode>, Handle<UiNode>); 4],
    types: [(Handle<UiNode>, Handle<UiNode>); 6],
    budget: Handle<UiNode>,
    stats: Vec<StatRow>,
    preview: Handle<UiNode>,
    save: (Handle<UiNode>, Handle<UiNode>),
    save_new: Handle<UiNode>,
    new_spell: Handle<UiNode>,
    // Specialization tab.
    spec_rows: [(Handle<UiNode>, Handle<UiNode>, Handle<UiNode>); 6],
    spec_left: Handle<UiNode>,
    spec_apply: Handle<UiNode>,
    // State.
    spec: Specialization,
    spec_draft: Specialization,
    spells: Vec<(u8, SpellDesign)>,
    draft: SpellDesign,
    /// Spell being edited (Save overwrites it); `None` = a new spell.
    editing: Option<u8>,
    /// Name was typed by the player (else it follows the auto name).
    custom_name: bool,
}

impl std::fmt::Debug for SpellcraftUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpellcraftUi")
    }
}

fn text(ctx: &mut BuildContext, s: &str) -> Handle<UiNode> {
    TextBuilder::new(WidgetBuilder::new().with_margin(Thickness::uniform(2.0)))
        .with_text(s)
        .build(ctx)
        .transmute()
}

/// A button with a separate label (so the label can be changed later).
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

fn vstack(ctx: &mut BuildContext, children: &[Handle<UiNode>]) -> Handle<UiNode> {
    let mut wb = WidgetBuilder::new();
    for &c in children {
        wb = wb.with_child(c);
    }
    StackPanelBuilder::new(wb).build(ctx).transmute()
}

/// The number a tuning row shows for `stat`.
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

impl SpellcraftUi {
    pub fn build(ui: &mut UserInterface) -> Self {
        let ctx = &mut ui.build_ctx();

        let tabs = [button(ctx, 120.0, "Spellbook"), button(ctx, 120.0, "Builder"), button(ctx, 140.0, "Specialization")];
        let tab_row = hrow(ctx, &[tabs[0].0, tabs[1].0, tabs[2].0]);

        // --- Spellbook tab ---
        let mut rows = Vec::new();
        let mut row_panels = Vec::new();
        for _ in 0..MAX_ROWS {
            let (pick, pick_label) = button(ctx, 260.0, "");
            let (edit, _) = button(ctx, 60.0, "Edit");
            let (delete, _) = button(ctx, 60.0, "Delete");
            let panel = hrow(ctx, &[pick, edit, delete]);
            row_panels.push(panel);
            rows.push(Row { panel, pick, pick_label, edit, delete });
        }
        let detail = text(ctx, "Pick a spell, then click an action-bar slot to place it.");
        let mut book_children = vec![detail];
        book_children.extend(row_panels);
        let book_panel = vstack(ctx, &book_children);

        // --- Builder tab ---
        let kinds = SpellKind::ALL.map(|k| button(ctx, 105.0, k.name()));
        let kind_row = hrow(ctx, &kinds.map(|k| k.0));
        let types = PowerType::ALL.map(|t| button(ctx, 105.0, t.name()));
        let type_row1 = hrow(ctx, &[types[0].0, types[1].0, types[2].0]);
        let type_row2 = hrow(ctx, &[types[3].0, types[4].0, types[5].0]);
        let name_label = text(ctx, "Name:");
        let name_box: Handle<UiNode> = TextBoxBuilder::new(
            WidgetBuilder::new().with_width(260.0).with_height(26.0).with_margin(Thickness::uniform(2.0)),
        )
        .with_text_commit_mode(TextCommitMode::Immediate)
        .build(ctx)
        .transmute();
        let name_row = hrow(ctx, &[name_label, name_box]);
        let budget = text(ctx, "");
        let mut stats = Vec::new();
        let mut stat_panels = Vec::new();
        for _ in TuneStat::ALL {
            let (minus, _) = button(ctx, 32.0, "-");
            let (plus, _) = button(ctx, 32.0, "+");
            let label = TextBuilder::new(
                WidgetBuilder::new()
                    .with_width(300.0)
                    .with_vertical_alignment(VerticalAlignment::Center)
                    .with_margin(Thickness::uniform(2.0)),
            )
            .with_text("")
            .build(ctx)
            .transmute();
            let panel = hrow(ctx, &[label, minus, plus]);
            stat_panels.push(panel);
            stats.push(StatRow { panel, label, minus, plus });
        }
        let preview = text(ctx, "");
        let save = button(ctx, 110.0, "Save");
        let (save_new, _) = button(ctx, 120.0, "Save as new");
        let (new_spell, _) = button(ctx, 110.0, "New spell");
        let save_row = hrow(ctx, &[save.0, save_new, new_spell]);
        let kind_title = text(ctx, "Kind:");
        let types_title = text(ctx, "Power types (up to 3, equal shares):");
        // Two columns (shape/types/name/preview | tuning rows) that wrap into
        // one on narrow screens.
        let left = vstack(ctx, &[kind_title, kind_row, types_title, type_row1, type_row2, name_row, budget, preview, save_row]);
        let mut right_children = vec![text(ctx, "Tuning (each step = 1 point, drawbacks refund):")];
        right_children.extend(stat_panels);
        let right = vstack(ctx, &right_children);
        let builder_panel: Handle<UiNode> = WrapPanelBuilder::new(
            WidgetBuilder::new().with_child(left).with_child(right),
        )
        .with_orientation(Orientation::Horizontal)
        .build(ctx)
        .transmute();

        // --- Specialization tab ---
        let spec_rows = PowerType::ALL.map(|_| {
            let label = TextBuilder::new(
                WidgetBuilder::new()
                    .with_width(260.0)
                    .with_vertical_alignment(VerticalAlignment::Center)
                    .with_margin(Thickness::uniform(2.0)),
            )
            .with_text("")
            .build(ctx)
            .transmute();
            let (minus, _) = button(ctx, 32.0, "-");
            let (plus, _) = button(ctx, 32.0, "+");
            (label, minus, plus)
        });
        let spec_panels: Vec<Handle<UiNode>> = spec_rows.iter().map(|&(l, m, p)| hrow(ctx, &[l, m, p])).collect();
        let spec_left = text(ctx, "");
        let (spec_apply, _) = button(ctx, 110.0, "Apply");
        let spec_note = text(ctx, "Each point: +10% to that type. Spreading points is as strong as stacking.");
        let mut spec_children = vec![spec_note, spec_left];
        spec_children.extend(spec_panels);
        spec_children.push(spec_apply);
        let spec_panel = vstack(ctx, &spec_children);

        let status = text(ctx, "");
        let body = vstack(ctx, &[tab_row, book_panel, builder_panel, spec_panel, status]);
        // Scrolls on small screens (phones, a small desktop window).
        let content: Handle<UiNode> =
            ScrollViewerBuilder::new(WidgetBuilder::new()).with_content(body).build(ctx).transmute();
        let window = WindowBuilder::new(
            WidgetBuilder::new()
                .with_width(MAX_WINDOW_W)
                .with_height(660.0)
                .with_desired_position(Vector2::new(520.0, 40.0)),
        )
        .with_title(WindowTitle::text("Spells"))
        .can_close(true)
        .open(true)
        .with_content(content)
        .build(ctx)
        .transmute();

        let draft = SpellDesign::new(SpellKind::Projectile, &[PowerType::Fire]);
        Self {
            window,
            name_box,
            name_focused: false,
            tabs,
            panels: [book_panel, builder_panel, spec_panel],
            tab: 0,
            status,
            rows,
            detail,
            kinds,
            types,
            budget,
            stats,
            preview,
            save,
            save_new,
            new_spell,
            spec_rows,
            spec_left,
            spec_apply,
            spec: Specialization::default(),
            spec_draft: Specialization::default(),
            spells: Vec::new(),
            draft,
            editing: None,
            custom_name: false,
        }
    }

    /// Fill the whole screen at UI scale `scale` (call per frame while open —
    /// the UI root is a Canvas, so nothing auto-anchors). Scaled with a layout
    /// transform, so taps hit the scaled buttons; it's brought to the front
    /// when opened (`bring_to_front`) so nothing sits over it.
    pub fn layout(&self, ui: &mut UserInterface, screen: Vector2<f32>, scale: f32) {
        ui.send(self.window, WidgetMessage::LayoutTransform(Matrix3::new_nonuniform_scaling(&Vector2::new(scale, scale))));
        // The transform scales the contents; the window's box is in screen px.
        ui.send(self.window, WidgetMessage::Width(screen.x));
        ui.send(self.window, WidgetMessage::Height(screen.y));
        ui.send(self.window, WidgetMessage::DesiredPosition(Vector2::zeros()));
    }

    /// Draw (and take input) above everything else, e.g. the touch buttons.
    pub fn bring_to_front(&self, ui: &mut UserInterface) {
        ui.send(self.window, WidgetMessage::Topmost);
    }

    /// Switch tab (0 Spellbook, 1 Builder, 2 Specialization) — driver/tests.
    pub fn set_tab(&mut self, ui: &mut UserInterface, tab: usize) {
        self.tab = tab.min(2);
        self.refresh(ui);
    }

    /// A fresh spellbook from the server.
    pub fn set_spellbook(&mut self, ui: &mut UserInterface, spec: Specialization, spells: Vec<(u8, SpellDesign)>) {
        self.spec = spec;
        self.spec_draft = spec;
        self.spells = spells;
        if self.editing.is_some_and(|id| !self.spells.iter().any(|(i, _)| *i == id)) {
            self.editing = None;
        }
        self.refresh(ui);
    }

    pub fn show_error(&self, ui: &mut UserInterface, reason: &str) {
        ui.send(self.status, WidgetMessage::Foreground(Brush::Solid(Color::opaque(255, 110, 90)).into()));
        ui.send(self.status, TextMessage::Text(format!("Rejected: {reason}")));
    }

    fn show_info(&self, ui: &mut UserInterface, msg: &str) {
        ui.send(self.status, WidgetMessage::Foreground(Brush::Solid(Color::opaque(180, 220, 180)).into()));
        ui.send(self.status, TextMessage::Text(msg.to_owned()));
    }

    /// The name box changed (typed by the player).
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

    /// Handle a button click; returns what the game should do, if anything.
    pub fn click(&mut self, ui: &mut UserInterface, src: Handle<UiNode>) -> Option<UiAction> {
        if let Some(i) = self.tabs.iter().position(|(b, _)| *b == src) {
            self.tab = i;
            self.refresh(ui);
            return None;
        }
        // Spellbook rows.
        for (i, row) in self.rows.iter().enumerate() {
            let Some((id, design)) = self.spells.get(i).cloned() else {
                continue;
            };
            if src == row.pick {
                let stats = proto::resolve(&design, &self.spec);
                let line = match stats {
                    Ok(s) => format!("{} — {}\nNow click an action-bar slot.", design.name, s.summary()),
                    Err(e) => format!("{} — can't be cast: {e}", design.name),
                };
                ui.send(self.detail, TextMessage::Text(line));
                return Some(UiAction::PickForSlot(id));
            }
            if src == row.edit {
                self.draft = design;
                self.editing = Some(id);
                self.custom_name = self.draft.name != proto::default_name(self.draft.kind, &self.draft.types);
                self.tab = 1;
                self.refresh(ui);
                return None;
            }
            if src == row.delete {
                return Some(UiAction::Send(proto::ClientMessage::DeleteSpell { id }));
            }
        }
        // Builder.
        if let Some(k) = self.kinds.iter().position(|(b, _)| *b == src) {
            self.draft.kind = SpellKind::ALL[k];
            // Drop tuning that no longer applies (e.g. Width off a cone).
            for s in TuneStat::ALL {
                if !s.applies(self.draft.kind, &self.draft.types) {
                    self.draft.tuning.set(s, 0);
                }
            }
            self.refresh_builder(ui, true);
            return None;
        }
        if let Some(t) = self.types.iter().position(|(b, _)| *b == src) {
            let t = PowerType::ALL[t];
            if let Some(i) = self.draft.types.iter().position(|x| *x == t) {
                if self.draft.types.len() > 1 {
                    self.draft.types.remove(i);
                }
            } else if self.draft.types.len() < proto::MAX_TYPES && self.spec.get(t) > 0 {
                self.draft.types.push(t);
            }
            for s in TuneStat::ALL {
                if !s.applies(self.draft.kind, &self.draft.types) {
                    self.draft.tuning.set(s, 0);
                }
            }
            self.refresh_builder(ui, true);
            return None;
        }
        for (i, row) in self.stats.iter().enumerate() {
            let stat = TuneStat::ALL[i];
            let delta = if src == row.plus {
                1
            } else if src == row.minus {
                -1
            } else {
                continue;
            };
            let v = (self.draft.tuning.get(stat) + delta).clamp(-proto::MAX_STEPS, proto::MAX_STEPS);
            // Cooldown starts at 0 and can only be added (a drawback).
            let v = if stat == TuneStat::Cooldown { v.min(0) } else { v };
            self.draft.tuning.set(stat, v);
            self.refresh_builder(ui, false);
            return None;
        }
        if src == self.save.0 || src == self.save_new {
            let id = if src == self.save.0 { self.editing } else { None };
            if let Err(e) = proto::resolve(&self.draft, &self.spec) {
                self.show_error(ui, &e);
                return None;
            }
            self.show_info(ui, "Saved.");
            return Some(UiAction::Send(proto::ClientMessage::SaveSpell { id, design: self.draft.clone() }));
        }
        if src == self.new_spell {
            let t = PowerType::ALL.into_iter().find(|t| self.spec.get(*t) > 0).unwrap_or(PowerType::Power);
            self.draft = SpellDesign::new(SpellKind::Projectile, &[t]);
            self.editing = None;
            self.custom_name = false;
            self.refresh_builder(ui, true);
            return None;
        }
        // Specialization.
        for (i, &(_, minus, plus)) in self.spec_rows.iter().enumerate() {
            if src == plus && self.spec_draft.total() < proto::SPEC_POOL as u32 {
                self.spec_draft.points[i] += 1;
            } else if src == minus && self.spec_draft.points[i] > 0 {
                self.spec_draft.points[i] -= 1;
            } else {
                continue;
            }
            self.refresh_spec(ui);
            return None;
        }
        if src == self.spec_apply {
            return Some(UiAction::Send(proto::ClientMessage::SetSpecialization(self.spec_draft)));
        }
        None
    }

    fn refresh(&mut self, ui: &mut UserInterface) {
        for (i, &(_, label)) in self.tabs.iter().enumerate() {
            let name = ["Spellbook", "Builder", "Specialization"][i];
            let text = if i == self.tab { format!("> {name}") } else { name.to_owned() };
            ui.send(label, TextMessage::Text(text));
        }
        for (i, &panel) in self.panels.iter().enumerate() {
            ui.send(panel, WidgetMessage::Visibility(i == self.tab));
        }
        for (i, row) in self.rows.iter().enumerate() {
            match self.spells.get(i) {
                Some((_, d)) => {
                    let ok = proto::resolve(d, &self.spec).is_ok();
                    let label = if ok { d.name.clone() } else { format!("{} (unusable)", d.name) };
                    ui.send(row.pick_label, TextMessage::Text(label));
                    ui.send(row.panel, WidgetMessage::Visibility(true));
                }
                None => ui.send(row.panel, WidgetMessage::Visibility(false)),
            }
        }
        self.refresh_builder(ui, true);
        self.refresh_spec(ui);
    }

    /// Re-render the builder from the draft (`sync_name`: also push the name
    /// into the text box, e.g. after the kind/types changed the auto name).
    fn refresh_builder(&mut self, ui: &mut UserInterface, sync_name: bool) {
        if !self.custom_name {
            self.draft.name = proto::default_name(self.draft.kind, &self.draft.types);
        }
        if sync_name {
            ui.send(self.name_box, TextMessage::Text(self.draft.name.clone()));
        }
        for (i, &(_, label)) in self.kinds.iter().enumerate() {
            let k = SpellKind::ALL[i];
            let text = if k == self.draft.kind { format!("> {}", k.name()) } else { k.name().to_owned() };
            ui.send(label, TextMessage::Text(text));
        }
        let share = 100 / self.draft.types.len().max(1);
        for (i, &(_, label)) in self.types.iter().enumerate() {
            let t = PowerType::ALL[i];
            let (r, g, b) = t.color();
            let text = if self.draft.types.contains(&t) {
                format!("> {} {share}%", t.name())
            } else if self.spec.get(t) == 0 {
                format!("{} (0 pts)", t.name())
            } else {
                t.name().to_owned()
            };
            ui.send(label, WidgetMessage::Foreground(Brush::Solid(Color::opaque(r, g, b)).into()));
            ui.send(label, TextMessage::Text(text));
        }
        let points = self.draft.tuning.points();
        let filled = points.clamp(0, proto::SPELL_BUDGET) as usize;
        ui.send(
            self.budget,
            TextMessage::Text(format!(
                "Budget [{}{}] {points}/{} pts{}",
                "#".repeat(filled),
                "-".repeat(proto::SPELL_BUDGET as usize - filled),
                proto::SPELL_BUDGET,
                if self.editing.is_some() { "   (editing)" } else { "" }
            )),
        );
        let preview = proto::resolve_preview(&self.draft, &self.spec);
        for (i, row) in self.stats.iter().enumerate() {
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
        let line = match (&preview, proto::resolve(&self.draft, &self.spec)) {
            (_, Ok(s)) => s.summary(),
            (Ok(s), Err(e)) => format!("{}\n! {e}", s.summary()),
            (Err(e), _) => format!("! {e}"),
        };
        ui.send(self.preview, TextMessage::Text(line));
        ui.send(self.save.0, WidgetMessage::Visibility(self.editing.is_some()));
    }

    fn refresh_spec(&self, ui: &mut UserInterface) {
        for (i, &(label, _, _)) in self.spec_rows.iter().enumerate() {
            let t = PowerType::ALL[i];
            let p = self.spec_draft.points[i] as usize;
            let (r, g, b) = t.color();
            ui.send(label, WidgetMessage::Foreground(Brush::Solid(Color::opaque(r, g, b)).into()));
            ui.send(
                label,
                TextMessage::Text(format!("{:<9} [{}{}] {p}", t.name(), "#".repeat(p), "-".repeat(proto::SPEC_POOL as usize - p))),
            );
        }
        let left = proto::SPEC_POOL as u32 - self.spec_draft.total();
        let changed = if self.spec_draft != self.spec { "   (Apply to save)" } else { "" };
        ui.send(self.spec_left, TextMessage::Text(format!("Points left: {left}{changed}")));
    }
}
