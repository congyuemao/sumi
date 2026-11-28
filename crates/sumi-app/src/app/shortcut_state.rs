//! Hold-to-return shortcuts and protection from a chord's lingering modifiers.
//!
//! Pressing a tool's key saves the first tool and group; a short press is a
//! tap, a longer one a hold; returning waits for painting to finish; a drag
//! during the press always counts as a hold; a modifier starts its own timer.
//! Times use egui's input clock so synthetic input follows the same path.

use eframe::egui::{self, Key, Modifiers, ViewportId};

use super::{App, SavedTool};
use crate::keymap::Chord;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Tool,
    Group,
    Swap,
    Transparent,
    Mirror,
    Modes,
    IgnoreSymmetry,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Saved {
    Tool(
        SavedTool,
        Option<usize>,
        usize,
        super::pen::PenKind,
        crate::selecting::WandSettings,
        sumi_core::saitool::GradientSettings,
    ),
    Group {
        pen: bool,
        index: Option<usize>,
    },
    Swap {
        transparent: bool,
    },
    Transparent(bool),
    IgnoreSymmetry(bool),
    Mirror {
        viewport: ViewportId,
        value: bool,
    },
    Modes {
        ignore: bool,
        line: bool,
    },
}

struct Held {
    viewport: ViewportId,
    kind: Kind,
    keys: Vec<Key>,
    saved: Saved,
    since: f64,
    dragged: bool,
    restore: bool,
}

struct Repeated {
    chord: Chord,
    before: Saved,
    after: Saved,
}

#[derive(Default)]
pub(super) struct ShortcutState {
    held: Vec<Held>,
    tool: Option<Repeated>,
    group: Option<Repeated>,
    now: f64,
    suppress_until: f64,
    suppressed: Modifiers,
    suppressed_in: ViewportId,
    viewport: ViewportId,
    straight_line: bool,
}

impl ShortcutState {
    pub(super) fn deleted_tool_set(&mut self, deleted: usize) {
        let rebase = |saved: &mut Saved| {
            let index = match saved {
                Saved::Tool(_, set, ..)
                | Saved::Group {
                    pen: false,
                    index: set,
                } => set,
                _ => return,
            };
            *index = index.and_then(|i| (i != deleted).then(|| i - usize::from(i > deleted)));
        };
        for held in &mut self.held {
            rebase(&mut held.saved);
        }
        for repeated in [&mut self.tool, &mut self.group].into_iter().flatten() {
            rebase(&mut repeated.before);
            rebase(&mut repeated.after);
        }
    }
}

impl App {
    fn shortcut_kind(id: &str) -> Option<Kind> {
        if id.starts_with("Tool_") {
            Some(Kind::Tool)
        } else if id.starts_with("ToolGroup_") {
            Some(Kind::Group)
        } else {
            match id {
                "Color_ExchgFgBg" => Some(Kind::Swap),
                "Color_SwitchTrcol" => Some(Kind::Transparent),
                "View_HRev" => Some(Kind::Mirror),
                "Brush_IgnoreSymmt" => Some(Kind::IgnoreSymmetry),
                "Brush_IgnoreRuler" | "Brush_LineMode" => Some(Kind::Modes),
                _ => None,
            }
        }
    }

    fn shortcut_saved(&self, kind: Kind) -> Saved {
        match kind {
            Kind::Tool => Saved::Tool(
                (self.tool, self.active_uid(), self.canvas_tool, self.sel_pen),
                Some(self.tool_ui.set),
                self.pen.tab,
                super::pen::PenKind {
                    tool: self.pen.tool,
                    mode: self.pen.mode,
                },
                self.bucket,
                self.gradient,
            ),
            Kind::Group => {
                let pen = self.pen_layer().is_some();
                Saved::Group {
                    pen,
                    index: Some(if pen { self.pen.tab } else { self.tool_ui.set }),
                }
            }
            Kind::Swap => Saved::Swap {
                transparent: self.transparent_paint,
            },
            Kind::Transparent => Saved::Transparent(self.transparent_paint),
            Kind::Mirror => Saved::Mirror {
                viewport: self.shortcut_state.viewport,
                value: self.view.mirror,
            },
            Kind::IgnoreSymmetry => Saved::IgnoreSymmetry(self.ignore_symmetry),
            Kind::Modes => Saved::Modes {
                ignore: self.ruler.ignore,
                line: self.shortcut_state.straight_line,
            },
        }
    }

    fn restore_shortcut(&mut self, saved: Saved) {
        match saved {
            Saved::Tool((tool, custom, canvas, selection), set, tab, pen, bucket, gradient) => {
                self.pen.tab = tab;
                if let Some(set) = set {
                    self.tool_ui.set = set.min(3 + self.extra_sets.len());
                }
                self.pen.tool = pen.tool;
                self.pen.mode = pen.mode;
                self.bucket = bucket;
                self.gradient = gradient;
                // Same cleanup as a normal tool switch: an open lasso polygon
                // from the held tool must not outlive it.
                if canvas != self.canvas_tool && self.sel_drag.as_ref().is_some_and(|d| d.polygon) {
                    self.sel_drag = None;
                }
                self.tool = tool;
                self.active_custom = custom.and_then(|uid| self.custom_index(uid));
                if let Some(i) = self.active_custom {
                    let cell = &self.custom_tools[i];
                    match cell.category() {
                        super::tools_store::ToolCategory::Shape => {}
                        super::tools_store::ToolCategory::Pen => {
                            self.pen.tab = cell.set.min(2);
                        }
                        super::tools_store::ToolCategory::Raster => {
                            self.tool_ui.set = cell.set;
                        }
                    }
                }
                self.canvas_tool = canvas;
                self.sel_pen = selection;
            }
            Saved::Group { index: None, .. } => {}
            Saved::Group {
                pen: true,
                index: Some(index),
            } => self.pen.tab = index.min(2),
            Saved::Group {
                pen: false,
                index: Some(index),
            } => {
                self.tool_ui.set = index.min(3 + self.extra_sets.len());
            }
            // Swap the channels back, retaining any color picked during the hold.
            Saved::Swap { transparent } => {
                self.swap_colors();
                self.transparent_paint = transparent;
            }
            Saved::Transparent(value) => self.transparent_paint = value,
            Saved::Mirror { viewport, value } => {
                if viewport == self.shortcut_state.viewport {
                    if self.view.mirror != value {
                        self.view.toggle_mirror(self.canvas_area);
                    }
                } else if let Some(reference) = self
                    .reference_views
                    .iter_mut()
                    .find(|r| r.viewport_id() == viewport)
                    && reference.view.mirror != value
                {
                    reference.view.toggle_mirror(reference.area);
                }
            }
            Saved::IgnoreSymmetry(ignore) => self.ignore_symmetry = ignore,
            Saved::Modes { ignore, line } => {
                self.ruler.ignore = ignore;
                self.shortcut_state.straight_line = line;
            }
        }
    }

    /// Run a physical key press through the configurable shortcut behavior.
    /// Spring operation is for plain keys.
    pub(super) fn run_shortcut_action(
        &mut self,
        id: &str,
        key: Key,
        mods: Modifiers,
        repeat: bool,
        ctx: &egui::Context,
    ) -> bool {
        if self.mcp_running() {
            return if Self::mcp_view_action(id) {
                self.run_action(id, ctx)
            } else {
                true
            };
        }
        let Some(kind) = Self::shortcut_kind(id) else {
            return self.run_action(id, ctx);
        };
        // An OS key repeat must not toggle a function or alternate tools.
        if repeat
            || self
                .shortcut_state
                .held
                .iter()
                .any(|h| h.viewport == self.shortcut_state.viewport && h.keys.contains(&key))
        {
            return true;
        }
        if self.busy() {
            return true;
        }
        if matches!(kind, Kind::Swap | Kind::Transparent | Kind::Mirror)
            && let Some(held) = self
                .shortcut_state
                .held
                .iter_mut()
                .find(|h| h.viewport == self.shortcut_state.viewport && h.kind == kind)
        {
            held.keys.push(key);
            return true;
        }
        let before = self.shortcut_saved(kind);
        let chord = Chord::new(key, mods);
        let repeat_enabled = match kind {
            Kind::Tool => self.ui_cfg.repeat_tool,
            Kind::Group => self.ui_cfg.repeat_group,
            _ => false,
        };
        let previous = match kind {
            Kind::Tool => self.shortcut_state.tool.as_ref(),
            Kind::Group => self.shortcut_state.group.as_ref(),
            _ => None,
        };
        let restore = previous
            .filter(|p| repeat_enabled && p.chord == chord && p.after == before)
            .map(|p| p.before);
        if let Some(saved) = restore {
            self.restore_shortcut(saved);
        } else if !self.run_action(id, ctx) {
            return false;
        }
        let after = self.shortcut_saved(kind);
        let repeated = Repeated {
            chord,
            before,
            after,
        };
        match kind {
            Kind::Tool => self.shortcut_state.tool = Some(repeated),
            Kind::Group => self.shortcut_state.group = Some(repeated),
            _ => {}
        }
        let spring = mods.is_none()
            && match kind {
                Kind::Tool => self.ui_cfg.spring_tool,
                Kind::Group => self.ui_cfg.spring_group,
                Kind::Swap | Kind::Transparent => self.ui_cfg.spring_color,
                Kind::Mirror | Kind::Modes | Kind::IgnoreSymmetry => self.ui_cfg.spring_function,
            };
        if spring {
            if let Some(held) = self
                .shortcut_state
                .held
                .iter_mut()
                .find(|h| h.viewport == self.shortcut_state.viewport && h.kind == kind)
            {
                held.keys.push(key);
            } else {
                self.shortcut_state.held.push(Held {
                    viewport: self.shortcut_state.viewport,
                    kind,
                    keys: vec![key],
                    saved: before,
                    since: self.shortcut_state.now,
                    dragged: false,
                    restore: false,
                });
            }
        }
        true
    }

    pub(super) fn note_shortcut_chord(&mut self, mods: Modifiers) {
        if !mods.is_none() && self.ui_cfg.modifier_suppress_ms > 0 {
            self.shortcut_state.suppressed = mods;
            self.shortcut_state.suppressed_in = self.shortcut_state.viewport;
            self.shortcut_state.suppress_until =
                self.shortcut_state.now + f64::from(self.ui_cfg.modifier_suppress_ms) / 1000.0;
        }
    }

    pub(super) fn shortcut_key_released(&mut self, key: Key) {
        let now = self.shortcut_state.now;
        let min = f64::from(self.ui_cfg.spring_min_ms) / 1000.0;
        for held in &mut self.shortcut_state.held {
            if held.viewport != self.shortcut_state.viewport || held.keys.is_empty() {
                continue;
            }
            held.keys.retain(|&k| k != key);
            if held.keys.is_empty() {
                held.restore |= held.dragged || now - held.since + f64::EPSILON >= min;
            }
        }
        self.restore_released_shortcuts();
    }

    fn restore_released_shortcuts(&mut self) {
        // A stroke retains its tool, mirror and ruler until pointer-up.
        if self.busy() {
            return;
        }
        let mut ready = Vec::new();
        let viewport = self.shortcut_state.viewport;
        self.shortcut_state.held.retain(|held| {
            if held.viewport == viewport && held.keys.is_empty() {
                if held.restore {
                    ready.push((held.kind, held.saved));
                }
                false
            } else {
                true
            }
        });
        for (kind, saved) in ready.into_iter().rev() {
            self.restore_shortcut(saved);
            // A completed spring hold is not a persistent repeated selection.
            match kind {
                Kind::Tool => self.shortcut_state.tool = None,
                Kind::Group => self.shortcut_state.group = None,
                _ => {}
            }
        }
    }

    /// Run even while menus/dialogs own keyboard input. Focus loss cancels
    /// temporary selections, and missing key-up events cannot strand a tool.
    pub(super) fn update_shortcut_state(&mut self, ctx: &egui::Context) {
        let (now, focused, mods, down) = ctx.input(|i| {
            (
                i.time,
                i.focused
                    && !i
                        .events
                        .iter()
                        .any(|e| matches!(e, egui::Event::WindowFocused(false))),
                i.modifiers,
                i.keys_down.clone(),
            )
        });
        self.shortcut_state.now = now;
        self.shortcut_state.viewport = ctx.viewport_id();
        // The root pass precedes every floating pass. Restore a floating
        // selection that lost focus before a new window can select a tool;
        // otherwise the later floating pass could undo that new selection.
        if self.shortcut_state.viewport == ViewportId::ROOT && !self.busy() {
            let unfocused: Vec<_> = ctx.input(|i| {
                i.raw
                    .viewports
                    .iter()
                    .filter_map(|(id, info)| {
                        (*id != ViewportId::ROOT && info.focused == Some(false)).then_some(*id)
                    })
                    .collect()
            });
            let mut ready = Vec::new();
            self.shortcut_state.held.retain(|held| {
                if unfocused.contains(&held.viewport) {
                    ready.push(held.saved);
                    false
                } else {
                    true
                }
            });
            for saved in ready.into_iter().rev() {
                self.restore_shortcut(saved);
            }
        }
        // Includes built-in chords (for example Ctrl+Tab) and menu commands.
        // Space is the canvas's own modifier (Alt+Space rotates the view,
        // Ctrl+Space zooms), and key repeat would keep pushing the deadline
        // out for as long as the key is held: neither starts suppression.
        let chords: Vec<_> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        pressed: true,
                        repeat: false,
                        key,
                        modifiers,
                        ..
                    } if *key != egui::Key::Space => Some(*modifiers),
                    _ => None,
                })
                .collect()
        });
        for chord in chords {
            self.note_shortcut_chord(chord);
        }
        if self.shortcut_state.suppressed_in == self.shortcut_state.viewport {
            let blocked = &mut self.shortcut_state.suppressed;
            blocked.alt &= mods.alt;
            blocked.shift &= mods.shift;
            blocked.ctrl &= mods.ctrl || mods.command;
            blocked.command &= mods.ctrl || mods.command;
            blocked.mac_cmd &= mods.mac_cmd;
        }
        let min = f64::from(self.ui_cfg.spring_min_ms) / 1000.0;
        for held in &mut self.shortcut_state.held {
            if held.viewport != self.shortcut_state.viewport || held.keys.is_empty() {
                continue;
            }
            held.keys.retain(|key| focused && down.contains(key));
            if held.keys.is_empty() {
                held.restore |= !focused || held.dragged || now - held.since + f64::EPSILON >= min;
            }
        }
        self.restore_released_shortcuts();
    }

    pub(super) fn cancel_shortcut_holds(&mut self) {
        let held = std::mem::take(&mut self.shortcut_state.held);
        for held in held.into_iter().rev() {
            self.restore_shortcut(held.saved);
        }
        self.shortcut_state.tool = None;
        self.shortcut_state.group = None;
    }

    /// Called with a floating view's geometry still lent to App.view.
    pub(super) fn cancel_shortcut_viewport_holds(&mut self) {
        let viewport = self.shortcut_state.viewport;
        let mut ready = Vec::new();
        self.shortcut_state.held.retain(|held| {
            if held.viewport == viewport {
                ready.push(held.saved);
                false
            } else {
                true
            }
        });
        for saved in ready.into_iter().rev() {
            self.restore_shortcut(saved);
        }
    }

    pub(super) fn reset_shortcut_viewport(&mut self) {
        self.shortcut_state.viewport = ViewportId::ROOT;
    }

    /// Canvas pointer-down begins the drawing drag; even a short held key
    /// springs back when this preference is enabled.
    pub(super) fn shortcut_canvas_drag_started(&mut self) {
        if self.ui_cfg.spring_drag {
            for held in &mut self.shortcut_state.held {
                if held.viewport == self.shortcut_state.viewport && !held.keys.is_empty() {
                    held.dragged = true;
                }
            }
        }
    }

    pub(super) fn canvas_modifiers(&self, mut mods: Modifiers) -> Modifiers {
        if self.ui_cfg.modifier_suppress_ms > 0
            && self.shortcut_state.suppressed_in == self.shortcut_state.viewport
            && self.shortcut_state.now < self.shortcut_state.suppress_until
        {
            let blocked = self.shortcut_state.suppressed;
            mods.alt &= !blocked.alt;
            mods.shift &= !blocked.shift;
            if blocked.ctrl || blocked.command {
                mods.ctrl = false;
                mods.command = false;
                mods.mac_cmd = false;
            }
        }
        mods
    }

    pub(super) fn shortcut_line_mode(&self) -> bool {
        self.shortcut_state.straight_line
    }

    pub(super) fn toggle_shortcut_line_mode(&mut self) {
        self.shortcut_state.straight_line = !self.shortcut_state.straight_line;
        self.ruler.ignore = false;
    }

    pub(super) fn toggle_shortcut_ignore_ruler(&mut self) {
        self.ruler.ignore = !self.ruler.ignore;
        self.shortcut_state.straight_line = false;
    }
}

impl App {
    /// The application self-test injects real egui key events through the
    /// dispatch path. Its caller separately checks canvas gesture geometry.
    pub(crate) fn selftest_keyboard_settings(&mut self) -> Vec<(&'static str, bool)> {
        use sumi_core::{Color, ToolKind};

        fn key(key: Key, pressed: bool, repeat: bool, modifiers: Modifiers) -> egui::Event {
            egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat,
                modifiers,
            }
        }
        fn frame(
            app: &mut App,
            ctx: &egui::Context,
            time: f64,
            mut events: Vec<egui::Event>,
            mods: Modifiers,
        ) {
            events.insert(0, egui::Event::ModifiersChanged(mods));
            ctx.run_pass(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    app.update_shortcut_state(ctx);
                    app.shortcuts(ctx);
                },
            )
            .drop_without_applying_deltas();
        }
        fn press(app: &mut App, ctx: &egui::Context, time: f64, k: Key) {
            frame(
                app,
                ctx,
                time,
                vec![key(k, true, false, Modifiers::NONE)],
                Modifiers::NONE,
            );
        }
        fn release(app: &mut App, ctx: &egui::Context, time: f64, k: Key) {
            frame(
                app,
                ctx,
                time,
                vec![key(k, false, false, Modifiers::NONE)],
                Modifiers::NONE,
            );
        }

        let config = self.ui_cfg.clone();
        let keymap = self.keymap.clone();
        let state = std::mem::take(&mut self.shortcut_state);
        let tool = self.shortcut_saved(Kind::Tool);
        let group = self.shortcut_saved(Kind::Group);
        let (color, background, transparent) = (self.color, self.bg_color, self.transparent_paint);
        let view = self.view;
        let ignore = self.ruler.ignore;
        let show_selection = self.show_selection;
        self.keymap = crate::keymap::Keymap::defaults();
        for (id, k) in [
            ("ToolGroup_2", Key::F2),
            ("ToolGroup_Next", Key::F3),
            ("Brush_IgnoreRuler", Key::F4),
            ("Brush_LineMode", Key::F5),
        ] {
            self.keymap.set(id, vec![Chord::new(k, Modifiers::NONE)]);
        }
        let ctx = egui::Context::default();
        let mut checks = Vec::new();
        self.ui_cfg.spring_min_ms = 250;
        self.ui_cfg.spring_drag = false;
        self.ui_cfg.repeat_tool = false;
        self.ui_cfg.repeat_group = false;
        self.ui_cfg.spring_tool = false;
        self.set_brush_tool(ToolKind::Pencil);
        press(self, &ctx, 1.0, Key::E);
        release(self, &ctx, 1.5, Key::E);
        checks.push((
            "disabled tool spring keeps selection",
            self.tool == ToolKind::Eraser,
        ));
        self.ui_cfg.spring_tool = true;
        self.set_brush_tool(ToolKind::Pencil);
        press(self, &ctx, 2.0, Key::E);
        release(self, &ctx, 2.1, Key::E);
        checks.push((
            "short tool tap keeps selection",
            self.tool == ToolKind::Eraser,
        ));
        self.set_brush_tool(ToolKind::Pencil);
        press(self, &ctx, 3.0, Key::E);
        frame(
            self,
            &ctx,
            3.1,
            vec![key(Key::E, true, true, Modifiers::NONE)],
            Modifiers::NONE,
        );
        let held = self.tool == ToolKind::Eraser;
        release(self, &ctx, 3.3, Key::E);
        checks.push((
            "held tool restores and ignores autorepeat",
            held && self.tool == ToolKind::Pencil,
        ));
        self.ui_cfg.spring_min_ms = 1000;
        press(self, &ctx, 4.0, Key::E);
        release(self, &ctx, 4.4, Key::E);
        checks.push((
            "minimum hold duration changes outcome",
            self.tool == ToolKind::Eraser,
        ));
        self.set_brush_tool(ToolKind::Pencil);
        self.ui_cfg.spring_drag = true;
        press(self, &ctx, 5.0, Key::E);
        self.shortcut_canvas_drag_started();
        release(self, &ctx, 5.1, Key::E);
        checks.push((
            "drag makes a short hold temporary",
            self.tool == ToolKind::Pencil,
        ));
        self.ui_cfg.spring_drag = false;
        press(self, &ctx, 6.0, Key::E);
        self.shortcut_canvas_drag_started();
        release(self, &ctx, 6.1, Key::E);
        checks.push((
            "disabled drag override preserves short tap",
            self.tool == ToolKind::Eraser,
        ));
        self.ui_cfg.spring_min_ms = 250;
        self.set_brush_tool(ToolKind::Pencil);
        self.ui_cfg.repeat_tool = true;
        press(self, &ctx, 7.0, Key::E);
        release(self, &ctx, 7.05, Key::E);
        press(self, &ctx, 7.1, Key::E);
        release(self, &ctx, 7.15, Key::E);
        checks.push((
            "repeated tool shortcut restores previous tool",
            self.tool == ToolKind::Pencil,
        ));
        self.ui_cfg.repeat_tool = false;
        press(self, &ctx, 7.3, Key::E);
        release(self, &ctx, 7.35, Key::E);
        press(self, &ctx, 7.4, Key::E);
        release(self, &ctx, 7.45, Key::E);
        checks.push((
            "disabled repeated tool shortcut keeps tool",
            self.tool == ToolKind::Eraser,
        ));

        self.tool_ui.set = 0;
        self.ui_cfg.spring_group = true;
        press(self, &ctx, 8.0, Key::F2);
        let selected = self.tool_ui.set == 1;
        release(self, &ctx, 8.4, Key::F2);
        checks.push((
            "tool group hold restores previous group",
            selected && self.tool_ui.set == 0,
        ));
        self.ui_cfg.spring_group = false;
        press(self, &ctx, 9.0, Key::F2);
        release(self, &ctx, 9.4, Key::F2);
        checks.push(("disabled group spring keeps group", self.tool_ui.set == 1));
        self.ui_cfg.repeat_group = true;
        self.tool_ui.set = 0;
        press(self, &ctx, 10.0, Key::F2);
        release(self, &ctx, 10.1, Key::F2);
        press(self, &ctx, 10.2, Key::F2);
        release(self, &ctx, 10.3, Key::F2);
        checks.push((
            "repeated group shortcut restores group",
            self.tool_ui.set == 0,
        ));
        self.ui_cfg.repeat_group = false;
        press(self, &ctx, 10.4, Key::F2);
        release(self, &ctx, 10.5, Key::F2);
        press(self, &ctx, 10.6, Key::F2);
        release(self, &ctx, 10.7, Key::F2);
        checks.push((
            "disabled repeated group shortcut keeps group",
            self.tool_ui.set == 1,
        ));
        self.tool_ui.set = 3 + self.extra_sets.len();
        press(self, &ctx, 11.0, Key::F3);
        release(self, &ctx, 11.1, Key::F3);
        checks.push((
            "group cycling includes custom groups and wraps",
            self.tool_ui.set == 0,
        ));

        self.color = Color::BLACK;
        self.bg_color = Color::WHITE;
        self.transparent_paint = false;
        self.ui_cfg.spring_color = true;
        press(self, &ctx, 12.0, Key::X);
        let swapped = self.color == Color::WHITE;
        release(self, &ctx, 12.4, Key::X);
        checks.push((
            "held color swap restores colors",
            swapped && self.color == Color::BLACK,
        ));
        press(self, &ctx, 13.0, Key::Minus);
        let transparent_selected = self.transparent_paint;
        release(self, &ctx, 13.4, Key::Minus);
        checks.push((
            "held transparent color restores",
            transparent_selected && !self.transparent_paint,
        ));
        self.ui_cfg.spring_color = false;
        press(self, &ctx, 14.0, Key::X);
        release(self, &ctx, 14.4, Key::X);
        checks.push((
            "disabled color spring keeps swap",
            self.color == Color::WHITE,
        ));
        self.view.mirror = false;
        self.ui_cfg.spring_function = true;
        press(self, &ctx, 15.0, Key::H);
        let mirrored = self.view.mirror;
        release(self, &ctx, 15.4, Key::H);
        checks.push(("held mirror restores view", mirrored && !self.view.mirror));
        self.ruler.ignore = false;
        press(self, &ctx, 16.0, Key::F4);
        let ignored = self.ruler.ignore;
        release(self, &ctx, 16.4, Key::F4);
        checks.push((
            "held ruler disable restores mode",
            ignored && !self.ruler.ignore,
        ));
        press(self, &ctx, 17.0, Key::F5);
        let line = self.shortcut_line_mode();
        release(self, &ctx, 17.4, Key::F5);
        checks.push((
            "held straight line mode restores",
            line && !self.shortcut_line_mode(),
        ));
        self.ui_cfg.spring_function = false;
        press(self, &ctx, 18.0, Key::H);
        release(self, &ctx, 18.4, Key::H);
        checks.push(("disabled function spring keeps mirror", self.view.mirror));

        self.ui_cfg.modifier_suppress_ms = 300;
        frame(
            self,
            &ctx,
            19.0,
            vec![key(Key::H, true, false, Modifiers::CTRL)],
            Modifiers::CTRL,
        );
        let suppressed = self.canvas_modifiers(Modifiers::CTRL).is_none();
        frame(
            self,
            &ctx,
            19.1,
            vec![key(Key::H, false, false, Modifiers::CTRL)],
            Modifiers::CTRL,
        );
        let still_suppressed = self.canvas_modifiers(Modifiers::CTRL).is_none();
        frame(self, &ctx, 19.4, vec![], Modifiers::CTRL);
        checks.push((
            "modifier grace expires after configured time",
            suppressed && still_suppressed && self.canvas_modifiers(Modifiers::CTRL).ctrl,
        ));
        self.ui_cfg.modifier_suppress_ms = 0;
        frame(
            self,
            &ctx,
            20.0,
            vec![key(Key::H, true, false, Modifiers::CTRL)],
            Modifiers::CTRL,
        );
        checks.push((
            "zero modifier grace preserves Ctrl",
            self.canvas_modifiers(Modifiers::CTRL).ctrl,
        ));
        release(self, &ctx, 20.1, Key::H);
        self.ui_cfg.spring_tool = true;
        self.set_brush_tool(ToolKind::Pencil);
        press(self, &ctx, 21.0, Key::E);
        frame(
            self,
            &ctx,
            21.1,
            vec![egui::Event::WindowFocused(false)],
            Modifiers::NONE,
        );
        checks.push((
            "focus loss restores held tool",
            self.tool == ToolKind::Pencil,
        ));

        self.ui_cfg.spring_function = true;
        checks.push((
            "floating holds restore only their owning view",
            self.selftest_reference_shortcuts(),
        ));

        self.restore_shortcut(tool);
        self.restore_shortcut(group);
        self.color = color;
        self.bg_color = background;
        self.transparent_paint = transparent;
        self.view = view;
        self.ruler.ignore = ignore;
        self.show_selection = show_selection;
        self.ui_cfg = config;
        self.keymap = keymap;
        self.shortcut_state = state;
        checks
    }
}
