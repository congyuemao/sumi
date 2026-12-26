use super::*;

/// Exercise shape gestures through the same window input path as the user.
pub(super) fn shape_tools(s: &mut Vec<Step>) {
    use sumi_core::linework::{FigureKind, LineworkKind};
    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        command: true,
        ..NONE
    };
    fn count(app: &App) -> usize {
        app.doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .ok()
            .and_then(|l| l.linework.as_ref())
            .map_or(0, |w| w.shapes.len())
    }
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("shape-test-raster".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.color = Color([255, 0, 0]);
        app.shape_kind = FigureKind::Rectangle;
        app.set_canvas_tool(CanvasTool::Shape);
    }));
    drag(s, pos2(100.0, 100.0), pos2(300.0, 250.0), NONE, 4);
    s.push(Step::Do(|app| {
        let l = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "Shape creates a filled shape layer above raster",
            l.linework
                .as_ref()
                .is_some_and(|w| w.kind == LineworkKind::Shape)
                && count(app) == 1
                && l.pixel(150, 150) == [1.0, 0.0, 0.0, 1.0],
            format!("figures={} pixel={:?}", count(app), l.pixel(150, 150)),
        );
        app.shape_kind = FigureKind::Ellipse;
    }));
    drag(s, pos2(400.0, 100.0), pos2(600.0, 250.0), NONE, 4);
    s.push(Step::Do(|app| {
        check(
            "Shape ellipse joins the active shape layer",
            count(app) == 2,
            count(app),
        );
    }));
    drag(s, pos2(150.0, 150.0), pos2(200.0, 200.0), CTRL, 4);
    s.push(Step::Do(|app| {
        let l = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "Ctrl drag moves a figure",
            l.pixel(110, 110)[3] == 0.0 && l.pixel(320, 270)[3] == 1.0,
            "",
        );
        app.undo();
        check(
            "Figure move is one undo step",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(110, 110)[3]
                == 1.0
                && count(app) == 2,
            "",
        );
    }));
    s.push(Step::Do(|app| app.shape_kind = FigureKind::Triangle));
    drag(
        s,
        pos2(750.0, 350.0),
        pos2(800.0, 380.0),
        Modifiers {
            shift: true,
            alt: true,
            ..NONE
        },
        4,
    );
    s.push(Step::Do(|app| {
        let l = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "Shift Alt triangle is square and centred with apex at top",
            count(app) == 3
                && l.pixel(750, 310)[3] > 0.99
                && l.pixel(710, 310)[3] == 0.0
                && l.pixel(710, 390)[3] > 0.99,
            "",
        );
        app.undo();
    }));
    click(s, pos2(150.0, 150.0), Modifiers::ALT);
    s.push(Step::Do(|app| {
        check("Alt click deletes a figure", count(app) == 1, count(app));
        app.undo();
    }));
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(700.0, 100.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(800.0, 200.0))]));
    keys(s, Key::Escape, NONE);
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(800.0, 200.0))]));
    s.push(Step::Do(|app| {
        check(
            "Esc cancels a shape preview",
            !app.dragging_shape() && count(app) == 2,
            "",
        );
        app.undo();
        check("Undo removes the ellipse", count(app) == 1, count(app));
        // The first figure and the layer made for it are one step.
        app.undo();
        check(
            "Undo removes the first figure with its auto-created layer",
            layer_named(app.doc.editor.document(), "shape-test-raster")
                .is_some_and(|l| l.id == app.doc.active_layer),
            "",
        );
        app.undo();
        app.set_brush_tool(ToolKind::Pencil);
    }));
}

/// Exercise the same methods used by shortcuts and Alt+eye.
pub(super) fn visibility_commands(app: &mut App) {
    fn snapshot(app: &App) -> Vec<(LayerId, bool)> {
        app.doc
            .editor
            .document()
            .layer_infos()
            .iter()
            .map(|i| (i.id, i.visible))
            .collect()
    }
    fn added(out: Option<Outcome>) -> LayerId {
        match out {
            Some(Outcome::LayerAdded { layer }) => layer,
            _ => panic!("test layer"),
        }
    }
    app.new_document(16, 16, true);
    let outside = app.doc.active_layer;
    let folder = added(app.apply(Command::AddFolder {
        name: None,
        above: None,
        parent: None,
        pass_through: true,
    }));
    let inner = added(app.apply(Command::AddFolder {
        name: None,
        above: None,
        parent: Some(folder),
        pass_through: true,
    }));
    let leaf = added(app.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: Some(inner),
    }));
    let sibling = added(app.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: Some(inner),
    }));
    app.toggle_layer_visibility(sibling);
    app.toggle_layer_visibility(folder);
    app.toggle_layer_visibility(leaf);
    app.set_active(leaf, false);
    let before = snapshot(app);
    let state = app.doc.editor.state_id();
    app.show_layer_alone(leaf);
    check(
        "show alone keeps only target and ancestors",
        snapshot(app)
            .iter()
            .all(|&(id, v)| v == [leaf, inner, folder].contains(&id)),
        "",
    );
    app.show_layer_alone(leaf);
    check(
        "show alone again restores visibility",
        snapshot(app) == before,
        "",
    );
    app.undo();
    check(
        "restore is one undo step",
        snapshot(app)
            .iter()
            .all(|&(id, v)| v == [leaf, inner, folder].contains(&id)),
        "",
    );
    app.undo();
    check(
        "show alone is one undo step",
        snapshot(app) == before && app.doc.editor.state_id() == state,
        "",
    );
    app.redo();
    check(
        "show alone redo",
        !app.doc
            .editor
            .document()
            .layer(outside)
            .unwrap()
            .props
            .visible,
        "",
    );
    app.undo();
    app.mark_visibility(folder);
    app.mark_visibility(leaf);
    check(
        "nearest marked ancestor",
        app.marked_visibility_folder() == Some(inner),
        "",
    );
    app.mark_visibility(inner);
    check(
        "unmark falls back to outer ancestor",
        app.marked_visibility_folder() == Some(folder),
        "",
    );
    app.toggle_layer_visibility(folder);
    check(
        "marked folder toggle",
        app.doc
            .editor
            .document()
            .layer(folder)
            .unwrap()
            .props
            .visible,
        "",
    );
    app.undo();
    let before_folder = snapshot(app);
    app.show_layer_alone(folder);
    check(
        "folder isolation preserves child visibility",
        !app.doc
            .editor
            .document()
            .layer(outside)
            .unwrap()
            .props
            .visible
            && !app
                .doc
                .editor
                .document()
                .layer(sibling)
                .unwrap()
                .props
                .visible
            && app
                .doc
                .editor
                .document()
                .layer(folder)
                .unwrap()
                .props
                .visible,
        "",
    );
    app.show_layer_alone(folder);
    check(
        "folder isolation restores",
        snapshot(app) == before_folder,
        "",
    );
    app.new_document(16, 16, true);
    check(
        "visibility marks are document scoped",
        app.doc.visibility.marked.is_empty() && app.doc.visibility.alone.is_none(),
        "",
    );
    // new canvases open as views now: close the two this step opened
    app.run_pending(crate::app::Pending::CloseDoc);
    app.run_pending(crate::app::Pending::CloseDoc);
}

/// Filled path tools exercised through window input.
pub(super) fn shape_layer_tools(s: &mut Vec<Step>) {
    use crate::app::pen::{PenMode, PenTool};
    fn count(app: &App) -> usize {
        app.pen_layer().map_or(0, |w| w.shapes.len())
    }
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddShapeLayer {
            name: Some("shape-path-test".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.color = Color([255, 0, 0]);
        app.select_pen_tool(PenTool::Pen, PenMode::Basic);
        check(
            "shape layer uses path tools",
            app.pen_active() && app.shape_layer(),
            "",
        );
    }));
    let at = |i: usize| {
        let t = i as f32 * std::f32::consts::TAU / 48.0;
        pos2(300.0 + 80.0 * t.cos(), 300.0 + 80.0 * t.sin())
    };
    s.push(Step::Pen(vec![PenEvent::Down(at(0), 1.0)]));
    for i in 1..=48 {
        s.push(Step::Pen(vec![PenEvent::Move(at(i), 1.0)]));
    }
    s.push(Step::Pen(vec![PenEvent::Up(at(48))]));
    s.push(Step::Do(|app| {
        let w = app.pen_layer().unwrap();
        let l = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "freehand makes one closed filled figure",
            count(app) == 1
                && w.shapes[0].paths[0].closed
                && matches!(w.shapes[0].style, sumi_core::linework::Style::Fill { .. })
                && l.pixel(300, 300)[3] > 0.9,
            count(app),
        );
        app.undo();
        check("freehand is one undo step", count(app) == 0, count(app));
        app.redo();
        app.select_pen_tool(PenTool::Curve, PenMode::Basic);
    }));
    click(s, pos2(500.0, 250.0), Modifiers::SHIFT);
    click(s, pos2(700.0, 250.0), Modifiers::NONE);
    click(s, pos2(600.0, 450.0), Modifiers::SHIFT);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let w = app.pen_layer().unwrap();
        check(
            "three clicks and Enter fill a second figure",
            count(app) == 2
                && w.shapes[1].paths[0].closed
                && app
                    .doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .unwrap()
                    .pixel(600, 300)[3]
                    > 0.9,
            count(app),
        );
        if w.shapes.len() == 2 {
            let n = sumi_core::linework::pen_nodes(&w.shapes[1].paths[0]);
            check(
                "clicked corners preserve Shift",
                n.len() == 3 && n[0].sharp && !n[1].sharp && n[2].sharp,
                n.len(),
            );
        }
        app.select_pen_tool(PenTool::Recolor, PenMode::Basic);
        app.color = Color([0, 0, 255]);
    }));
    click(s, pos2(300.0, 300.0), Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "recolor hits figure interior",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(300, 300)
                == [0.0, 0.0, 1.0, 1.0],
            "",
        );
        app.undo();
        check(
            "undo restores figure color",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(300, 300)
                == [1.0, 0.0, 0.0, 1.0],
            "",
        );
        app.select_pen_tool(PenTool::Edit, PenMode::Basic);
    }));
    drag(
        s,
        pos2(500.0, 250.0),
        pos2(480.0, 230.0),
        Modifiers::CTRL,
        4,
    );
    s.push(Step::Screenshot("shape-path-tools.png"));
    s.push(Step::Do(|app| {
        let w = app.pen_layer().unwrap();
        let n = sumi_core::linework::pen_nodes(&w.shapes[1].paths[0]);
        check(
            "shape node drag replaces filled path",
            (n[0].x - 480.0).abs() < 1.0 && (n[0].y - 230.0).abs() < 1.0,
            "",
        );
        app.undo();
    }));
    click(s, pos2(500.0, 250.0), Modifiers::CTRL | Modifiers::ALT);
    s.push(Step::Do(|app| {
        let w = app.pen_layer().unwrap();
        check(
            "Ctrl+Alt toggles a shape corner",
            !sumi_core::linework::pen_nodes(&w.shapes[1].paths[0])[0].sharp,
            "",
        );
        app.undo();
    }));
    click(s, pos2(600.0, 300.0), Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "Ctrl inserts a shape node",
            app.pen_layer().unwrap().shapes[1].paths[0].points.len() == 4,
            "",
        );
        app.undo();
    }));
    click(s, pos2(500.0, 250.0), Modifiers::ALT);
    s.push(Step::Do(|app| {
        check(
            "Alt deletes a shape node",
            app.pen_layer().unwrap().shapes[1].paths[0].points.len() == 2,
            "",
        );
        app.undo();
    }));
    click(s, pos2(300.0, 300.0), Modifiers::ALT);
    s.push(Step::Do(|app| {
        check("Alt deletes a whole figure", count(app) == 1, count(app));
        app.undo();
        let w = app.pen_layer().unwrap();
        stash(
            "shape-node-x",
            sumi_core::linework::pen_nodes(&w.shapes[0].paths[0])[0].x as f32,
        );
    }));
    drag(
        s,
        pos2(300.0, 300.0),
        pos2(330.0, 320.0),
        Modifiers::CTRL | Modifiers::ALT,
        4,
    );
    s.push(Step::Do(|app| {
        let w = app.pen_layer().unwrap();
        let x = sumi_core::linework::pen_nodes(&w.shapes[0].paths[0])[0].x as f32;
        check(
            "dragging a figure moves the whole path",
            (x - stashed("shape-node-x") - 30.0).abs() < 1.0,
            x,
        );
        app.undo();
        app.select_pen_tool(PenTool::Curve, PenMode::Basic);
    }));
    click(s, pos2(800.0, 250.0), Modifiers::NONE);
    click(s, pos2(900.0, 250.0), Modifiers::NONE);
    click(s, pos2(850.0, 400.0), Modifiers::NONE);
    keys(s, Key::Backspace, Modifiers::NONE);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "Backspace removes the last clicked node",
            count(app) == 2,
            count(app),
        )
    }));
    click(s, pos2(800.0, 250.0), Modifiers::NONE);
    click(s, pos2(900.0, 250.0), Modifiers::NONE);
    click(s, pos2(850.0, 400.0), Modifiers::NONE);
    keys(s, Key::Escape, Modifiers::NONE);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "Escape cancels a clicked figure",
            count(app) == 2,
            count(app),
        );
        app.selftest_shape_tools();
        app.apply(Command::DeleteLayer {
            layer: app.doc.active_layer,
        });
        app.set_brush_tool(ToolKind::Pencil);
    }));
}
