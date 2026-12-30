use super::*;

fn physical_key(key: Key, pressed: bool, repeat: bool) -> Step {
    Step::Events(vec![Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }])
}

/// A tool picked after the eraser end stays for the tip, the eraser end
/// erases on a pen layer whatever is in hand, and a custom tool comes back
/// after a visit to a layer of another type. Ends with the pencil.
fn tail_and_layer_type_keep_the_choice(s: &mut Vec<Step>) {
    use crate::app::pen::{PenMode, PenTool};
    fn stroke(s: &mut Vec<Step>, tail: bool) {
        let at = pos2(60.0, 100.0);
        s.push(Step::WinTab(vec![PenEvent::Down(at, 0.5)], tail));
        s.push(Step::WinTab(vec![PenEvent::Up(at)], tail));
    }
    stroke(s, true);
    s.push(Step::Do(|app| app.set_brush_tool(ToolKind::Airbrush)));
    stroke(s, false);
    s.push(Step::Do(|app| {
        check(
            "a tool picked after the eraser end stays",
            app.tool.brush() == ToolKind::Airbrush,
            format!("{:?}", app.tool.brush()),
        );
        stash("layer-type-raster", app.doc.active_layer as f32);
        app.select_builtin_preset(3, 5);
        app.new_pen_layer();
        check(
            "a pen layer takes a pen tool",
            app.pen_active() && app.tool.custom().is_none(),
            "",
        );
        app.select_pen_tool(PenTool::Pen, PenMode::Basic);
        app.set_canvas_tool(CanvasTool::Hand);
    }));
    stroke(s, true);
    s.push(Step::Do(|app| {
        check(
            "the eraser end draws nothing on a pen layer",
            app.pen.tool == PenTool::Eraser && app.pen_layer().is_some_and(|w| w.shapes.is_empty()),
            format!("{:?}", app.pen.tool),
        );
        app.select_pen_tool(PenTool::Pen, PenMode::Basic);
        app.set_active(stashed("layer-type-raster") as _, false);
        let back = app.tool.custom().map(|i| &app.custom_tools[i]);
        check(
            "the custom tool returns with a raster layer",
            back.is_some_and(|c| (c.set, c.cell) == (3, 5)),
            format!("{:?}", back.map(|c| (c.set, c.cell))),
        );
        app.set_brush_tool(ToolKind::Pencil);
    }));
}

fn symmetry_disable_shortcut(s: &mut Vec<Step>) {
    static SAVED: Mutex<Option<(crate::keymap::Keymap, bool, u32, bool)>> = Mutex::new(None);
    s.push(Step::Do(|app| {
        *SAVED.lock().unwrap() = Some((
            app.keymap.clone(),
            app.ui_cfg.spring_function,
            app.ui_cfg.spring_min_ms,
            app.ignore_symmetry,
        ));
        app.keymap.set(
            "Brush_IgnoreSymmt",
            vec![crate::keymap::Chord::new(Key::F9, Modifiers::NONE)],
        );
        app.ui_cfg.spring_function = false;
        app.ignore_symmetry = false;
    }));
    s.push(physical_key(Key::F9, true, false));
    s.push(physical_key(Key::F9, true, true));
    s.push(physical_key(Key::F9, false, false));
    s.push(Step::Do(|app| {
        check(
            "review14 OS repeat toggles symmetry only once",
            app.ignore_symmetry,
            "",
        );
        app.ui_cfg.spring_function = true;
        app.ui_cfg.spring_min_ms = 0;
    }));
    s.push(physical_key(Key::F9, true, false));
    s.push(physical_key(Key::F9, true, true));
    s.push(Step::Do(|app| {
        check(
            "review14 held symmetry shortcut ignores repeat",
            !app.ignore_symmetry,
            "",
        )
    }));
    s.push(physical_key(Key::F9, false, false));
    s.push(Step::Do(|app| {
        check(
            "review14 releasing symmetry shortcut restores initial flag",
            app.ignore_symmetry,
            "",
        );
        let (keys, spring, min, ignore) = SAVED.lock().unwrap().take().unwrap();
        app.keymap = keys;
        app.ui_cfg.spring_function = spring;
        app.ui_cfg.spring_min_ms = min;
        app.ignore_symmetry = ignore;
    }));
}

fn group_delete_shortcuts(s: &mut Vec<Step>) {
    static SAVED: Mutex<Option<(crate::keymap::Keymap, crate::ui::config::UiConfig, usize)>> =
        Mutex::new(None);
    s.push(Step::Do(|app| {
        *SAVED.lock().unwrap() = Some((app.keymap.clone(), app.ui_cfg.clone(), app.tool_ui.set));
        app.ui_cfg.spring_group = true;
        app.ui_cfg.spring_min_ms = 0;
        app.ui_cfg.repeat_group = false;
        app.keymap.set(
            "ToolGroup_Prev",
            vec![crate::keymap::Chord::new(Key::F9, Modifiers::NONE)],
        );
        app.extra_sets
            .extend(["review A".into(), "review B".into(), "review C".into()]);
        app.tool_ui.set = 2 + app.extra_sets.len(); // B
    }));
    s.push(physical_key(Key::F9, true, false));
    s.push(Step::Do(|app| {
        let a = 1 + app.extra_sets.len();
        check(
            "review12 held shortcut selects A before deletion",
            app.tool_ui.set == a,
            "",
        );
        app.delete_tool_set(a);
    }));
    s.push(physical_key(Key::F9, false, false));
    s.push(Step::Do(|app| {
        check(
            "review12 releasing after deleting A restores B",
            app.tool_ui.set == 2 + app.extra_sets.len(),
            "",
        );
        app.ui_cfg.spring_group = false;
        app.ui_cfg.repeat_group = true;
        app.extra_sets.push("review D".into());
        app.tool_ui.set = 3 + app.extra_sets.len(); // D
    }));
    keys(s, Key::F9, Modifiers::NONE); // D to C
    s.push(Step::Do(|app| {
        app.delete_tool_set(1 + app.extra_sets.len())
    })); // remove B
    keys(s, Key::F9, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "review12 repeated group shortcut restores shifted D",
            app.tool_ui.set == 3 + app.extra_sets.len(),
            "",
        );
        app.ui_cfg.spring_group = true;
        app.ui_cfg.repeat_group = false;
    }));
    s.push(physical_key(Key::F9, true, false)); // D to C
    s.push(Step::Do(|app| {
        app.delete_tool_set(3 + app.extra_sets.len()); // saved D
        app.tool_ui.set = 0;
    }));
    s.push(physical_key(Key::F9, false, false));
    s.push(Step::Do(|app| {
        check(
            "review12 deleting the saved group keeps the current group on release",
            app.tool_ui.set == 0,
            "",
        );
        app.delete_tool_set(3 + app.extra_sets.len()); // C
        let (keys, config, set) = SAVED.lock().unwrap().take().unwrap();
        app.keymap = keys;
        app.ui_cfg = config;
        app.tool_ui.set = set;
    }));
}

/// Deleting a tool group asks first; "no" keeps it, "yes" deletes it.
fn delete_waits_for_an_answer(s: &mut Vec<Step>) {
    use crate::app::ToolQuestion;
    fn ask(app: &mut App) {
        app.tool_question = Some(ToolQuestion::DeleteSet(3 + app.extra_sets.len()));
    }
    s.push(Step::Do(|app| {
        app.extra_sets.push("question".into());
        stash("question-sets", app.extra_sets.len() as f32);
        ask(app);
    }));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-tool-question", 1));
    s.push(Step::Do(|app| {
        check(
            "declining keeps the tool group",
            !app.modal_open() && app.extra_sets.len() == stashed("question-sets") as usize,
            app.extra_sets.len(),
        );
        ask(app);
    }));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-tool-question", 0));
    s.push(Step::Do(|app| {
        check(
            "confirming deletes the tool group",
            !app.modal_open() && app.extra_sets.len() + 1 == stashed("question-sets") as usize,
            app.extra_sets.len(),
        );
    }));
}

/// 记录工具的当前设置 / 还原已记录的工具设置: the two buttons under the size
/// grid, clicked for real.
pub(super) fn tool_record(s: &mut Vec<Step>) {
    use sumi_core::ToolKind;
    s.push(Step::Context(|_, ctx| {
        ctx.with_plugin(|p: &mut ViewInput| p.focused = Some(egui::ViewportId::ROOT));
    }));
    group_delete_shortcuts(s);
    symmetry_disable_shortcut(s);
    s.push(Step::Context(|_, ctx| {
        ctx.with_plugin(|p: &mut ViewInput| p.focused = None);
    }));
    s.push(Step::Do(|app| {
        let saved = app.tools_snapshot();
        let set = app.tool_ui.set;
        app.select_builtin_preset(2, 6);
        let factory = app.tool.custom().unwrap();
        app.duplicate_custom_cell(factory, 3, &[], false);
        let copy = app.tool.custom().unwrap();
        app.brush_mut().size = 7.;
        app.duplicate_custom_cell(copy, 3, &[0], true);
        let link = app.tool.custom().unwrap();
        app.forget_custom_tool();
        app.brush_mut().size = 20.;
        app.recorded.sel[0] = Some(app.brush().clone());
        app.brush_mut().size = 40.;
        app.recall_tool_settings();
        app.select_custom(link);
        let independent = app.brush().size == 7. && app.sel_brushes[0].size == 20.;
        app.brush_mut().size = 9.;
        app.select_custom(copy);
        let linked = app.brush().size == 9.;
        app.forget_custom_tool();
        let recalled = app.recall_is_on();
        app.recall_tool_settings();
        check(
            "review05 copied selection pen and link preserve base recall",
            independent && linked && recalled && app.brush().size == 40.,
            "",
        );
        app.restore_tools(saved);
        app.tool_ui.set = set;
    }));
    s.push(Step::Do(|app| app.set_brush_tool(ToolKind::Scatter)));
    static SAVED_SCATTER: Mutex<Option<sumi_core::BrushParams>> = Mutex::new(None);
    s.push(Step::Do(|app| {
        *SAVED_SCATTER.lock().unwrap() = Some(app.brush().clone());
        app.brush_mut()
            .scatter
            .get_or_insert_with(Default::default)
            .shape
            .clear();
        app.brush_mut().details.scatter_hardness = Some(100);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("scatter-hardness"));
    s.push(Step::Do(|app| {
        let hardness = app.brush().details.scatter_hardness.unwrap();
        check(
            "pictureless scatter hardness changes on click",
            (45..=55).contains(&hardness),
            hardness,
        );
        *app.brush_mut() = SAVED_SCATTER.lock().unwrap().take().unwrap();
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-shape-open"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        if let Some(egui::TextureId::Managed(id)) = app.preview_texture_id() {
            stash("brush-preview-id", id as f32);
        }
    }));
    s.push(Step::ShapeDrag("角度", 0.75, Some(true)));
    s.push(Step::ShapeDrag("角度", 0.75, Some(false)));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let angle=app.brush().scatter.as_ref().unwrap().angle;
        check("expanded scatter slider changes brush angle",angle>0.8 && angle<2.2,angle);
        check("stroke preview regenerated after angle edit",matches!(app.preview_texture_id(),Some(egui::TextureId::Managed(id)) if id as f32 != stashed("brush-preview-id")),"");
        stash("brush-angle",angle);
    }));
    s.push(Step::Screenshot("brush-settings.png"));
    use sumi_core::scatter::AngleControl;
    static PREVIOUS_DIRECTION: Mutex<AngleControl> = Mutex::new(AngleControl::Auto);
    s.push(Step::Do(|app| {
        *PREVIOUS_DIRECTION.lock().unwrap() = app.brush().scatter.as_ref().unwrap().angle_control;
    }));
    let direction = egui::Id::unique("sumi-stamp-direction");
    s.push(Step::RevealToolOption(direction));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-stamp-direction"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("sumi-stamp-direction", 2, 4));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let sc = app.brush_mut().scatter.as_mut().unwrap();
        check(
            "picture and scatter angle menu selects pen direction",
            sc.angle_control == AngleControl::Direction,
            "",
        );
        sc.angle_control = *PREVIOUS_DIRECTION.lock().unwrap();
    }));
    s.push(Step::RevealToolOption(egui::Id::unique("sumi-shape-open")));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-shape-open"));
    s.push(Step::Do(|app| {
        app.set_brush_tool(ToolKind::Pencil);
        app.set_brush_tool(ToolKind::Scatter);
        check(
            "scatter angle survives tool switch",
            app.brush().scatter.as_ref().unwrap().angle == stashed("brush-angle"),
            "",
        );
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Do(|app| {
        app.set_brush_tool(ToolKind::Pencil);
        stash("record_size", app.brush().size);
        app.recorded.brushes.retain(|b| b.tool != ToolKind::Pencil);
        app.recalls.clear();
        app.brush_mut().size = 12.0;
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        // As in SAI 2, 还原 uses a new tool's defaults when this tool has no
        // record. A second click restores the settings from before the recall.
        check(
            "recall without a record applies the tool type's defaults",
            *app.brush() == ToolKind::Pencil.basic_preset()
                && app.brush().size == 6.0
                && app.brush().sharpness == 0.72
                && app.recall_is_on(),
            app.brush().size,
        );
    }));
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "second click returns from the defaults",
            app.brush().size == 12.0 && !app.recall_is_on(),
            app.brush().size,
        );
    }));
    delete_waits_for_an_answer(s);
    s.push(Step::UiClick("sumi-tool-record"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "record waits for confirmation",
            app.modal_open() && app.recorded_settings().is_none(),
            "",
        );
    }));
    s.push(Step::DialogButton("sumi-tool-question", 1));
    s.push(Step::Do(|app| {
        check(
            "declining leaves the tool unrecorded",
            !app.modal_open() && app.recorded_settings().is_none(),
            "",
        );
    }));
    s.push(Step::UiClick("sumi-tool-record"));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-tool-question", 0));
    s.push(Step::Do(|app| {
        check(
            "record button keeps the tool's settings",
            app.recorded_settings().is_some_and(|b| b.size == 12.0),
            format!("{:?}", app.recorded_settings().map(|b| b.size)),
        );
        app.brush_mut().size = 30.0;
        app.brush_mut().density = 0.5;
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "recall button restores the record and turns red",
            app.brush().size == 12.0 && app.brush().density == 1.0 && app.recall_is_on(),
            format!("{} {}", app.brush().size, app.recall_is_on()),
        );
    }));
    s.push(Step::UiClick("sumi-tool-record"));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-tool-question", 0));
    s.push(Step::Do(|app| {
        check(
            "recording a recalled tool preserves its backup",
            app.recall_is_on(),
            "",
        );
        app.set_brush_tool(ToolKind::Airbrush);
        stash("record-airbrush-size", app.brush().size);
        app.brush_mut().size = 41.0;
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "second tool has its own recall",
            app.recall_is_on() && app.brush().size != 41.0,
            app.brush().size,
        );
        app.set_brush_tool(ToolKind::Pencil);
        check(
            "first tool is still recalled after switching back",
            app.recall_is_on(),
            "",
        );
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "clicking the red recall button takes it back",
            app.brush().size == 30.0 && app.brush().density == 0.5 && !app.recall_is_on(),
            format!("{} {}", app.brush().size, app.recall_is_on()),
        );
        app.set_brush_tool(ToolKind::Airbrush);
        check(
            "undoing pencil recall keeps the airbrush backup",
            app.recall_is_on(),
            "",
        );
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "undo restores the airbrush's own size",
            app.brush().size == 41.0 && !app.recall_is_on(),
            app.brush().size,
        );
        app.brush_mut().size = stashed("record-airbrush-size");
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        // a change after 还原 ends the red state: the next click recalls again
        app.brush_mut().size = 14.0;
        check(
            "editing after a recall ends the red state",
            !app.recall_is_on(),
            "recall still on",
        );
        app.brush_mut().size = 12.0;
        check(
            "returning to the recorded value cannot revive an old backup",
            !app.recall_is_on(),
            "",
        );
        app.brush_mut().size = 14.0;
        app.set_brush_tool(ToolKind::Airbrush);
        check(
            "records are kept per tool",
            app.recorded_settings().is_none() && !app.recall_is_on(),
            "airbrush has a record",
        );
        let saved = app.tools_snapshot();
        check(
            "the record is part of the saved tool settings",
            saved
                .recorded
                .brushes
                .iter()
                .any(|b| b.tool == ToolKind::Pencil && b.size == 12.0),
            saved.recorded.brushes.len(),
        );
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "recall works again after an edit",
            app.brush().size == 12.0 && app.recall_is_on(),
            app.brush().size,
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Screenshot("tool-record.png"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        stash("prefs-original", f32::from(app.brush().ver1_density))
    }));
    s.push(Step::UiClick("sumi-tool-options"));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        let id = egui::ViewportId::from_hash_of(("sumi-float", 4usize));
        check(
            "tool preference toggle pressed and viewport open",
            app.tool_options_pressed() && ctx.input(|i| i.raw.viewports.contains_key(&id)),
            "",
        );
    }));
    s.push(Step::ToolPrefsClick);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "floating checkbox edits active brush",
            f32::from(app.brush().ver1_density) != stashed("prefs-original"),
            "",
        )
    }));
    s.push(Step::Do(|app| {
        stash(
            "prefs-size-sensitivity",
            f32::from(app.brush().details.size_sensitivity),
        )
    }));
    s.push(Step::ToolPrefsSensitivity(true));
    s.push(Step::ToolPrefsSensitivity(false));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let s = app.brush().details.size_sensitivity;
        check(
            "floating size sensitivity slider changes active brush",
            f32::from(s) != stashed("prefs-size-sensitivity"),
            s,
        );
    }));
    s.push(Step::ToolPrefsScreenshot);
    s.push(Step::UiClick("sumi-tool-options"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "tool preference button closes window",
            !app.tool_options_pressed(),
            "",
        );
        app.brush_mut().ver1_density = stashed("prefs-original") != 0.0;
        app.brush_mut().details.size_sensitivity = stashed("prefs-size-sensitivity") as u16;
    }));
    s.push(Step::Do(|app| {
        app.recorded.brushes.retain(|b| b.tool != ToolKind::Pencil);
        app.recalls.clear();
        app.brush_mut().size = stashed("record_size");
        app.brush_mut().density = 1.0;
    }));
    tool_recall_links(s);
    tool_set_tabs_take_clicks(s);
    quick_bar_line_mode(s);
    tool_panel_splitters(s);
}

/// The quick bar's last button switches straight line mode on and off.
fn quick_bar_line_mode(s: &mut Vec<Step>) {
    let button = || egui::Id::unique(("sumi-quick", "line".to_owned()));
    s.push(Step::Do(|app| {
        check(
            "straight line mode starts off",
            !app.shortcut_line_mode(),
            "",
        );
    }));
    s.push(Step::UiNamedId("straight line button", button()));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "the quick bar's line button turns straight line mode on",
            app.shortcut_line_mode(),
            "",
        );
    }));
    s.push(Step::UiNamedId("straight line button", button()));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "the quick bar's line button turns straight line mode off",
            !app.shortcut_line_mode(),
            "",
        );
    }));
}

/// Dragging the splitters under the tool grid and the upper brush size
/// list changes their heights; neither goes below one row.
fn tool_panel_splitters(s: &mut Vec<Step>) {
    fn drag(s: &mut Vec<Step>, id: &'static str, dy: f32) {
        s.push(Step::UiDragV(id, 0.0, None));
        s.push(Step::Wait);
        s.push(Step::UiDragV(id, 0.0, Some(true)));
        s.push(Step::Wait);
        s.push(Step::UiDragV(id, dy / 2.0, None));
        s.push(Step::Wait);
        s.push(Step::UiDragV(id, dy, None));
        s.push(Step::Wait);
        s.push(Step::UiDragV(id, dy, Some(false)));
        s.push(Step::Wait);
    }
    s.push(Step::Do(|app| {
        stash("grid-height", app.ui_cfg.tool_grid_height);
        stash(
            "size-on-top",
            f32::from(u8::from(app.ui_cfg.size_list_on_top)),
        );
        stash("size-height", app.ui_cfg.size_list_height);
        app.ui_cfg.tool_grid_height = crate::ui::config::TOOL_GRID_HEIGHT;
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
    drag(s, "sumi-tool-grid-resize", 40.0);
    s.push(Step::Do(|app| {
        let h = app.ui_cfg.tool_grid_height;
        let grown = crate::ui::config::TOOL_GRID_HEIGHT + 40.0 / app.metrics.scale;
        check(
            "dragging the tool grid splitter down makes the grid higher",
            (h - grown).abs() <= 1.0,
            format!("{h} instead of {grown}"),
        );
    }));
    drag(s, "sumi-tool-grid-resize", -600.0);
    s.push(Step::Do(|app| {
        let h = app.ui_cfg.tool_grid_height;
        check(
            "the tool grid keeps at least one row",
            (h - crate::ui::config::TOOL_GRID_MIN).abs() < 0.5,
            h,
        );
        app.ui_cfg.tool_grid_height = stashed("grid-height");
        app.ui_cfg.size_list_on_top = true;
        app.ui_cfg.size_list_height = 0.0;
    }));
    s.push(Step::Wait);
    drag(s, "sumi-size-list-resize", 30.0);
    s.push(Step::Do(|app| {
        let h = app.ui_cfg.size_list_height * app.metrics.scale;
        let grown = app.min_size_grid_height() + 30.0;
        check(
            "dragging the size list splitter down makes the list higher",
            (h - grown).abs() <= 1.0,
            format!("{h} instead of {grown}"),
        );
    }));
    drag(s, "sumi-size-list-resize", -600.0);
    s.push(Step::Do(|app| {
        let one_row = app.size_cell_height() + 4.0;
        let h = app.top_size_list_height();
        check(
            "the size list above the settings keeps at least one row",
            (h - one_row).abs() < 0.5,
            format!("{h} instead of {one_row}"),
        );
        app.ui_cfg.size_list_on_top = stashed("size-on-top") != 0.0;
        app.ui_cfg.size_list_height = stashed("size-height");
    }));
    s.push(Step::Wait);
}

/// A real click on a tool-set tab switches to it (the tab's right-click
/// menu once sat on top of it and took every click).
fn tool_set_tabs_take_clicks(s: &mut Vec<Step>) {
    fn shows(app: &App, set: usize) {
        check(
            "clicking a tool-set tab shows that set",
            app.tool_ui.set == set,
            format!("{} instead of {set}", app.tool_ui.set),
        );
    }
    let tab = |set: usize| egui::Id::unique(("sumi-toolset", set));
    s.push(Step::UiNamedId("二值 tool group", tab(1)));
    s.push(Step::Wait);
    s.push(Step::Do(|app| shows(app, 1)));
    s.push(Step::UiNamedId("basic tool group", tab(0)));
    s.push(Step::Wait);
    s.push(Step::Do(|app| shows(app, 0)));
}

pub(super) fn tool_recall_links(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        let first = 4 + app.extra_sets.len();
        stash("recall-source-set", first as f32);
        app.extra_sets
            .extend(["还原源".into(), "链接组".into(), "保留组".into()]);
        let mut brush = ToolKind::Pencil.basic_preset();
        brush.size = 45.0;
        app.copy_tool(brush, "源笔", first, &[], None);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        let first = stashed("recall-source-set") as usize;
        let source = app.tool.custom().unwrap();
        app.link_custom_to_set(source, first + 1);
        check("new link sees the source recall", app.recall_is_on(), "");
        app.link_custom_to_set(source, first + 1);
        let redundant = app.tool.custom().unwrap();
        app.delete_custom(redundant);
        app.select_custom(source);
        check(
            "deleting one link keeps the shared backup",
            app.recall_is_on(),
            "",
        );
        app.link_custom_to_set(source, first + 2);
        app.duplicate_custom_cell(source, first, &[], false);
        check(
            "ordinary copy has no pre-recall backup",
            !app.recall_is_on(),
            "",
        );
        app.brush_mut().size = 57.0;
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        let first = stashed("recall-source-set") as usize;
        let copy = app.tool.custom().unwrap();
        check(
            "ordinary copy can be recalled separately",
            app.recalls.len() == 2 && app.recall_is_on(),
            app.recalls.len(),
        );
        app.delete_custom(copy);
        let source = app
            .custom_tools
            .iter()
            .position(|c| c.set == first)
            .unwrap();
        app.delete_custom(source);
        let survivor = app
            .custom_tools
            .iter()
            .position(|c| c.set == first + 2)
            .unwrap();
        app.select_custom(survivor);
        check(
            "deleting a source transfers only its live backup",
            app.recall_is_on() && app.recalls.len() == 1,
            app.recalls.len(),
        );
        app.delete_tool_set(first + 1);
        check(
            "deleting the promoted source group preserves the surviving link",
            app.recall_is_on(),
            "",
        );
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        check(
            "surviving link cancels to the original source size",
            !app.recall_is_on() && app.brush().size == 45.0,
            app.brush().size,
        );
    }));
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        let first = stashed("recall-source-set") as usize;
        app.delete_tool_set(first + 1);
        app.copy_tool(ToolKind::Pencil.basic_preset(), "新笔", first, &[], None);
        check(
            "last link deletion leaves no backup for a replacement tool",
            app.recalls.is_empty() && !app.recall_is_on(),
            app.recalls.len(),
        );
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-tool-recall"));
    s.push(Step::Do(|app| {
        let first = stashed("recall-source-set") as usize;
        check(
            "replacement tool can create its own backup",
            app.recall_is_on(),
            "",
        );
        app.restore_tools(app.tools_snapshot());
        check(
            "reloading tools discards session-only recall backups",
            app.recalls.is_empty() && !app.recall_is_on(),
            "",
        );
        app.delete_tool_set(first);
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
    // The pressure controls can leave the tab strip scrolled behind the
    // menu bar. Reveal it before clicking, just like the lower controls.
    let basic = egui::Id::unique(("sumi-toolset", 0usize));
    s.push(Step::RevealToolOption(basic));
    s.push(Step::Wait);
    s.push(Step::UiNamedId("basic tool group", basic));
}

fn ver1_packet_stroke(s: &mut Vec<Step>) {
    use crate::tablet::Packet;
    use crate::ui::config::TabletApi;
    use sumi_core::stabilizer::{Level, StabilizerMode};

    fn packets(app: &App, ctx: &egui::Context, samples: &[(f32, u32)]) -> Vec<Packet> {
        samples
            .iter()
            .map(|&(x, pressure)| {
                let at = app.view.to_screen(app.canvas_area, pos2(x, 44.0));
                Packet {
                    client_pos: Some((at.to_vec2() * ctx.pixels_per_point()).to_pos2()),
                    pressure: 100 + pressure,
                    buttons: u32::from(pressure > 0),
                    cursor: 7,
                    tip_angle: Some(x * 2.0),
                    ..Default::default()
                }
            })
            .collect()
    }

    s.push(Step::Context(|app, ctx| {
        // WinTab polls only while the main window has focus; the test
        // desktop may leave OS focus elsewhere. The synthetic pen owns it.
        ctx.with_plugin(|p: &mut ViewInput| p.focused = Some(egui::ViewportId::ROOT));
        app.new_document(256, 128, false);
        app.ui_cfg.tablet_api = TabletApi::WinTab;
        app.tablet.fake(vec![]);
        app.stabilizer = Level::Plain(2);
        app.brush_mut().details.stabilizer_mode = StabilizerMode::Ver1;
    }));
    s.push(Step::Wait);
    s.push(Step::Context(|app, ctx| {
        let first = packets(
            app,
            ctx,
            &[
                (10., 0),
                (20., 0),
                (30., 900),
                (45., 900),
                (60., 900),
                (70., 0),
            ],
        );
        app.tablet.fake(first);
    }));
    s.push(Step::Context(|app, ctx| {
        check(
            "Ver.1 pen lift retains the stroke after the first zero packet",
            app.busy() && app.doc.editor.document().layers[0].tiles.is_empty(),
            "",
        );
        check(
            "WinTab delivers each packet's own direction through lift",
            app.tablet
                .frame_packets()
                .iter()
                .map(|p| p.tip_angle)
                .eq([20., 40., 60., 90., 120., 140.].map(Some)),
            "",
        );
        let hover = packets(app, ctx, &[(80., 0), (90., 0)]);
        app.tablet.fake(hover);
    }));
    s.push(Step::Context(|app, ctx| {
        check(
            "Ver.1 hovering to zero commits the captured stroke",
            !app.busy() && app.doc.editor.document().layers[0].pixel(45, 44)[3] > 0.0,
            "",
        );
        ctx.with_plugin(|p: &mut ViewInput| p.focused = None);
        app.ui_cfg.tablet_api = TabletApi::WindowsInk;
    }));
    s.push(Step::Mouse(vec![
        MouseEvent::Down(pos2(80., 80.)),
        MouseEvent::Move(pos2(130., 80.)),
        MouseEvent::Up(pos2(130., 80.)),
    ]));
    s.push(Step::Do(|app| {
        check(
            "Ver.1 mouse lift commits without hover packets",
            !app.busy() && app.doc.editor.document().layers[0].pixel(95, 80)[3] > 0.0,
            "",
        );
        app.stabilizer = Level::Plain(3);
        app.brush_mut().details.stabilizer_mode = StabilizerMode::Inherit;
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
}

pub(super) fn wintab(s: &mut Vec<Step>) {
    use crate::ui::config::{TabletApi, UiConfig};
    s.push(Step::Do(|app| {
        stash("wintab-document-count", app.doc_count() as f32);
        for (name, ok) in crate::tablet::selftest() {
            check(name, ok, "driver-free backend checks");
        }
        let default: UiConfig = serde_json::from_str("{}").unwrap();
        check(
            "old settings default to Windows Ink",
            default.tablet_api == TabletApi::WindowsInk,
            "missing field",
        );
        let root = std::path::PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        let mut config = app.ui_cfg.clone();
        config.tablet_api = TabletApi::WinTabVer1;
        config.tablet_mouse_mode = true;
        config.tablet_mouse_speed = 160;
        let path = root.join("wintab-settings.json");
        check(
            "WinTab settings round trip",
            config.save(&path).is_ok() && UiConfig::load(&path) == config,
            "isolated settings file",
        );
        app.open_settings();
        let draft = &mut app.settings.as_mut().unwrap().config;
        draft.tablet_api = TabletApi::WinTab;
        draft.tablet_mouse_mode = false;
    }));
    let tablet_item = |row: usize| egui::Id::unique(("sumi-settings-item", 0usize, row));
    // elsewhere the page offers no choice of API
    if cfg!(windows) {
        s.push(Step::UiNamedId(
            "inactive mouse mode",
            tablet_item(7).with(2),
        ));
        s.push(Step::Do(|app| {
            check(
                "ordinary WinTab leaves legacy mouse mode disabled",
                !app.settings.as_ref().unwrap().config.tablet_mouse_mode,
                "",
            );
        }));
        s.push(Step::UiNamedId("WinTab Ver.1 API", tablet_item(4)));
        s.push(Step::UiNamedId("WinTab mouse mode", tablet_item(7).with(2)));
        s.push(Step::UiNamedId(
            "WinTab relative speed",
            tablet_item(7).with(3),
        ));
        s.push(Step::Do(|app| {
            let draft = &app.settings.as_ref().unwrap().config;
            check(
                "WinTab Ver.1 relative coordinates and speed",
                draft.tablet_api == TabletApi::WinTabVer1
                    && draft.tablet_mouse_mode
                    && (108..=112).contains(&draft.tablet_mouse_speed),
                format!("speed={}%", draft.tablet_mouse_speed),
            );
        }));
        s.push(Step::UiNamedId("WinTab pen mode", tablet_item(7).with(1)));
        s.push(Step::Do(|app| {
            let draft = &app.settings.as_ref().unwrap().config;
            check(
                "WinTab Ver.1 absolute coordinates",
                !draft.tablet_mouse_mode,
                "pen mode selected",
            );
        }));
    }
    s.push(Step::Screenshot("settings-wintab.png"));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        check(
            "WinTab settings cancel",
            app.ui_cfg.tablet_api == TabletApi::WindowsInk,
            "draft discarded",
        );
        app.new_document(256, 128, false);
        app.stabilizer = sumi_core::stabilizer::Level::Plain(3);
        app.ui_cfg.min_pressure = 0.2;
        app.ui_cfg.pen_tail_eraser = true;
        app.set_brush_tool(ToolKind::Pencil);
        *app.brush_mut() = ToolKind::Pencil.preset();
        app.brush_mut().size = 24.0;
    }));
    ver1_packet_stroke(s);
    // Compare the complete committed raster with exactly the same Ink input,
    // including stabilization and a nonzero minimum-pressure threshold.
    for api in [TabletApi::WindowsInk, TabletApi::WinTab] {
        if api == TabletApi::WinTab {
            s.push(Step::Do(|app| {
                *TABLET_PIXELS.lock().unwrap() = Some(app.doc.editor.document().render_rgba8());
                app.new_document(256, 128, false);
                app.open_settings();
                app.settings.as_mut().unwrap().config.tablet_api = TabletApi::WinTab;
                app.tablet.fake(Vec::new());
            }));
            s.push(Step::Keys(vec![(Key::Enter, Modifiers::NONE)]));
            s.push(Step::Do(|app| {
                app.tablet.fake(Vec::new());
                check(
                    "WinTab settings apply without restart",
                    app.ui_cfg.tablet_api == TabletApi::WinTab && app.tablet.active(),
                    app.tablet.status(),
                );
            }));
        }
        let events = [
            PenEvent::Down(pos2(35.0, 50.0), 0.1),
            PenEvent::Move(pos2(55.0, 50.0), 0.3),
            PenEvent::Move(pos2(85.0, 50.0), 0.6),
            PenEvent::Move(pos2(120.0, 50.0), 0.9),
            PenEvent::Move(pos2(160.0, 50.0), 0.9),
            PenEvent::Move(pos2(185.0, 50.0), 0.4),
            PenEvent::Up(pos2(185.0, 50.0)),
        ];
        for event in events {
            s.push(if api == TabletApi::WinTab {
                Step::WinTab(vec![event], false)
            } else {
                Step::Pen(vec![event])
            });
        }
    }
    s.push(Step::Do(|app| {
        let expected = TABLET_PIXELS.lock().unwrap().take().unwrap();
        let painted = app.doc.editor.document().render_rgba8();
        check(
            "WinTab matches Ink stroke pixels",
            expected == painted
                && painted
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[..3] != [255; 3]),
            "pressure, minimum pressure, stabilizer; competing Ink ignored",
        );
        stash(
            "wintab-alpha",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(150, 50)[3],
        );
    }));
    s.push(Step::WinTab(
        vec![PenEvent::Down(pos2(140.0, 50.0), 1.0)],
        true,
    ));
    s.push(Step::WinTab(
        vec![PenEvent::Move(pos2(160.0, 50.0), 1.0)],
        true,
    ));
    s.push(Step::WinTab(vec![PenEvent::Up(pos2(160.0, 50.0))], true));
    s.push(Step::Do(|app| {
        check(
            "WinTab eraser end selects eraser",
            app.tool.brush() == ToolKind::Eraser,
            "same tool switching path",
        );
        check(
            "WinTab eraser end removes pixels",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(150, 50)[3]
                < stashed("wintab-alpha"),
            "committed eraser stroke",
        );
        check(
            "WinTab release clears force",
            app.tablet.force().is_none(),
            "mouse cannot inherit last contact",
        );
    }));
    s.push(Step::WinTab(
        vec![PenEvent::Down(pos2(40.0, 90.0), 0.5)],
        false,
    ));
    s.push(Step::WinTab(vec![PenEvent::Up(pos2(40.0, 90.0))], false));
    s.push(Step::Do(|app| {
        check(
            "WinTab tip restores brush",
            app.tool.brush() == ToolKind::Pencil,
            "previous tool restored",
        );
    }));
    tail_and_layer_type_keep_the_choice(s);
    s.push(Step::Do(|app| {
        let mut config = app.ui_cfg.clone();
        config.tablet_api = TabletApi::WindowsInk;
        config.min_pressure = 0.0;
        app.apply_settings(config);
        app.stabilizer = sumi_core::stabilizer::Level::default();
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "WinTab live switch back to Ink",
            !app.tablet.active() && app.tablet.status() == "数位板：Windows Ink",
            app.tablet.status(),
        );
        while app.doc_count() > stashed("wintab-document-count") as usize {
            app.run_pending(crate::app::Pending::CloseDoc);
        }
    }));
}

fn stabilizer_mode_preferences(s: &mut Vec<Step>) {
    use sumi_core::stabilizer::StabilizerMode;
    s.push(Step::Do(|app| {
        stash("saved-ver1-taper", f32::from(app.ui_cfg.ver1_stroke_taper));
        app.ui_cfg.ver1_stroke_taper = false;
        app.open_settings();
        app.settings.as_mut().unwrap().page = 4;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        app.settings.as_mut().unwrap().scroll[4] = f32::MAX;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiClick("settings-ver1-taper"));
    s.push(Step::Do(|app| {
        check(
            "Ver.1 taper is staged until settings are confirmed",
            app.settings.as_ref().unwrap().config.ver1_stroke_taper
                && !app.ver1_stabilizer_enabled(),
            "",
        );
    }));
    s.push(Step::DialogButton("sumi-settings", 0));
    s.push(Step::Do(|app| {
        check(
            "an inherited tool follows the confirmed Ver.1 taper",
            app.brush().details.stabilizer_mode == StabilizerMode::Inherit
                && app.ver1_stabilizer_enabled(),
            "",
        );
        app.open_tool_properties("像素笔");
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiClick("tp-stab"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("tp-stab", 1, 3));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-tool-props", 0));
    s.push(Step::Do(|app| {
        let tools = app.tools_snapshot();
        check(
            "explicit normal overrides the global Ver.1 choice and persists for this tool",
            !app.ver1_stabilizer_enabled()
                && tools.brushes.iter().any(|b| {
                    b.tool == ToolKind::PixelPen
                        && b.details.stabilizer_mode == StabilizerMode::Normal
                }),
            "",
        );
        app.open_tool_properties("像素笔");
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiClick("tp-stab"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("tp-stab", 2, 3));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-tool-props", 1));
    s.push(Step::Do(|app| {
        check(
            "cancelling a tool mode edit keeps the saved normal mode",
            app.brush().details.stabilizer_mode == StabilizerMode::Normal
                && !app.ver1_stabilizer_enabled(),
            "",
        );
        let set = 4 + app.extra_sets.len();
        app.extra_sets.push("修正测试".into());
        app.copy_tool(app.brush().clone(), "源笔", set, &[], None);
        let source = app.tool.custom().unwrap();
        app.duplicate_custom_cell(source, set, &[], true);
        app.brush_mut().details.stabilizer_mode = StabilizerMode::Ver1;
        app.ui_cfg.ver1_stroke_taper = false;
        app.select_custom(source);
        check(
            "editing a linked tool changes its source even with global Ver.1 off",
            app.ver1_stabilizer_enabled(),
            "",
        );
        app.delete_tool_set(set);
        app.set_brush_tool(ToolKind::PixelPen);
        check(
            "the original brush remains independent of its copy",
            app.brush().details.stabilizer_mode == StabilizerMode::Normal,
            "",
        );
        app.ui_cfg.ver1_stroke_taper = stashed("saved-ver1-taper") != 0.0;
    }));
}

pub(super) fn brush_input_controls(s: &mut Vec<Step>) {
    use crate::app::tools_store::ToolsFile;
    static SAVED: Mutex<Option<(Color, bool, bool, bool)>> = Mutex::new(None);
    s.push(Step::Do(|app| {
        let path = ToolsFile::path().with_file_name("before-brush-input.json");
        app.tools_snapshot().save(&path).unwrap();
        *SAVED.lock().unwrap() = Some((
            app.color,
            app.transparent_paint,
            app.pick_merged,
            app.ui_cfg.alt_pick,
        ));
        app.new_document(160, 128, false);
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::PasteImage {
            above: None,
            name: None,
            x: 8,
            y: 8,
            width: 8,
            height: 8,
            rgba: [255, 0, 0, 128].repeat(64),
        }) else {
            panic!("pixel picker fixture")
        };
        app.set_active(layer, false);
        app.set_brush_tool(ToolKind::PixelPen);
        *app.brush_mut() = ToolKind::PixelPen.preset();
        app.pick_merged = true;
        app.ui_cfg.alt_pick = true;
        app.stabilizer = sumi_core::stabilizer::Level::Plain(1);
        app.color = Color([0, 0, 255]);
    }));
    stabilizer_mode_preferences(s);
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiClick("pixel-picker-mode"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("pixel-picker-mode", 1, 2));
    s.push(Step::Wait);
    click(s, pos2(12.5, 12.5), Modifiers::ALT);
    s.push(Step::Do(|app| {
        let raw = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .pixel(12, 12);
        let (_, opacity) = sumi_core::brush::pixel_pen_sample(raw);
        check(
            "pixel pen picks active layer ARGB over paper",
            app.brush().details.layer_argb
                && app.brush().details.pixel_opacity == opacity
                && opacity < 255
                && app.color == Color([255, 0, 0])
                && !app.transparent_paint,
            format!("{:?}, {}", app.color, app.brush().details.pixel_opacity),
        );
        app.open_tool_properties("像素笔");
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiClick("tp-curve"));
    s.push(Step::Wait);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "tool properties commit curve interpolation",
            !app.modal_open() && app.brush().details.curve_interpolation,
            "",
        );
    }));
    drag_path(s, &[pos2(20.5, 52.5), pos2(84.5, 52.5), pos2(84.5, 116.5)]);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        let peak = (19..83)
            .flat_map(|x| (43..51).map(move |y| layer.pixel(x, y)[3]))
            .fold(0.0_f32, f32::max);
        let end = (83..87)
            .flat_map(|x| (112..116).map(move |y| layer.pixel(x, y)))
            .max_by(|a, b| a[3].total_cmp(&b[3]))
            .unwrap();
        let alpha = f32::from(app.brush().details.pixel_opacity) / 255.;
        check(
            "curved pixel stroke leaves chord with sampled opacity",
            (peak - alpha).abs() < 0.001 && peak > 0.45,
            peak,
        );
        check(
            "curve flush paints the final pixel-pen segment",
            (end[3] - alpha).abs() < 0.001 && end[0] == end[3],
            format!("{end:?}"),
        );
    }));
    click(s, pos2(132.5, 8.5), Modifiers::ALT);
    s.push(Step::Do(|app| {
        check(
            "empty ARGB pixel retains RGB and selects zero opacity",
            app.brush().details.pixel_opacity == 0
                && app.color == Color([255, 0, 0])
                && !app.transparent_paint,
            "",
        );
    }));
    s.push(Step::UiClick("pixel-picker-mode"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("pixel-picker-mode", 0, 2));
    s.push(Step::Wait);
    click(s, pos2(12.5, 12.5), Modifiers::ALT);
    s.push(Step::Do(|app| {
        check(
            "normal picker leaves pixel pen opacity alone",
            !app.brush().details.layer_argb && app.brush().details.pixel_opacity == 0,
            "",
        );
        let ink =
            PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("curve-import/ink");
        std::fs::create_dir_all(&ink).unwrap();
        for (name, data) in [
            ("_0.saitset", "curgid=I:1\n.\n0=1"),
            ("_1.saitgrp", "name=U:曲线工具\n.\n0=1"),
            (
                "1.saitdat",
                "tidstr=S:inkpen\nname=U:自由线\nbzintf=I:1\ntabflt=I:2\ntfmode=I:2\ncursize=I:10",
            ),
        ] {
            std::fs::write(ink.join(name), data).unwrap();
        }
        let index = app.custom_tools.len();
        let message = app.import_tools_from(&ink);
        let imported = app.custom_tools.get(index).is_some_and(|c| {
            c.pen.is_some()
                && c.params.details.curve_interpolation
                && c.smoothing == Some(1)
                && c.params.details.stabilizer_mode == sumi_core::stabilizer::StabilizerMode::Ver1
        });
        check(
            "native freehand pen imports its curve, smoothing level and Ver.1 mode",
            imported,
            message,
        );
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddPenLayer {
            name: None,
            above: Some(app.doc.active_layer),
            parent: None,
        }) else {
            return;
        };
        app.set_active(layer, false);
        if imported {
            app.select_custom(index);
        }
    }));
    drag_path(s, &[pos2(20.5, 52.5), pos2(84.5, 52.5), pos2(84.5, 116.5)]);
    s.push(Step::Do(|app| {
        check(
            "imported freehand stroke commits a vector path",
            app.pen_layer().is_some_and(|w| w.path_count() == 1),
            "",
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        let path = ToolsFile::path().with_file_name("before-brush-input.json");
        app.restore_tools(ToolsFile::load(&path).unwrap());
        (
            app.color,
            app.transparent_paint,
            app.pick_merged,
            app.ui_cfg.alt_pick,
        ) = SAVED.lock().unwrap().take().unwrap();
    }));
}

/// With shape details open and the isolated asset root installed, choose
/// pen-tip direction in the UI and rotate one off-centre tuft mid-stroke.
fn bristle_packet_direction(s: &mut Vec<Step>) {
    use crate::tablet::Packet;
    use crate::ui::config::TabletApi;
    use sumi_core::brush::{BrushShape, ShapeKind};

    const TUFT: &str = "自测笔尖方位";
    s.push(Step::Do(|app| {
        let mut grid = Document::new(63, 63, None).unwrap();
        grid.layers[0].set_pixel(53, 31, [0., 0., 0., 1.]);
        let kind = AssetKind::Bristle;
        if texture::path(kind, TUFT).is_none() {
            texture::create_from_layer(
                &grid,
                grid.layers[0].id,
                kind,
                kind.default_image_type(),
                TUFT,
            )
            .unwrap();
        }
        app.apply_asset_roots();
        app.stabilizer = sumi_core::stabilizer::Level::Plain(0);
        *app.brush_mut() = sumi_core::BrushParams {
            size: 40.,
            shape: Some(BrushShape {
                kind: ShapeKind::Bristle,
                name: TUFT.into(),
                strength: 1.,
                scale: 100,
                bristle: Default::default(),
            }),
            ..ToolKind::Pencil.preset()
        };
    }));
    s.push(Step::Wait);
    s.push(Step::RevealToolOption(egui::Id::unique(
        "sumi-bristle-direction",
    )));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-bristle-direction"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("sumi-bristle-direction", 2, 3));
    s.push(Step::Wait);
    s.push(Step::Context(|app, ctx| {
        check(
            "bristle tip-direction menu selects mode 2",
            app.brush()
                .shape
                .as_ref()
                .is_some_and(|s| s.bristle.direction == 2),
            "",
        );
        ctx.with_plugin(|p: &mut ViewInput| p.focused = Some(egui::ViewportId::ROOT));
        app.ui_cfg.tablet_api = TabletApi::WinTab;
        let packets = [
            (30.5, 42.5, Some(0.), true),
            (75.5, 42.5, Some(0.), true),
            (115.5, 42.5, Some(90.), true),
            (180.5, 42.5, Some(90.), true),
            (180.5, 42.5, Some(90.), false),
            (100.5, 78.5, None, true),
            (100.5, 105.5, None, true),
            (100.5, 105.5, None, false),
        ]
        .map(|(x, y, tip_angle, down)| {
            let s = app.view.to_screen(app.canvas_area, pos2(x, y));
            Packet {
                client_pos: Some((s.to_vec2() * ctx.pixels_per_point()).to_pos2()),
                pressure: if down { 1100 } else { 100 },
                buttons: u32::from(down),
                cursor: 7,
                tip_angle,
                ..Default::default()
            }
        });
        app.tablet.fake(packets.to_vec());
    }));
    s.push(Step::Context(|app, ctx| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        // (22/31) * (40/2) * 1.13 ≈ 16 px down at 0°, left at 90°.
        check(
            "WinTab tip rotates the committed bristle during horizontal travel",
            !app.busy()
                && layer.pixel(54, 58)[3] > 0.3
                && layer.pixel(54, 42)[3] == 0.
                && layer.pixel(145, 42)[3] > 0.3
                && layer.pixel(145, 58)[3] == 0.,
            "",
        );
        check(
            "WinTab without orientation uses minus a quarter turn",
            layer.pixel(116, 90)[3] > 0.3 && layer.pixel(100, 100)[3] == 0.,
            "",
        );
        ctx.with_plugin(|p: &mut ViewInput| p.focused = None);
        app.undo();
        app.undo();
    }));
}

/// The mixing brush's 保持不透明度 (SAI keepaf) and the blot shape's 清晰洇染
/// (SAI blotsharpf): both controls are live and each changes the stroke.
pub(super) fn brush_feel_controls(s: &mut Vec<Step>) {
    use sumi_core::brush::{BrushShape, ShapeKind};
    use sumi_core::stabilizer::Level;
    struct Saved {
        brush: sumi_core::BrushParams,
        pencil: sumi_core::BrushParams,
        tool: ToolKind,
        stabilizer: Level,
        tablet_api: crate::ui::config::TabletApi,
        color: Color,
        assets: Vec<PathBuf>,
        /// Canvases open before the step (it opens two of its own).
        docs: usize,
    }
    static SAVED: Mutex<Option<Saved>> = Mutex::new(None);
    static FIRST: Mutex<Vec<f32>> = Mutex::new(Vec::new());
    const BLOT: &str = "自测渗化";

    /// Mean red of the painted pixels around the 4th dab (x ≈ 126): dabs two
    /// diameters apart from x = 30, so it samples only empty canvas.
    fn carried_red(app: &App) -> f32 {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        let px: Vec<_> = (118..134)
            .flat_map(|x| (36..44).map(move |y| layer.pixel(x, y)))
            .filter(|p| p[3] > 0.5)
            .collect();
        px.iter().map(|p| p[0]).sum::<f32>() / px.len().max(1) as f32
    }
    fn mixing_line(s: &mut Vec<Step>) {
        pen_line(s, pos2(30.0, 40.0), pos2(180.0, 40.0), 1.0, 30);
        s.push(Step::Wait);
    }
    fn alphas(app: &App) -> Vec<f32> {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        (30..90)
            .flat_map(|y| (10..190).map(move |x| layer.pixel(x, y)[3]))
            .collect()
    }
    fn blot_line(s: &mut Vec<Step>) {
        pen_line(s, pos2(20.3, 60.4), pos2(180.3, 60.4), 1.0, 20);
        s.push(Step::Wait);
    }

    s.push(Step::Do(|app| {
        *SAVED.lock().unwrap() = Some(Saved {
            brush: app.brush_for_mut(ToolKind::Brush).clone(),
            pencil: app.brush_for_mut(ToolKind::Pencil).clone(),
            tool: app.brush().tool,
            stabilizer: app.stabilizer,
            tablet_api: app.ui_cfg.tablet_api,
            color: app.color,
            assets: app.ui_cfg.sai_assets.clone(),
            docs: app.doc_count(),
        });
        app.new_document(200, 80, true);
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::PasteImage {
            above: None,
            name: None,
            x: 20,
            y: 0,
            width: 40,
            height: 80,
            rgba: [255, 0, 0, 255].repeat(40 * 80),
        }) else {
            panic!("keep-opacity fixture")
        };
        app.set_active(layer, false);
        app.set_brush_tool(ToolKind::Brush);
        *app.brush_mut() = sumi_core::BrushParams {
            size: 16.0,
            hardness: 1.0,
            size_by_pressure: false,
            density_by_pressure: false,
            blending: 0.5,
            dilution: 0.0,
            persistence: 0.5,
            blend_by_pressure: false,
            spacing: 2.0,
            ..ToolKind::Brush.preset()
        };
        app.color = Color([0, 0, 255]);
        app.stabilizer = Level::Plain(0);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    mixing_line(s);
    s.push(Step::Do(|app| {
        stash("keepaf-off", carried_red(app));
        app.undo();
    }));
    s.push(Step::RevealToolOption(egui::Id::unique("sumi-keep-a")));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-keep-a"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "保持不透明度 checkbox turns keepaf on",
            app.brush().details.keep_opacity,
            "",
        );
    }));
    mixing_line(s);
    s.push(Step::Do(|app| {
        let (on, off) = (carried_red(app), stashed("keepaf-off"));
        check(
            "keepaf carries the picked-up red over empty canvas",
            on > off + 0.1,
            format!("red with keepaf {on}, without {off}"),
        );
        app.undo();
    }));
    s.push(Step::UiClick("sumi-keep-a"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "保持不透明度 checkbox turns keepaf off again",
            !app.brush().details.keep_opacity,
            "",
        );
        // a blot texture of uneven gray, in a SAI settings folder of our own
        let root = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap())
            .join("sai-blot")
            .join("settings");
        let dir = root.join("brushfom").join("blotmap");
        std::fs::create_dir_all(&dir).unwrap();
        let gray = (0..256u32 * 256)
            .map(|i| ((i.wrapping_mul(2_654_435_761) >> 13) % 256) as u8)
            .collect();
        let t = texture::Texture {
            width: 256,
            height: 256,
            gray,
        };
        std::fs::write(dir.join(format!("{BLOT}.bmp")), t.to_bmp()).unwrap();
        app.ui_cfg.sai_assets = vec![root];
        app.apply_asset_roots();
        app.new_document(200, 120, true);
        app.set_brush_tool(ToolKind::Pencil);
        let mut b = sumi_core::BrushParams {
            size: 40.0,
            hardness: 0.5,
            density: 1.0,
            size_by_pressure: false,
            density_by_pressure: false,
            shape: Some(BrushShape {
                kind: ShapeKind::Blot,
                name: BLOT.into(),
                strength: 0.6,
                scale: 100,
                bristle: Default::default(),
            }),
            ..ToolKind::Pencil.preset()
        };
        b.details.sharp_blot = Some(false);
        *app.brush_mut() = b;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    blot_line(s);
    s.push(Step::Do(|app| {
        *FIRST.lock().unwrap() = alphas(app);
        app.undo();
    }));
    s.push(Step::UiClick("sumi-shape-open"));
    s.push(Step::Wait);
    let sharp = egui::Id::unique(("shape", "清晰洇染"));
    s.push(Step::RevealToolOption(sharp));
    s.push(Step::Wait);
    s.push(Step::UiNamedId("清晰洇染", sharp));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "清晰洇染 checkbox selects the sharp blot kernel",
            app.brush().details.sharp_blot == Some(true),
            format!("{:?}", app.brush().details.sharp_blot),
        );
    }));
    blot_line(s);
    s.push(Step::Do(|app| {
        let soft = FIRST.lock().unwrap().clone();
        let sharp = alphas(app);
        let painted = |v: &[f32]| v.iter().filter(|&&a| a > 0.05).count();
        let diff: f32 = soft.iter().zip(&sharp).map(|(a, b)| (a - b).abs()).sum();
        check(
            "清晰洇染 changes the blot stroke",
            painted(&soft) > 200 && painted(&sharp) > 200 && diff > 1.0,
            format!(
                "painted {} / {}, total difference {diff}",
                painted(&soft),
                painted(&sharp)
            ),
        );
        app.undo();
    }));
    bristle_packet_direction(s);
    s.push(Step::RevealToolOption(egui::Id::unique("sumi-shape-open")));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-shape-open"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let Some(saved) = SAVED.lock().unwrap().take() else {
            return;
        };
        *app.brush_for_mut(ToolKind::Brush) = saved.brush;
        *app.brush_for_mut(ToolKind::Pencil) = saved.pencil;
        app.set_brush_tool(saved.tool);
        app.stabilizer = saved.stabilizer;
        app.ui_cfg.tablet_api = saved.tablet_api;
        app.color = saved.color;
        app.ui_cfg.sai_assets = saved.assets;
        app.apply_asset_roots();
        // close the canvases this step opened, as later steps count them
        while app.doc_count() > saved.docs {
            app.run_pending(crate::app::Pending::CloseDoc);
        }
    }));
    s.push(Step::Wait);
}
