use super::*;

pub(super) fn canvas_dialog_operations(s: &mut Vec<Step>) {
    use crate::app::{Act, Pending};
    use crate::ui::config::UiConfig;
    fn field(s: &mut Vec<Step>, id: &'static str, value: &str) {
        s.push(Step::UiClick(id));
        keys(s, Key::A, Modifiers::COMMAND);
        s.push(Step::Events(vec![Event::Text(value.to_owned())]));
        s.push(Step::Wait);
    }
    s.push(Step::Context(|app, ctx| {
        app.new_document(40, 30, true);
        let layer = app.doc.active_layer;
        app.apply(Command::SelectRect {
            x0: 10.,
            y0: 9.,
            x1: 12.,
            y1: 11.,
            combine: Default::default(),
        });
        app.apply(Command::Fill {
            layer,
            color: Color::BLACK,
            opacity: 1.,
            target: Target::Pixels,
        });
        app.run_act(Act::CanvasSize, ctx);
    }));
    s.extend([Step::Wait, Step::UiClick("cs-extend"), Step::Wait]);
    field(s, "cs-left", "3");
    field(s, "cs-top", "-4");
    field(s, "cs-right", "-2");
    field(s, "cs-bottom", "5");
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let doc = app.doc.editor.document();
        check(
            "CanvasDialog four edges reposition content",
            (doc.width, doc.height) == (41, 31)
                && doc.layer(app.doc.active_layer).unwrap().pixel(13, 5)[3] == 1.0
                && doc.selection_bounds().is_none(),
            format!("{} × {}", doc.width, doc.height),
        );
        app.run_act(Act::Undo, ctx);
        let doc = app.doc.editor.document();
        check(
            "CanvasDialog undo restores the selected pixels",
            (doc.width, doc.height) == (40, 30)
                && doc.selection_bounds() == Some((10, 9, 12, 11))
                && doc.layer(app.doc.active_layer).unwrap().pixel(10, 9)[3] == 1.,
            "one undo",
        );
        app.run_act(Act::CanvasSize, ctx);
    }));
    s.extend([Step::Wait, Step::UiClick("cs-extend"), Step::Wait]);
    field(s, "cs-left", "-5");
    keys(s, Key::A, Modifiers::COMMAND);
    keys(s, Key::Backspace, Modifiers::NONE);
    s.push(Step::UiClick("cs-right"));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "review04 cleared edge blocks crop after focus changes",
            app.doc.canvas_dlg.is_some() && app.doc.editor.document().width == 40,
            "",
        )
    }));
    field(s, "cs-left", "0");
    field(s, "cs-bottom", "-30");
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "CanvasDialog invalid total keeps the draft open",
            app.doc.canvas_dlg.is_some() && app.doc.editor.document().height == 30,
            "zero height",
        );
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| app.run_act(Act::New, ctx)));
    s.push(Step::Wait);
    field(s, "nc-w", "63");
    field(s, "nc-h", "37");
    field(s, "nc-dpi", "125");
    s.extend([Step::UiClick("nc-plus"), Step::Wait]);
    field(s, "cp-name", "封面初稿");
    keys(s, Key::Enter, Modifiers::NONE);
    s.extend([Step::Wait, Step::UiClick("nc-edit"), Step::Wait]);
    field(s, "cp-name", "封面终稿");
    field(s, "cp-height", "39");
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Wait);
    s.push(Step::Do(|_| {
        let saved = UiConfig::load(&UiConfig::path());
        check(
            "CanvasDialog preset changes survive loading ui.json",
            saved
                .canvas_presets
                .iter()
                .any(|p| p.name == "封面终稿" && (p.width, p.height, p.dpi) == (63, 39, 125.))
                && !saved.canvas_presets.iter().any(|p| p.name == "封面初稿"),
            "rename, size and DPI",
        );
    }));
    field(s, "nc-w", "19");
    s.push(Step::CanvasDialogChoosePreset("封面终稿"));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let doc = app.doc.editor.document();
        check(
            "CanvasDialog chosen preset creates the requested document",
            (doc.width, doc.height) == (63, 39)
                && doc.resolution == (125.0_f64 / 2.54 * 65536.).round() as u32,
            "document geometry and resolution",
        );
        app.run_act(Act::New, ctx);
    }));
    s.extend([
        Step::Wait,
        Step::CanvasDialogChoosePreset("封面终稿"),
        Step::UiClick("nc-edit"),
        Step::Wait,
        Step::UiClick("cp-delete"),
        Step::Wait,
    ]);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Wait);
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let saved = UiConfig::load(&UiConfig::path());
        check(
            "CanvasDialog delete removes the persisted preset",
            !saved.canvas_presets.iter().any(|p| p.name == "封面终稿"),
            "ui.json",
        );
        app.run_pending(Pending::CloseDoc);
        app.run_pending(Pending::CloseDoc);
    }));
}

/// Exercise the document dialogs using their real controls and menu actions.
pub(super) fn canvas_size_operations(s: &mut Vec<Step>) {
    use crate::app::Act;
    use crate::ui::menu::Entry;

    fn choice(s: &mut Vec<Step>, id: &'static str, index: usize, count: usize) {
        s.push(Step::UiClick(id));
        s.push(Step::Wait);
        s.push(Step::UiChoice(id, index, count));
        s.push(Step::Wait);
    }
    fn number(s: &mut Vec<Step>, id: &'static str, value: &str) {
        s.push(Step::UiClick(id));
        keys(s, Key::A, Modifiers::COMMAND);
        s.push(Step::Events(vec![Event::Text(value.to_owned())]));
        s.push(Step::Wait);
    }
    fn trim_enabled(app: &App) -> Option<bool> {
        app.menus()
            .into_iter()
            .flat_map(|m| m.entries)
            .find_map(|e| match e {
                Entry::Item {
                    action: Act::TrimCanvas,
                    enabled,
                    ..
                } => Some(enabled),
                _ => None,
            })
    }

    s.push(Step::Context(|app, ctx| {
        app.new_document(96, 48, true);
        check(
            "trim disabled without a selection",
            trim_enabled(app) == Some(false),
            "image menu",
        );
        let layer = app.doc.editor.document().layers[0].id;
        for (x, y) in [(0., 47.), (95., 0.)] {
            app.apply(Command::SelectRect {
                x0: x,
                y0: y,
                x1: x + 1.,
                y1: y + 1.,
                combine: sumi_core::selection::Combine::Add,
            });
        }
        app.apply(Command::MovePixels {
            layer,
            dx: 2,
            dy: 2,
        });
        let state = app.doc.editor.state_id();
        app.run_act(Act::TrimCanvas, ctx);
        let doc = app.doc.editor.document();
        check(
            "trim rejects two selected pixels beyond different canvas edges",
            doc.selection_bounds() == Some((2, 2, 98, 50))
                && (doc.width, doc.height) == (96, 48)
                && app.doc.editor.state_id() == state,
            format!(
                "{} x {}, {:?}",
                doc.width,
                doc.height,
                doc.selection_bounds()
            ),
        );
        app.apply(Command::SelectEllipse {
            x0: 9.,
            y0: 6.,
            x1: 33.,
            y1: 28.,
            combine: Default::default(),
            antialias: true,
        });
        let selection = app.doc.editor.document().selection().clone();
        check(
            "trim enabled for ellipse",
            trim_enabled(app) == Some(true),
            "image menu",
        );
        app.run_act(Act::TrimCanvas, ctx);
        let doc = app.doc.editor.document();
        check(
            "trim to ellipse bounds",
            (doc.width, doc.height) == (24, 22) && doc.selection_bounds().is_none(),
            format!("{} x {}", doc.width, doc.height),
        );
        app.run_act(Act::Undo, ctx);
        let doc = app.doc.editor.document();
        check(
            "undo trim restores canvas and soft selection",
            (doc.width, doc.height) == (96, 48) && doc.selection() == &selection,
            "one undo",
        );
        app.run_act(Act::ImageSize, ctx);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiClick("is-lock"));
    number(s, "is-dpi", "254");
    choice(s, "is-du", 1, 4);
    choice(s, "is-dpu", 1, 2);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let doc = app.doc.editor.document();
        check(
            "image size locks pixels and saves print settings",
            (doc.width, doc.height, doc.resolution, doc.file_extra.flags)
                == (96, 48, 6553600, [1, 1])
                && doc.selection_bounds().is_some(),
            format!(
                "{} x {}, {}, {:?}",
                doc.width, doc.height, doc.resolution, doc.file_extra.flags
            ),
        );
        let path = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("print.sai2");
        let saved = sumi_format::save(doc, &path).and_then(|_| sumi_format::load(&path));
        check(
            "reopened SAI2 retains edited DPI and units",
            saved.is_ok_and(|d| d.doc.resolution == 6553600 && d.doc.file_extra.flags == [1, 1]),
            "SAI2 header",
        );
        app.run_act(Act::CanvasSize, ctx);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    choice(s, "cs-unit", 3, 5);
    number(s, "cs-dpi", "50");
    number(s, "cs-w", "12.6");
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let doc = app.doc.editor.document();
        check(
            "canvas size converts millimetres at the edited pixels per cm",
            (doc.width, doc.height, doc.resolution, doc.file_extra.flags)
                == (63, 48, 3276800, [3, 1]),
            format!(
                "{} x {}, {}, {:?}",
                doc.width, doc.height, doc.resolution, doc.file_extra.flags
            ),
        );
        app.run_act(Act::Undo, ctx);
        let doc = app.doc.editor.document();
        check(
            "one undo restores canvas size and DPI together",
            (doc.width, doc.height, doc.resolution, doc.file_extra.flags)
                == (96, 48, 6553600, [1, 1])
                && doc.selection_bounds().is_some(),
            "pixels and selection",
        );
        app.run_act(Act::ImageSize, ctx);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    // The saved document uses inches and pixels/cm. Doubling DPI with
    // pixels unlocked keeps the physical dimensions and resamples both axes.
    number(s, "is-dpi", "200");
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let doc = app.doc.editor.document();
        check(
            "unlocked image size resamples at the new DPI",
            (doc.width, doc.height, doc.resolution) == (192, 96, 13107200),
            format!("{} x {}, {}", doc.width, doc.height, doc.resolution),
        );
        app.run_act(Act::Undo, ctx);
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
}

/// Exercise tool gestures on an isolated document with the native input path.
pub(super) fn tool_details(s: &mut Vec<Step>) {
    use crate::app::tools_store::{ClickZoom, DragZoom, LassoMode, ToolsFile};
    use crate::keymap::{Chord, Keymap};
    const NONE: Modifiers = Modifiers::NONE;
    let start = pos2(120., 100.);
    let end = pos2(161., 123.);
    s.push(Step::Do(|app| {
        let path = ToolsFile::path().with_file_name("before-tool-details.json");
        app.tools_snapshot().save(&path).unwrap();
        app.keymap.save(&path.with_extension("keys")).unwrap();
        app.ui_cfg.save(&path.with_extension("ui")).unwrap();
        stash("tool-details-tab", app.active as f32);
        app.new_document(300, 200, false);
        app.set_canvas_tool(CanvasTool::Rect);
        app.selection_ellipse = false;
        app.ui_cfg.move_distance = 4;
        app.ui_cfg.modifier_suppress_ms = 0;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    for ellipse in [false, true] {
        s.push(Step::Mouse(vec![MouseEvent::Down(start)]));
        s.push(Step::Hold(Modifiers::SHIFT | Modifiers::ALT));
        s.push(Step::Mouse(vec![
            MouseEvent::Move(end),
            MouseEvent::Up(end),
        ]));
        s.push(Step::Hold(NONE));
        s.push(Step::Do(if ellipse {
            |app| {
                check(
                    "ellipse uses live centered square",
                    near(
                        app.doc.editor.document().selection_bounds(),
                        (97, 77, 143, 123),
                        1,
                    ) && !selected(app, 98, 78),
                    format!("{:?}", app.doc.editor.document().selection_bounds()),
                );
                app.selection_ellipse = false;
            }
        } else {
            |app| {
                check(
                    "live modifiers keep replace and constrain new rectangle",
                    near(
                        app.doc.editor.document().selection_bounds(),
                        (97, 77, 143, 123),
                        1,
                    ) && selected(app, 98, 78),
                    "shorter axis",
                );
                // The next gesture starts inside this box; clear it so the
                // configured cut-and-move gesture cannot take the press.
                app.deselect();
                app.selection_ellipse = true;
            }
        }));
    }
    s.push(Step::Do(|app| {
        app.set_canvas_tool(CanvasTool::Wand);
        app.apply(Command::SelectRect {
            x0: 145.,
            y0: 0.,
            x1: 150.,
            y1: 200.,
            combine: Default::default(),
        });
        app.wand.ignore_existing = true;
    }));
    click(s, pos2(80., 80.), NONE);
    s.push(Step::Do(|app| {
        check(
            "wand excludes selected stripe during search",
            selected(app, 100, 80) && !selected(app, 146, 80) && !selected(app, 220, 80),
            "",
        );
        app.deselect();
        app.apply(Command::SelectRect {
            x0: 145.,
            y0: 0.,
            x1: 150.,
            y1: 200.,
            combine: Default::default(),
        });
        app.color = Color::BLACK;
        app.transparent_paint = false;
        app.fill_layer();
        app.deselect();
        app.set_canvas_tool(CanvasTool::Bucket);
        app.bucket.marked = true;
        app.bucket.ignore_existing = true;
        app.transparent_paint = false;
    }));
    click(s, pos2(80., 80.), NONE);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "marked bucket stops at foreground stripe",
            layer.pixel(80, 80)[3] == 1. && layer.pixel(220, 80)[3] == 0.,
            "",
        );
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("透明覆盖层".into()),
            above: None,
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::PasteImage {
            name: Some("二值覆盖层".into()),
            above: Some(app.doc.active_layer),
            x: 75,
            y: 75,
            width: 11,
            height: 11,
            rgba: [255, 0, 0, 64].repeat(121),
        }) else {
            panic!("binary hit fixture")
        };
        app.apply(Command::SetLayerEffect {
            layer,
            fringe: None,
            binary: Some(sumi_core::layer::BinaryColor {
                threshold: 50,
                extra: 0,
            }),
        });
        app.set_canvas_tool(CanvasTool::Move);
        app.tool_gestures.ctrl_pick = true;
        app.ui_cfg.pick_distance = 16;
        app.view.zoom = 1.;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    drag(s, pos2(80., 80.), pos2(85., 80.), Modifiers::COMMAND, 2);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "Ctrl picks through transparency; subthreshold drag keeps pixels",
            layer.props.name != "透明覆盖层" && layer.pixel(0, 80)[3] == 1.,
            "",
        );
        check(
            "move hits lower paint through binary alpha",
            layer.props.name != "二值覆盖层" && layer.pixel(80, 80)[3] == 1.,
            &layer.props.name,
        );
        app.set_canvas_tool(CanvasTool::Picker);
        app.pick_merged = false;
        app.tool_gestures.picker_drag = false;
    }));
    drag(s, pos2(80., 80.), pos2(215., 80.), NONE, 3);
    s.push(Step::Do(|app| {
        check(
            "picker press samples the opaque start",
            !app.transparent_paint && app.color == Color::BLACK,
            app.color,
        );
        app.tool_gestures.picker_drag = true;
    }));
    drag(s, pos2(80., 80.), pos2(215., 80.), NONE, 3);
    s.push(Step::Do(|app| {
        check(
            "continuous picker samples the transparent end",
            app.transparent_paint,
            "",
        );
        app.transparent_paint = false;
        app.tool_gestures.zoom_click = ClickZoom::In;
        app.tool_gestures.zoom_drag = DragZoom::Box;
        app.tool_gestures.box_in = true;
        app.ui_cfg.zoom_distance = 16;
    }));
    let fixed_zoom = egui::Id::unique(("sumi-fixed", 6usize));
    s.push(Step::RevealToolOption(fixed_zoom));
    s.push(Step::Wait);
    s.push(Step::UiNamedId("fixed magnifier", fixed_zoom));
    let click_none = egui::Id::unique(("zoom-click", 0usize));
    s.push(Step::Wait);
    s.push(Step::RevealToolOption(click_none));
    s.push(Step::Wait);
    s.push(Step::UiNamedId("magnifier click None", click_none));
    click(s, pos2(150., 100.), NONE);
    s.push(Step::Do(|app| {
        check(
            "fixed magnifier with click None leaves the zoom unchanged",
            app.tool.canvas() == Some(CanvasTool::Zoom)
                && app.tool_gestures.zoom_click == ClickZoom::None
                && app.view.zoom == 1.,
            app.view.zoom,
        );
    }));
    s.push(Step::UiNamedId(
        "magnifier click In",
        egui::Id::unique(("zoom-click", 1usize)),
    ));
    drag(s, pos2(80., 80.), pos2(120., 80.), Modifiers::SHIFT, 3);
    s.push(Step::Do(|app| {
        check(
            "Shift does not start a magnifier gesture",
            app.view.zoom == 1.,
            app.view.zoom,
        );
        // Make picking necessary: start from the transparent layer above the paint.
        let id = app
            .doc
            .editor
            .document()
            .layers
            .iter()
            .find(|l| l.props.name == "透明覆盖层")
            .unwrap()
            .id;
        app.set_active(id, false);
        app.tool_gestures.ctrl_pick = false;
    }));
    drag(
        s,
        pos2(80., 80.),
        pos2(120., 80.),
        Modifiers::COMMAND | Modifiers::SHIFT,
        3,
    );
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "Ctrl+Shift with magnifier picks and moves paint",
            layer.props.name != "透明覆盖层"
                && layer.pixel(10, 80)[3] == 0.
                && layer.pixel(165, 80)[3] == 1.
                && app.view.zoom == 1.,
            &layer.props.name,
        );
        app.undo();
    }));
    drag(s, pos2(80., 80.), pos2(112., 80.), Modifiers::COMMAND, 3);
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "Ctrl drag with magnifier moves the active layer",
            layer.pixel(10, 80)[3] == 0. && layer.pixel(165, 80)[3] == 1. && app.view.zoom == 1.,
            "",
        );
        app.undo();
    }));
    click(s, pos2(150., 100.), NONE);
    s.push(Step::Do(|app| {
        check(
            "magnifier click uses next SAI level",
            app.view.zoom == 1.5,
            app.view.zoom,
        )
    }));
    s.push(Step::Do(|app| {
        app.ui_cfg.zoom_distance = 0;
        app.view.zoom = 1.;
    }));
    click(s, pos2(150., 100.), NONE);
    s.push(Step::Do(|app| {
        check(
            "zero box threshold preserves stationary click",
            app.view.zoom == 1.5,
            app.view.zoom,
        );
        app.tool_gestures.zoom_drag = DragZoom::Scrub;
        app.view.zoom = 1.;
    }));
    click(s, pos2(150., 100.), NONE);
    s.push(Step::Do(|app| {
        check(
            "zero scrub threshold preserves stationary click",
            app.view.zoom == 1.5,
            app.view.zoom,
        );
        app.tool_gestures.zoom_drag = DragZoom::Box;
        app.ui_cfg.zoom_distance = 16;
    }));
    drag(s, pos2(80., 65.), pos2(190., 125.), NONE, 3);
    s.push(Step::Do(|app| {
        let center = app
            .view
            .to_canvas(app.canvas_area, app.canvas_area.center());
        check(
            "box zoom fits and centers the rectangle",
            app.view.zoom > 1.5 && center.distance(pos2(135., 95.)) < 1.0,
            format!("{center:?}"),
        );
        app.tool_gestures.zoom_drag = DragZoom::Scrub;
        app.tool_gestures.scrub_vertical = true;
        app.view.zoom = 1.;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    s.push(Step::Mouse(vec![
        MouseEvent::Down(pos2(150., 100.)),
        MouseEvent::Move(pos2(150., 60.)),
    ]));
    s.push(Step::Do(|app| {
        check(
            "vertical scrub doubles anchored zoom",
            (app.view.zoom - 2.).abs() < 0.01,
            app.view.zoom,
        )
    }));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(150., 69.5))]));
    s.push(Step::Do(|app| {
        check(
            "continuous magnifier stores a fractional 16.16 scale",
            (2.0..4.0).contains(&app.view.zoom) && (app.view.zoom * 65536.).fract() == 0.,
            app.view.zoom,
        );
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(150., 80.))]));
    s.push(Step::Do(|app| {
        app.view.zoom = 1.;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    // The fixed 旋转视图 and 抓手 buttons select real tools.
    s.push(Step::UiNamedId(
        "fixed rotate view",
        egui::Id::unique(("sumi-fixed", 7usize)),
    ));
    s.push(Step::Do(|app| {
        check(
            "fixed rotate button selects the rotate tool",
            app.tool.canvas() == Some(CanvasTool::Rotate),
            format!("{:?}", app.tool.canvas()),
        );
        app.view.center_on(app.canvas_area, pos2(150., 100.));
        *VIEW_TOOL_MARK.lock().unwrap() = (app.doc.editor.undo_label(), app.view.offset);
    }));
    drag(s, pos2(220., 100.), pos2(150., 170.), NONE, 4);
    s.push(Step::Do(|app| {
        check(
            "rotate tool drag turns the view only",
            app.view.angle.abs() > 0.3
                && app.view.zoom == 1.
                && app.doc.editor.undo_label() == VIEW_TOOL_MARK.lock().unwrap().0,
            app.view.angle,
        );
        VIEW_TOOL_MARK.lock().unwrap().1 = egui::vec2(app.view.angle, 0.);
    }));
    drag(s, pos2(220., 100.), pos2(150., 170.), Modifiers::SHIFT, 4);
    s.push(Step::Do(|app| {
        check(
            "Shift drag with the rotate tool does nothing (empty SAI slot)",
            app.view.angle == VIEW_TOOL_MARK.lock().unwrap().1.x,
            app.view.angle,
        );
    }));
    s.push(Step::Mouse(vec![MouseEvent::Right(pos2(150., 100.))]));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "rotate tool right click resets the angle",
            app.view.angle == 0.,
            app.view.angle,
        );
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    s.push(Step::UiNamedId(
        "fixed hand",
        egui::Id::unique(("sumi-fixed", 8usize)),
    ));
    s.push(Step::Do(|app| {
        app.view.center_on(app.canvas_area, pos2(150., 100.));
        VIEW_TOOL_MARK.lock().unwrap().1 = app.view.offset;
    }));
    drag(s, pos2(150., 100.), pos2(190., 100.), NONE, 4);
    s.push(Step::Do(|app| {
        let before = VIEW_TOOL_MARK.lock().unwrap().1;
        check(
            "hand tool drag pans the view only",
            app.tool.canvas() == Some(CanvasTool::Hand)
                && app.view.offset.x > before.x + 20.
                && (app.view.offset.y - before.y).abs() < 0.5
                && app.view.angle == 0.
                && app.view.zoom == 1.,
            format!("{:?} -> {:?}", before, app.view.offset),
        );
        app.view.zoom = 3.;
        // keep the click point on screen when the window is small
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    s.push(Step::Mouse(vec![MouseEvent::Right(pos2(150., 100.))]));
    s.push(Step::Wait);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "hand tool right click goes home (View_Home)",
            app.view.zoom < 3. && app.view.angle == 0.,
            app.view.zoom,
        );
        app.view.zoom = 1.;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
        app.set_canvas_tool(CanvasTool::Lasso);
        app.tool_gestures.lasso_mode = LassoMode::Polygon;
        app.tool_gestures.lasso_aa = false;
    }));
    click(s, pos2(50., 40.), NONE);
    click(s, pos2(130., 50.), NONE);
    click(s, pos2(80., 130.), NONE);
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let mask = app.doc.editor.document().selection();
        check(
            "polygon-only lasso commits hard edges",
            selected(app, 80, 70)
                && mask
                    .tiles
                    .values()
                    .flat_map(|t| t.iter())
                    .all(|v| *v == 0. || *v == 1.),
            "",
        );
        app.tool_gestures.drag_sample = sumi_core::resample::Mode::Nearest;
        app.tool_gestures.preview_sample = sumi_core::resample::Mode::Lanczos2;
    }));
    keys(s, Key::T, Modifiers::COMMAND);
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(130., 130.))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(212., 147.))]));
    s.extend((0..5).map(|_| Step::Wait));
    fn fractional_preview(app: &App) -> Option<bool> {
        let p = app
            .doc
            .transform
            .as_ref()?
            .preview
            .as_ref()?
            .as_stroke_preview();
        Some(
            p.tiles
                .values()
                .any(|t| t.to_f32().iter().any(|p| p[3] > 0.0 && p[3] < 1.0)),
        )
    }
    s.push(Step::WaitTransform);
    s.push(Step::Do(|app| {
        check(
            "dragging transform uses the nearest kernel",
            fractional_preview(app) == Some(false),
            "",
        );
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(212., 147.))]));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::WaitTransform);
    s.push(Step::Do(|app| {
        check(
            "stationary transform uses independent Lanczos preview",
            fractional_preview(app) == Some(true),
            "",
        );
    }));
    keys(s, Key::Escape, NONE);
    // SAI draws the drag preview at the view's pyramid level: at 25 % one
    // sample fills a 4×4 block; releasing makes the full stationary preview.
    s.push(Step::Do(|app| {
        app.deselect();
        app.view.zoom = 0.25;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
        app.tool_gestures.drag_sample = sumi_core::resample::Mode::Bilinear;
    }));
    keys(s, Key::T, Modifiers::COMMAND);
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(130., 130.))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(181., 157.))]));
    s.extend((0..5).map(|_| Step::Wait));
    /// (every 4×4 block of the preview is one value, some pixel is drawn)
    fn blocks(app: &App) -> Option<(bool, bool)> {
        let p = app
            .doc
            .transform
            .as_ref()?
            .preview
            .as_ref()?
            .as_stroke_preview();
        let mut uniform = true;
        let mut drawn = false;
        for t in p.tiles.values() {
            let raw = t.raw();
            drawn |= raw.iter().any(|p| p[3] > 0);
            for by in (0..256).step_by(4) {
                for bx in (0..256).step_by(4) {
                    let v = raw[by * 256 + bx];
                    uniform &= (by..by + 4).all(|y| (bx..bx + 4).all(|x| raw[y * 256 + x] == v));
                }
            }
        }
        Some((uniform, drawn))
    }
    s.push(Step::WaitTransform);
    s.push(Step::Do(|app| {
        check(
            "transform drag at 25% previews in 4x4 blocks (SAI's pyramid level)",
            blocks(app) == Some((true, true)),
            format!("{:?}", blocks(app)),
        );
    }));
    // zooming in mid-drag (handle still held) redraws at the new level
    s.push(Step::Do(|app| {
        app.view.zoom = 1.;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    s.push(Step::Wait);
    s.push(Step::WaitTransform);
    s.push(Step::Do(|app| {
        let fast = app.doc.transform.as_ref().map(|t| t.preview_fast);
        check(
            "zooming in mid-drag redraws the drag preview at full resolution",
            fast == Some(true) && blocks(app).is_some_and(|(u, d)| !u && d),
            format!("fast={fast:?} blocks={:?}", blocks(app)),
        );
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(181., 157.))]));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::WaitTransform);
    s.push(Step::Do(|app| {
        let fast = app.doc.transform.as_ref().map(|t| t.preview_fast);
        check(
            "released transform shows the full-resolution preview",
            fast == Some(false) && blocks(app).is_some_and(|(u, d)| !u && d),
            format!("fast={fast:?} blocks={:?}", blocks(app)),
        );
        app.view.zoom = 1.;
        app.view.center_on(app.canvas_area, pos2(150., 100.));
    }));
    keys(s, Key::Escape, NONE);
    s.push(Step::Do(|app| {
        app.deselect();
        let source = app
            .custom_tools
            .iter()
            .position(|c| c.set == 3 && c.cell == 5 && c.pen.is_none())
            .unwrap();
        app.custom_tools[source].smoothing = Some(17);
        app.link_custom_to_set(source, 0);
        app.keymap.set("Tool_zoom", vec![Chord::new(Key::F8, NONE)]);
    }));
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::KeysDialog, ctx)
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::CustomShortcutRow);
    s.push(Step::Wait);
    // F8 belongs to 放大视图: the first press warns, the second moves it.
    keys(s, Key::F8, NONE);
    keys(s, Key::F8, NONE);
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let id = app.custom_tools[app.tool.custom().unwrap()].action_id();
        app.keymap = Keymap::load(&Keymap::path());
        check(
            "custom key dialog displaces owner and reloads",
            app.keymap.get(&id) == [Chord::new(Key::F8, NONE)]
                && app.keymap.get("Tool_zoom").is_empty(),
            "",
        );
        let restored = ToolsFile::load(&ToolsFile::path()).is_some_and(|saved| {
            app.restore_tools(saved);
            app.tool.custom().is_some_and(|i| {
                app.custom_tools[i].action_id() == id && app.custom_tools[i].link.is_some()
            }) && app.effective_stabilizer() == sumi_core::stabilizer::Level::S(2)
        });
        check(
            "reloaded tools keep the linked cell and its effective strength",
            restored,
            "",
        );
        app.ui_cfg.spring_tool = true;
        app.ui_cfg.spring_min_ms = 0;
        app.set_canvas_tool(CanvasTool::Wand);
    }));
    let key = |pressed| Event::Key {
        key: Key::F8,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: NONE,
    };
    s.push(Step::Events(vec![key(true)]));
    s.push(Step::Do(|app| {
        check(
            "custom shortcut selects linked cell with independent stabilizer",
            app.tool
                .custom()
                .is_some_and(|i| app.custom_tools[i].link.is_some())
                && app.effective_stabilizer() == sumi_core::stabilizer::Level::S(2),
            "",
        );
        app.brush_mut().size = 29.;
    }));
    s.push(Step::Events(vec![key(false)]));
    s.push(Step::Do(|app| {
        check(
            "releasing held custom shortcut restores wand",
            app.tool.canvas() == Some(CanvasTool::Wand),
            "",
        );
        app.select_builtin_preset(3, 5);
        check(
            "linked edit reaches source cell",
            app.brush().size == 29.,
            app.brush().size,
        );
    }));
    review_tool_targets(s);
    s.push(Step::Do(|app| {
        let file = ToolsFile::path().with_file_name("before-tool-details.json");
        let original = ToolsFile::load(&file).unwrap();
        original.save(&ToolsFile::path()).unwrap();
        app.restore_tools(original);
        app.keymap = Keymap::load(&file.with_extension("keys"));
        app.keymap.save(&Keymap::path()).unwrap();
        app.apply_settings(crate::ui::config::UiConfig::load(
            &file.with_extension("ui"),
        ));
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("tool-details-tab") as usize);
    }));
}

/// History length and view offset before the view-tool drags.
static VIEW_TOOL_MARK: std::sync::Mutex<(Option<&str>, egui::Vec2)> =
    std::sync::Mutex::new((None, egui::Vec2::ZERO));

pub(super) fn review_tool_targets(s: &mut Vec<Step>) {
    use crate::app::tools_store::ToolsFile;
    use crate::keymap::Chord;
    let held = |pressed| Event::Key {
        key: Key::F7,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    s.push(Step::Do(|app| {
        for (name, size) in [("靠前", 9.), ("原笔", 17.), ("临时笔", 33.)] {
            let mut brush = ToolKind::Pencil.basic_preset();
            brush.size = size;
            app.copy_tool(brush, name, 0, &(0..16).collect::<Vec<_>>(), None);
        }
        let mut catalog = app.tools_snapshot();
        let end = catalog.custom.len() - 1;
        catalog.custom[end].uid = catalog.custom[end - 1].uid;
        let path = ToolsFile::path().with_file_name("repeated-uids.json");
        catalog.save(&path).unwrap();
        app.restore_tools(ToolsFile::load(&path).unwrap());
        let uid = app.custom_tools[end].uid;
        check(
            "loaded cells have unique stable shortcut targets",
            uid != app.custom_tools[end - 1].uid
                && app.custom_tools.iter().filter(|c| c.uid == uid).count() == 1,
            uid,
        );
        app.keymap.set(
            &app.custom_tools[end].action_id(),
            vec![Chord::new(Key::F7, Modifiers::NONE)],
        );
        app.ui_cfg.spring_tool = true;
        app.ui_cfg.spring_min_ms = 0;
        app.ui_cfg.repeat_tool = false;
        app.select_custom(end - 1);
    }));
    s.push(Step::Events(vec![held(true)]));
    s.push(Step::Do(|app| {
        check(
            "shortcut selects the repaired second UID",
            app.brush().size == 33.,
            app.brush().size,
        );
        app.open_tool_properties("");
        let first = app
            .custom_tools
            .iter()
            .position(|c| c.name == "靠前")
            .unwrap();
        app.delete_custom(first);
    }));
    s.push(Step::Events(vec![held(false)]));
    s.push(Step::Do(|app| {
        check(
            "released hold finds original cell after compaction",
            app.tool
                .custom()
                .is_some_and(|i| app.custom_tools[i].name == "原笔")
                && app.brush().size == 17.,
            app.brush().size,
        );
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "cancelled draft preserves both brushes",
            !app.modal_open()
                && app.brush().size == 17.
                && app
                    .custom_tools
                    .iter()
                    .any(|c| c.name == "临时笔" && c.params.size == 33.),
            "",
        );
        app.ui_cfg.detached[3] = true;
    }));
    s.extend((0..4).map(|_| Step::Wait));
    s.push(Step::FloatPencilClick);
    s.push(Step::Do(|app| {
        check(
            "detached tool panel accepts a click before the modal",
            app.tool.custom().is_none() && app.tool.brush() == ToolKind::Pencil,
            "",
        );
        let i = app
            .custom_tools
            .iter()
            .position(|c| c.name == "临时笔")
            .unwrap();
        app.select_custom(i);
        app.open_tool_properties("");
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::FloatPencilClick);
    s.push(Step::Do(|app| {
        let i = app
            .custom_tools
            .iter()
            .position(|c| c.name == "临时笔")
            .unwrap();
        check(
            "main modal blocks detached tool clicks",
            app.modal_open() && app.tool.custom() == Some(i),
            "",
        );
        app.delete_custom(i);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "deleted property target discards the dialog",
            !app.modal_open(),
            "",
        );
        app.ui_cfg.detached[3] = false;
    }));
}

/// Pick factory cells through the same hit testing as a click in the basic tool grid.
pub(super) fn basic_tool_defaults(s: &mut Vec<Step>) {
    s.push(Step::ToolCell(0, 3));
    s.push(Step::Do(|app| {
        let b = app.brush();
        check(
            "basic watercolor deposits colour below half pressure",
            b.tool == ToolKind::Watercolor
                && b.size == 55.0
                && b.min_size == 0.38
                && b.blur_pressure == 0.0
                && !b.blend_by_pressure
                && b.density_at(0.4) > 0.0,
            format!("{b:?}"),
        );
    }));
    s.push(Step::ToolCell(0, 5));
    s.push(Step::Do(|app| {
        let b = app.brush();
        check(
            "basic eraser has a 50 px hard tip with pressure off",
            b.tool == ToolKind::Eraser
                && b.size == 50.0
                && b.hardness == 1.0
                && b.sharpness == 0.5
                && !b.size_by_pressure
                && !b.density_by_pressure,
            format!("{b:?}"),
        );
    }));
    s.push(Step::ToolCell(0, 6));
    s.push(Step::Do(|app| check_selection_default(app, false)));
    s.push(Step::ToolCell(0, 7));
    s.push(Step::Do(|app| check_selection_default(app, true)));
    s.push(Step::ToolCell(0, 0));
    s.push(Step::Do(|app| {
        let b = app.brush();
        check(
            "basic pencil tapers its 6 px tip with pressure",
            app.tool.selection_pen().is_none()
                && b.tool == ToolKind::Pencil
                && b.size == 6.0
                && b.diameter_at(0.1) < 1.0
                && b.size_by_pressure
                && !b.density_by_pressure
                && b.sharpness == 0.72,
            format!("{b:?}"),
        );
    }));
}

pub(super) fn check_selection_default(app: &App, erase: bool) {
    let b = app.brush();
    let (label, tool) = if erase {
        ("basic selection eraser defaults", ToolKind::Eraser)
    } else {
        ("basic selection pen defaults", ToolKind::Pencil)
    };
    check(
        label,
        app.tool.selection_pen() == Some(erase)
            && b.tool == tool
            && b.size == 50.0
            && b.density == 1.0
            && b.min_size == 0.0
            && b.min_density == 0.0
            && b.hardness == 1.0
            && b.sharpness == 0.5
            && !b.size_by_pressure
            && !b.density_by_pressure,
        format!("{b:?}"),
    );
}
