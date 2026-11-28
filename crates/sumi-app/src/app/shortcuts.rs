//! Keyboard shortcuts from the user's key table (SAI's 快捷键设置): every
//! key press is looked up in [`crate::keymap::Keymap`] first and runs its
//! action. A key that is one of SAI's defaults but that the user has taken
//! away from its action is swallowed, so the built-in handling in
//! `App::shortcuts` (which covers keys the table does not, like Enter, Esc
//! and holding Space) never runs it behind the user's back.

use eframe::egui::{self, Key, Modifiers, Vec2};
use sumi_core::{Command, ToolKind};

use super::{App, CanvasTool, Pending, filters};
use crate::keymap::{Chord, Keymap};

fn document_shortcut(id: &str) -> bool {
    [
        "Edit_",
        "Layer_",
        "Selection_",
        "EffColor_",
        "FltColor_",
        "Pers_",
        "Ruler_",
        "Brush_Snap",
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

impl App {
    pub(super) fn mcp_view_action(id: &str) -> bool {
        (id.starts_with("View_")
            && !matches!(
                id,
                "View_New" | "View_NewFloating" | "View_CloseAll" | "View_Prev" | "View_Next"
            ))
            || matches!(
                id,
                "Window_ShowPanels" | "Window_FullScreen" | "Window_ShowCsrInfo" | "Selection_Show"
            )
    }

    /// Actions that never add to the history: the view, colors, tool and
    /// brush switches (those look after a running gesture themselves) and
    /// undo/redo/clipboard, which refuse while one is in progress.
    fn safe_during_gesture(id: &str) -> bool {
        Self::mcp_view_action(id)
            || id.starts_with("Tool_")
            || id.starts_with("ToolGroup_")
            || id.starts_with("Color_")
            || (id.starts_with("Brush_") && !id.starts_with("Brush_Snap"))
            || matches!(
                id,
                "Edit_Undo"
                    | "Edit_Redo"
                    | "Edit_UndoBatch"
                    | "Edit_RedoBatch"
                    | "Edit_Copy"
                    | "Edit_Cut"
                    | "Edit_Paste"
            )
    }

    /// Run the actions of this frame's key presses; consumed keys do not
    /// reach the built-in shortcuts.
    pub(super) fn run_keymap(&mut self, ctx: &egui::Context) {
        self.run_keymap_where(ctx, |_| true);
    }

    /// Floating views share drawing tools but keep document/window commands
    /// in the main view. Inactive document views only permit mirroring.
    pub(super) fn run_reference_keymap(&mut self, ctx: &egui::Context, editable: bool) {
        self.run_keymap_where(ctx, |id| {
            id == "View_HRev"
                || (editable
                    && (id.starts_with("Tool_")
                        || id.starts_with("ToolGroup_")
                        || id.starts_with("Color_")
                        || matches!(
                            id,
                            "Brush_LineMode"
                                | "Brush_IgnoreRuler"
                                | "Brush_IgnoreSymmt"
                                | "Edit_Undo"
                                | "Edit_Redo"
                        )))
        });
    }

    fn run_keymap_where(&mut self, ctx: &egui::Context, allowed: impl Fn(&str) -> bool) {
        let keys: Vec<(Key, Modifiers, bool, bool)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed,
                        repeat,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers, *pressed, *repeat)),
                    _ => None,
                })
                .collect()
        });
        for (key, mods, pressed, repeat) in keys {
            if !pressed {
                self.shortcut_key_released(key);
                continue;
            }
            if self.modal_open() {
                continue;
            }
            // Same rule as update_shortcut_state (this also runs for
            // floating views): Space and key repeat never suppress.
            if !repeat && key != Key::Space {
                self.note_shortcut_chord(mods);
            }
            let chord = Chord::new(key, mods);
            let category = self.grid_category();
            let action = self
                .keymap
                .lookup_cells(&chord, |id| {
                    self.custom_tools
                        .iter()
                        .any(|c| c.uid == id && c.category() == category)
                })
                .map(str::to_string);
            let handled = match action {
                Some(id) if allowed(&id) => self.run_shortcut_action(&id, key, mods, repeat, ctx),
                Some(_) => false,
                // a default key the user moved elsewhere: nothing
                None => self.default_keys.lookup(&chord).is_some(),
            };
            if handled {
                ctx.input_mut(|i| i.consume_key(mods, key));
            }
        }
    }

    /// Run one action of the key table; false when sumi has nothing for it
    /// (the key then goes on to the built-in handling).
    pub(super) fn run_action(&mut self, id: &str, ctx: &egui::Context) -> bool {
        if ctx.viewport_id() == egui::ViewportId::ROOT
            && self.active_view_hidden()
            && document_shortcut(id)
        {
            return true;
        }
        if self.mcp_running() && !Self::mcp_view_action(id) {
            return true;
        }
        let area = self.canvas_area;
        let busy = self.busy();
        // A canvas gesture owns the top of the history until it ends (its
        // steps merge, and Esc undoes the newest one). A command from a
        // shortcut in the middle of it would land between those steps.
        if busy && !Self::safe_during_gesture(id) {
            return true;
        }
        let turn = std::f32::consts::PI / 12.0;
        let zoom_at_pointer = |app: &mut App, f: f32| {
            let at = ctx
                .pointer_hover_pos()
                .filter(|p| area.contains(*p))
                .unwrap_or(area.center());
            app.view.zoom_at(area, at, f);
            app.auto_fit = false;
        };
        let scroll = |app: &mut App, v: Vec2| {
            app.view.offset += v;
            app.auto_fit = false;
        };
        let nudge = |app: &mut App, dx: i32, dy: i32| {
            if busy {
                return;
            }
            if let Some(why) = app.movable() {
                app.status = why.into();
            } else {
                app.apply(Command::MovePixels {
                    layer: app.active_layer,
                    dx,
                    dy,
                });
            }
        };
        if let Some(d) = id.strip_prefix("Brush_SetDens") {
            // Brush_SetDens010 … 100
            if let Ok(v) = d.parse::<u32>() {
                self.brush_mut().density = (v as f32 / 100.0).clamp(0.01, 1.0);
                return true;
            }
        }
        if let Some(group) = id.strip_prefix("ToolGroup_") {
            if busy || self.shape_layer() {
                return true;
            }
            let pen = self.pen_layer().is_some();
            let count = if pen { 3 } else { 4 + self.extra_sets.len() };
            let current = if pen { self.pen.tab } else { self.tool_ui.set }.min(count - 1);
            let next = match group {
                "Prev" => (current + count - 1) % count,
                "Next" => (current + 1) % count,
                _ => match group.parse::<usize>() {
                    Ok(index) if index > 0 && index <= count => index - 1,
                    Ok(_) => return true,
                    Err(_) => return false,
                },
            };
            if pen {
                self.pen.tab = next;
            } else {
                self.tool_ui.set = next;
            }
            return true;
        }
        if let Some(t) = id.strip_prefix("Tool_") {
            if busy {
                return true;
            }
            if let Some(uid) = crate::keymap::custom_uid(id) {
                if let Some(i) = self.custom_index(uid) {
                    self.select_custom(i);
                }
                return true;
            }
            let brush = match t {
                "pencil" => Some(ToolKind::Pencil),
                "airbrush" => Some(ToolKind::Airbrush),
                "brush" => Some(ToolKind::Brush),
                "water" => Some(ToolKind::Watercolor),
                "marker" => Some(ToolKind::Marker),
                "eraser" => Some(ToolKind::Eraser),
                "blur" => Some(ToolKind::Blur),
                "smudge" => Some(ToolKind::Smudge),
                "effpen" => Some(ToolKind::EffectPen),
                "scatter" => Some(ToolKind::Scatter),
                "binpen" => Some(ToolKind::Binary),
                "dotpen" => Some(ToolKind::PixelPen),
                "biners" => Some(ToolKind::BinaryEraser),
                _ => None,
            };
            if let Some(k) = brush {
                self.set_brush_tool(k);
                return true;
            }
            match t {
                "selpen" | "selers" => {
                    self.canvas_tool = None;
                    self.active_custom = None;
                    self.sel_pen = Some(t == "selers");
                }
                "bucket" => self.set_canvas_tool(CanvasTool::Bucket),
                "gradation" => self.set_canvas_tool(CanvasTool::Gradient),
                "rect" => self.set_canvas_tool(CanvasTool::Rect),
                "lasso" => self.set_canvas_tool(CanvasTool::Lasso),
                "zoom" => self.set_canvas_tool(CanvasTool::Zoom),
                "rotate" => self.set_canvas_tool(CanvasTool::Rotate),
                "hand" => self.set_canvas_tool(CanvasTool::Hand),
                "wand" => self.set_canvas_tool(CanvasTool::Wand),
                _ => return false,
            }
            return true;
        }
        match id {
            "Window_ShowPanels" => self.ui_cfg.show_all_panels = !self.ui_cfg.show_all_panels,
            "Window_FullScreen" => self.toggle_fullscreen(ctx),
            "Window_OpenReferenceImage" => self.choose_reference_images(),
            // SAI: View_New opens a view in the main window,
            // View_NewFloating a top-level window
            "View_New" => self.new_view(),
            "View_NewFloating" => self.new_reference_view(),
            "View_CloseAll" => self.request_close_all_views(),
            "View_ZoomIN" => zoom_at_pointer(self, 1.25),
            "View_ZoomOut" => zoom_at_pointer(self, 0.8),
            "View_Home" => self.reset_view_position(),
            "View_ScaleFit" => self.request_fit(),
            "View_Scale100" => self.zoom_to(1.0),
            "View_ScrollLeft" => scroll(self, Vec2::new(40.0, 0.0)),
            "View_ScrollRight" => scroll(self, Vec2::new(-40.0, 0.0)),
            "View_ScrollUp" => scroll(self, Vec2::new(0.0, 40.0)),
            "View_ScrollDown" => scroll(self, Vec2::new(0.0, -40.0)),
            "View_HRev" => self.view.toggle_mirror(area),
            "View_RotCCW" => {
                self.view.rotate_at(area, area.center(), -turn);
                self.auto_fit = false;
            }
            "View_RotCW" => {
                self.view.rotate_at(area, area.center(), turn);
                self.auto_fit = false;
            }
            "View_ResetAngle" => self.view.set_angle(area, 0.0),
            "Color_ExchgFgBg" => self.swap_colors(),
            "Color_SwitchTrcol" => self.toggle_transparent(),
            "Brush_IgnoreRuler" => self.toggle_shortcut_ignore_ruler(),
            "Brush_LineMode" => self.toggle_shortcut_line_mode(),
            "Brush_PrevPat" | "Brush_NextPat" => {
                let f = if id == "Brush_NextPat" {
                    1.15
                } else {
                    1.0 / 1.15
                };
                let limit = self.brush_size_limit();
                let b = self.brush_mut();
                b.size = (b.size * f).clamp(0.5, limit);
            }
            "Edit_Undo" => self.undo(),
            "Edit_UndoBatch" => self.history_batch(false),
            "Edit_RedoBatch" => self.history_batch(true),
            "Edit_Redo" => self.redo(),
            "Edit_Copy" if !busy => {
                self.copy();
            }
            "Edit_Cut" if !busy => self.cut(),
            "Edit_Paste" if !busy => self.paste(false),
            "Edit_SelectAll" => self.select_all(),
            "Selection_Erase" => self.deselect(),
            "Selection_Show" => self.show_selection = !self.show_selection,
            "File_New" => self.request(Pending::NewDocument),
            "File_Open" => self.run_act(super::Act::Open, ctx),
            "File_OpenCB" => self.request(Pending::NewFromClipboard),
            "File_Save" => self.run_act(super::Act::Save, ctx),
            "File_SaveAs" => self.run_act(super::Act::SaveAs, ctx),
            "Ruler_Show" => self.toggle_ruler(),
            "Layer_NewSymmetric" => self.new_symmetry_ruler(),
            "Brush_IgnoreSymmt" => self.ignore_symmetry = !self.ignore_symmetry,
            "Layer_Materialize" => self.materialize_symmetry(),
            "EffColor_Normal" => {
                self.run_act(super::Act::EffectColor(sumi_core::EffectColor::Normal), ctx)
            }
            "EffColor_Vivid" => {
                self.run_act(super::Act::EffectColor(sumi_core::EffectColor::Vivid), ctx)
            }
            "EffColor_Deep" => {
                self.run_act(super::Act::EffectColor(sumi_core::EffectColor::Deep), ctx)
            }
            "EffColor_Multiply" => self.run_act(
                super::Act::EffectColor(sumi_core::EffectColor::Multiply),
                ctx,
            ),
            "EffColor_Ver1" => {
                self.run_act(super::Act::EffectColor(sumi_core::EffectColor::Ver1), ctx)
            }
            "Window_ShowCsrInfo" => self.run_act(super::Act::CursorInfo, ctx),
            "Selection_CPs" => self.run_act(super::Act::SelectPen(false), ctx),
            "Selection_Strokes" => self.run_act(super::Act::SelectPen(true), ctx),
            "Selection_DeselAllCPs" => self.run_act(super::Act::ClearPenSelection, ctx),
            "Pers_Reset" => self.run_act(super::Act::ResetPerspective, ctx),
            "Ruler_CenVg" => self.run_act(
                super::Act::AlignPivot(sumi_core::persgrid::Axis::Green),
                ctx,
            ),
            "Ruler_CenVb" => {
                self.run_act(super::Act::AlignPivot(sumi_core::persgrid::Axis::Blue), ctx)
            }
            "Ruler_CenVr" => {
                self.run_act(super::Act::AlignPivot(sumi_core::persgrid::Axis::Red), ctx)
            }
            "Pers_FitVg" => self.run_act(
                super::Act::FitGridPlane(sumi_core::persgrid::RulerPlane::GreenRed),
                ctx,
            ),
            "Pers_FitVb" => self.run_act(
                super::Act::FitGridPlane(sumi_core::persgrid::RulerPlane::BlueRed),
                ctx,
            ),
            "Pers_FitVr" => self.run_act(
                super::Act::FitGridPlane(sumi_core::persgrid::RulerPlane::GreenBlue),
                ctx,
            ),
            "Layer_NewVp1" => self.new_perspective_ruler(1),
            "Layer_NewVp2" => self.new_perspective_ruler(2),
            "Layer_NewVp3" => self.new_perspective_ruler(3),
            "Layer_NewGrid2" => self.new_grid_layer(2),
            "Layer_NewGrid3" => self.new_grid_layer(3),
            "Brush_SnapNone" => self.set_grid_snap(0),
            "Brush_SnapLine" => self.set_grid_snap(1),
            "Brush_SnapKnot" => self.set_grid_snap(2),
            "Layer_ChangeVis" => self.toggle_layer_visibility(self.active_layer),
            "Layer_ShowAlone" => self.show_layer_alone(self.active_layer),
            "Layer_Marking" => self.mark_visibility(self.active_layer),
            "Layer_ChangeVisMarked" => {
                if let Some(id) = self.marked_visibility_folder() {
                    self.toggle_layer_visibility(id);
                }
            }
            "Layer_ShowAloneMarked" => {
                if let Some(id) = self.marked_visibility_folder() {
                    self.show_layer_alone(id);
                }
            }
            "Layer_Transform" => self.toggle_transform(),
            "FltColor_HueSat" => self.open_filter(filters::FilterKind::HueSaturation),
            "Layer_Erase" if !busy => self.clear_layer(),
            "Layer_Fill" if !busy => self.fill_layer(),
            "Layer_Transfer" if !busy => self.merge_down(true),
            "Layer_Merge" if !busy => self.merge_down(false),
            "Layer_MovOrdPrev" => crate::layers::raise_layer(self, true),
            "Layer_MovOrdNext" => crate::layers::raise_layer(self, false),
            "Layer_MovOrdToHead" => self.layer_to_end(true),
            "Layer_MovOrdToTail" => self.layer_to_end(false),
            "Layer_SelectPrev" => self.step_active(true),
            "Layer_SelectNext" => self.step_active(false),
            // Ctrl+arrows move 1 px, Alt+arrows (SAI: cut and move) too;
            // with Shift 10 px
            "Layer_NudgeLeft" | "Layer_CutNudgeLeft" => nudge(self, -self.nudge_step(ctx), 0),
            "Layer_NudgeRight" | "Layer_CutNudgeRight" => nudge(self, self.nudge_step(ctx), 0),
            "Layer_NudgeUp" | "Layer_CutNudgeUp" => nudge(self, 0, -self.nudge_step(ctx)),
            "Layer_NudgeDown" | "Layer_CutNudgeDown" => nudge(self, 0, self.nudge_step(ctx)),
            // multiple views and folder opening: not in sumi yet
            _ => return false,
        }
        true
    }

    fn nudge_step(&self, ctx: &egui::Context) -> i32 {
        if ctx.input(|i| i.modifiers.shift) {
            10
        } else {
            1
        }
    }

    /// Read the key table (at start-up and after the dialog).
    pub fn load_keymap(&mut self) {
        self.keymap = Keymap::load(&Keymap::path());
    }
}

#[cfg(test)]
mod tests {
    use super::document_shortcut;

    #[test]
    fn hidden_view_shortcut_guard_covers_edit_families() {
        for id in [
            "Edit_Undo",
            "Edit_Cut",
            "Layer_NudgeLeft",
            "Selection_Erase",
            "FltColor_HueSat",
            "Brush_SnapKnot",
        ] {
            assert!(document_shortcut(id));
        }
        for id in ["File_New", "File_Open", "View_New", "Window_ShowPanels"] {
            assert!(!document_shortcut(id));
        }
    }
}
