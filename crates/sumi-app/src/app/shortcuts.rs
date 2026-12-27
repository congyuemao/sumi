//! Keyboard shortcuts from the user's key table (SAI's 快捷键设置): every
//! key press is looked up in [`crate::keymap::Keymap`] first and runs its
//! action. A key that is one of SAI's defaults but that the user has taken
//! away from its action is swallowed, so the built-in handling in
//! `App::shortcuts` (which covers keys the table does not, like Enter, Esc
//! and holding Space) never runs it behind the user's back.

use eframe::egui::{self, Key, Modifiers};
use sumi_core::persgrid::{Axis, RulerPlane};
use sumi_core::{EffectColor, ToolKind};

use super::{Act, App, CanvasTool, GroupStep, ToolPick, filters};
use crate::keymap::{Chord, Keymap};

impl App {
    /// The action of a key-table id (the 快捷键设置 names), or `None`
    /// when sumi has nothing for it.
    pub(crate) fn act_for_id(id: &str) -> Option<Act> {
        if let Some(d) = id.strip_prefix("Brush_SetDens") {
            return d.parse().ok().map(Act::BrushDensity);
        }
        if let Some(group) = id.strip_prefix("ToolGroup_") {
            return Some(Act::ToolGroup(match group {
                "Prev" => GroupStep::Prev,
                "Next" => GroupStep::Next,
                n => GroupStep::Index(n.parse().ok()?),
            }));
        }
        if let Some(uid) = crate::keymap::custom_uid(id) {
            return Some(Act::Tool(ToolPick::Custom(uid)));
        }
        if let Some(t) = id.strip_prefix("Tool_") {
            let brush = |k| Some(Act::Tool(ToolPick::Brush(k)));
            let canvas = |c| Some(Act::Tool(ToolPick::Canvas(c)));
            return match t {
                "pencil" => brush(ToolKind::Pencil),
                "airbrush" => brush(ToolKind::Airbrush),
                "brush" => brush(ToolKind::Brush),
                "water" => brush(ToolKind::Watercolor),
                "marker" => brush(ToolKind::Marker),
                "eraser" => brush(ToolKind::Eraser),
                "blur" => brush(ToolKind::Blur),
                "smudge" => brush(ToolKind::Smudge),
                "effpen" => brush(ToolKind::EffectPen),
                "scatter" => brush(ToolKind::Scatter),
                "binpen" => brush(ToolKind::Binary),
                "dotpen" => brush(ToolKind::PixelPen),
                "biners" => brush(ToolKind::BinaryEraser),
                "selpen" | "selers" => Some(Act::Tool(ToolPick::SelectionPen(t == "selers"))),
                "bucket" => canvas(CanvasTool::Bucket),
                "gradation" => canvas(CanvasTool::Gradient),
                "rect" => canvas(CanvasTool::Rect),
                "lasso" => canvas(CanvasTool::Lasso),
                "zoom" => canvas(CanvasTool::Zoom),
                "rotate" => canvas(CanvasTool::Rotate),
                "hand" => canvas(CanvasTool::Hand),
                "wand" => canvas(CanvasTool::Wand),
                _ => None,
            };
        }
        Some(match id {
            "Window_ShowPanels" => Act::AllPanels,
            "Window_FullScreen" => Act::FullScreen,
            "Window_OpenReferenceImage" => Act::OpenReferenceImage,
            "Window_ShowCsrInfo" => Act::CursorInfo,
            // SAI: View_New opens a view in the main window,
            // View_NewFloating a top-level window
            "View_New" => Act::NewDockedView,
            "View_NewFloating" => Act::NewView,
            "View_Close" => Act::CloseDoc,
            "View_CloseAll" => Act::CloseAllViews,
            "View_Prev" => Act::StepView(false),
            "View_Next" => Act::StepView(true),
            "View_ZoomIN" => Act::ZoomAtCursor(true),
            "View_ZoomOut" => Act::ZoomAtCursor(false),
            "View_Home" => Act::ResetPosition,
            "View_ScaleFit" => Act::Fit,
            "View_Scale100" => Act::Zoom100,
            "View_ScrollLeft" => Act::ScrollView(1, 0),
            "View_ScrollRight" => Act::ScrollView(-1, 0),
            "View_ScrollUp" => Act::ScrollView(0, 1),
            "View_ScrollDown" => Act::ScrollView(0, -1),
            "View_HRev" => Act::MirrorView,
            "View_RotCCW" => Act::RotateView(false),
            "View_RotCW" => Act::RotateView(true),
            "View_ResetAngle" => Act::ResetAngle,
            "Color_ExchgFgBg" => Act::SwapColors,
            "Color_SwitchTrcol" => Act::ToggleTransparent,
            "Brush_IgnoreRuler" => Act::IgnoreRuler,
            "Brush_LineMode" => Act::LineMode,
            "Brush_IgnoreSymmt" => Act::IgnoreSymmetry,
            "Brush_PrevPat" => Act::BrushSize(false),
            "Brush_NextPat" => Act::BrushSize(true),
            "Brush_SnapNone" => Act::GridSnap(0),
            "Brush_SnapLine" => Act::GridSnap(1),
            "Brush_SnapKnot" => Act::GridSnap(2),
            "Edit_Undo" => Act::Undo,
            "Edit_Redo" => Act::Redo,
            "Edit_UndoBatch" => Act::UndoBatch,
            "Edit_RedoBatch" => Act::RedoBatch,
            "Edit_Copy" => Act::Copy,
            "Edit_Cut" => Act::Cut,
            "Edit_Paste" => Act::Paste,
            "Edit_SelectAll" => Act::SelectAll,
            "Selection_Erase" => Act::Deselect,
            "Selection_Show" => Act::ShowSelectionEdge,
            "Selection_CPs" => Act::SelectPen(false),
            "Selection_Strokes" => Act::SelectPen(true),
            "Selection_DeselAllCPs" => Act::ClearPenSelection,
            "File_New" => Act::New,
            "File_Open" => Act::Open,
            "File_OpenCB" => Act::FromClipboard,
            "File_Save" => Act::Save,
            "File_SaveAs" => Act::SaveAs,
            "EffColor_Normal" => Act::EffectColor(EffectColor::Normal),
            "EffColor_Vivid" => Act::EffectColor(EffectColor::Vivid),
            "EffColor_Deep" => Act::EffectColor(EffectColor::Deep),
            "EffColor_Multiply" => Act::EffectColor(EffectColor::Multiply),
            "EffColor_Ver1" => Act::EffectColor(EffectColor::Ver1),
            "FltColor_HueSat" => Act::Filter(filters::FilterKind::HueSaturation),
            "Ruler_Show" => Act::ToggleRuler,
            "Ruler_CenVg" => Act::AlignPivot(Axis::Green),
            "Ruler_CenVb" => Act::AlignPivot(Axis::Blue),
            "Ruler_CenVr" => Act::AlignPivot(Axis::Red),
            "Pers_Reset" => Act::ResetPerspective,
            "Pers_FitVg" => Act::FitGridPlane(RulerPlane::GreenRed),
            "Pers_FitVb" => Act::FitGridPlane(RulerPlane::BlueRed),
            "Pers_FitVr" => Act::FitGridPlane(RulerPlane::GreenBlue),
            "Layer_NewSymmetric" => Act::NewSymmetryRuler,
            "Layer_Materialize" => Act::MaterializeSymmetry,
            "Layer_NewVp1" => Act::NewPerspectiveRuler(1),
            "Layer_NewVp2" => Act::NewPerspectiveRuler(2),
            "Layer_NewVp3" => Act::NewPerspectiveRuler(3),
            "Layer_NewGrid2" => Act::NewGrid(2),
            "Layer_NewGrid3" => Act::NewGrid(3),
            "Layer_ChangeVis" => Act::ToggleVisibility,
            "Layer_ShowAlone" => Act::ShowAlone,
            "Layer_Marking" => Act::MarkVisibility,
            "Layer_ChangeVisMarked" => Act::ToggleMarkedVisibility,
            "Layer_ShowAloneMarked" => Act::ShowMarkedAlone,
            "Layer_Transform" => Act::FreeTransform,
            "Layer_Erase" => Act::ClearLayer,
            "Layer_Fill" => Act::Fill,
            "Layer_Transfer" => Act::TransferDown,
            "Layer_Merge" => Act::MergeDown,
            "Layer_MovOrdPrev" => Act::RaiseLayer(true),
            "Layer_MovOrdNext" => Act::RaiseLayer(false),
            "Layer_MovOrdToHead" => Act::LayerToEnd(true),
            "Layer_MovOrdToTail" => Act::LayerToEnd(false),
            "Layer_SelectPrev" => Act::StepActive(true),
            "Layer_SelectNext" => Act::StepActive(false),
            // Ctrl+arrows move 1 px, Alt+arrows (SAI: cut and move) too;
            // with Shift 10 px
            "Layer_NudgeLeft" | "Layer_CutNudgeLeft" => Act::Nudge(-1, 0),
            "Layer_NudgeRight" | "Layer_CutNudgeRight" => Act::Nudge(1, 0),
            "Layer_NudgeUp" | "Layer_CutNudgeUp" => Act::Nudge(0, -1),
            "Layer_NudgeDown" | "Layer_CutNudgeDown" => Act::Nudge(0, 1),
            _ => return None,
        })
    }

    /// The keys the user's table has for picking a tool; empty without one.
    pub(crate) fn tool_shortcut(keymap: &Keymap, pick: ToolPick) -> String {
        let act = Some(Act::Tool(pick));
        crate::keymap::actions()
            .iter()
            .filter(|a| Self::act_for_id(a.id) == act)
            .flat_map(|a| keymap.get(a.id))
            .map(Chord::label)
            .collect::<Vec<_>>()
            .join(crate::i18n::tr("，"))
    }

    /// Run the actions of this frame's key presses; consumed keys do not
    /// reach the built-in shortcuts.
    pub(super) fn run_keymap(&mut self, ctx: &egui::Context) {
        self.run_keymap_where(ctx, |_| true);
    }

    /// Floating views share drawing tools but keep document/window commands
    /// in the main view. Inactive document views only permit mirroring.
    pub(super) fn run_reference_keymap(&mut self, ctx: &egui::Context, editable: bool) {
        self.run_keymap_where(ctx, |act| act.in_reference_view(editable));
    }

    fn run_keymap_where(&mut self, ctx: &egui::Context, allowed: impl Fn(&Act) -> bool) {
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
                Some(id) if Self::act_for_id(&id).is_some_and(|a| allowed(&a)) => {
                    self.run_shortcut_action(&id, key, mods, repeat, ctx)
                }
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
    pub(crate) fn run_action(&mut self, id: &str, ctx: &egui::Context) -> bool {
        let Some(act) = Self::act_for_id(id) else {
            return false;
        };
        self.run_act(act, ctx);
        true
    }

    /// The view-switching keys of the key table (Ctrl+Tab and
    /// Shift+Ctrl+Tab by default), taken before text fields and Tab focus
    /// see them. `Some(true)`: the next view.
    pub(super) fn view_step_key(&self, ctx: &egui::Context) -> Option<bool> {
        let mut chords: Vec<(&Chord, bool)> = [("View_Prev", false), ("View_Next", true)]
            .into_iter()
            .flat_map(|(id, next)| self.keymap.get(id).iter().map(move |c| (c, next)))
            .collect();
        // egui ignores extra Shift and Alt, so the longer chord goes first.
        chords.sort_by_key(|(c, _)| std::cmp::Reverse(c.ctrl as u8 + c.shift as u8 + c.alt as u8));
        ctx.input_mut(|i| {
            chords
                .iter()
                .find(|(c, _)| {
                    c.egui_key()
                        .is_some_and(|k| i.consume_key(c.modifiers(), k))
                })
                .map(|(_, next)| *next)
        })
    }

    /// Read the key table (at start-up and after the dialog).
    pub fn load_keymap(&mut self) {
        self.keymap = Keymap::load(&Keymap::path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Key-table ids sumi has nothing for yet.
    const UNSUPPORTED: &[&str] = &["Layer_OpenFolder"];

    #[test]
    fn every_key_table_id_maps_to_an_action() {
        let missing: Vec<&str> = crate::keymap::actions()
            .iter()
            .map(|a| a.id)
            .filter(|id| App::act_for_id(id).is_none() && !UNSUPPORTED.contains(id))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
        for id in UNSUPPORTED {
            assert!(App::act_for_id(id).is_none(), "{id} is supported now");
        }
        assert_eq!(
            App::act_for_id("Tool_cell_42"),
            Some(Act::Tool(ToolPick::Custom(42)))
        );
        assert_eq!(App::act_for_id("Tool_cell_0"), None);
    }

    #[test]
    fn tool_shortcuts_follow_the_users_table() {
        let mut map = Keymap::defaults();
        let pencil = ToolPick::Brush(ToolKind::Pencil);
        assert_eq!(App::tool_shortcut(&map, pencil), "N");
        map.assign("Tool_pencil", vec![Chord::new(Key::P, Modifiers::SHIFT)]);
        assert_eq!(App::tool_shortcut(&map, pencil), "Shift+P");
        assert_ne!(
            App::tool_shortcut(&map, ToolPick::SelectionPen(false)),
            "Shift+P",
            "the selection pen is a pencil only inside"
        );
        map.assign("Tool_pencil", Vec::new());
        assert_eq!(App::tool_shortcut(&map, pencil), "");
    }

    #[test]
    fn hidden_view_guard_covers_edit_families() {
        for id in [
            "Edit_Undo",
            "Edit_Cut",
            "Layer_NudgeLeft",
            "Layer_ChangeVis",
            "Selection_Erase",
            "FltColor_HueSat",
            "Brush_SnapKnot",
        ] {
            assert!(App::act_for_id(id).unwrap().edits_document(), "{id}");
        }
        for id in ["File_New", "File_Open", "View_New", "Window_ShowPanels"] {
            assert!(!App::act_for_id(id).unwrap().edits_document(), "{id}");
        }
    }

    #[test]
    fn mcp_and_gesture_rules() {
        let act = |id| App::act_for_id(id).unwrap();
        for id in [
            "View_ZoomIN",
            "View_ScrollLeft",
            "View_HRev",
            "Window_FullScreen",
        ] {
            assert!(act(id).allowed_during_mcp(), "{id}");
        }
        for id in [
            "View_New",
            "View_CloseAll",
            "View_Next",
            "Edit_Undo",
            "Tool_pencil",
        ] {
            assert!(!act(id).allowed_during_mcp(), "{id}");
        }
        for id in [
            "Color_ExchgFgBg",
            "Brush_SetDens050",
            "Edit_Undo",
            "Brush_LineMode",
        ] {
            assert!(act(id).safe_during_gesture(), "{id}");
        }
        for id in [
            "Edit_Copy",
            "Layer_Merge",
            "Tool_pencil",
            "ToolGroup_Next",
            "Brush_SnapLine",
        ] {
            assert!(!act(id).safe_during_gesture(), "{id}");
        }
    }
}
