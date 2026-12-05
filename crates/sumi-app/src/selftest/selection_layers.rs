use super::*;

/// Selection tools, painting limited by the selection, transform, move,
/// folders and masks — through injected input or the functions the panel
/// buttons call — with undo/redo, checking the results.
pub(super) fn selection_and_layers(s: &mut Vec<Step>) {
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const ALT: Modifiers = Modifiers::ALT;
    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::COMMAND;

    // a fresh layer on top, blue pencil
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("test".into()),
            above: None,
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color([0, 0, 255]);
        let b = app.brush_mut();
        b.size = 30.0;
        b.density = 1.0;
    }));

    // --- rectangle selection: new, Shift add, Alt subtract ---
    keys(s, Key::M, NONE);
    drag(s, pos2(100.0, 100.0), pos2(300.0, 300.0), NONE, 6);
    s.push(Step::Do(|app| {
        let b = app.doc.editor.document().selection_bounds();
        check(
            "rectangle selection",
            app.tool.canvas() == Some(CanvasTool::Rect) && b == Some((100, 100, 300, 300)),
            format!("bounds {b:?}"),
        );
    }));
    drag(s, pos2(250.0, 250.0), pos2(400.0, 400.0), SHIFT, 6);
    s.push(Step::Do(|app| {
        let b = app.doc.editor.document().selection_bounds();
        check(
            "Shift adds a rectangle",
            b == Some((100, 100, 400, 400))
                && selected(app, 350, 350)
                && selected(app, 150, 150)
                && !selected(app, 350, 150),
            format!("bounds {b:?}"),
        );
    }));
    drag(s, pos2(120.0, 120.0), pos2(180.0, 180.0), ALT, 4);
    s.push(Step::Do(|app| {
        check(
            "Alt subtracts a rectangle",
            !selected(app, 150, 150) && selected(app, 110, 110) && selected(app, 350, 350),
            format!("undo={:?}", app.doc.editor.undo_label()),
        );
    }));
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check(
            "undo the subtraction",
            selected(app, 150, 150),
            format!("redo={:?}", app.doc.editor.redo_label()),
        );
    }));
    keys(s, Key::Y, CTRL);
    s.push(Step::Do(|app| {
        check("redo the subtraction", !selected(app, 150, 150), "");
    }));

    // --- a stroke limited by the selection ---
    keys(s, Key::N, NONE);
    drag(s, pos2(50.0, 200.0), pos2(450.0, 200.0), NONE, 12);
    s.push(Step::Do(|app| {
        let (inside, left, right) = (
            alpha(app, 200, 200),
            alpha(app, 60, 200),
            alpha(app, 440, 200),
        );
        check(
            "stroke clipped by the selection",
            inside > 0.9 && left == 0.0 && right == 0.0,
            format!("alpha inside={inside} left={left} right={right}"),
        );
    }));
    // One current tool, and 清除图层 never reads it.
    s.push(Step::Do(|app| {
        app.select_selection_pen(false);
        app.set_canvas_tool(CanvasTool::Move);
        let left = app.tool.selection_pen();
        app.select_selection_pen(false);
        app.clear_layer();
        let (cleared, kept) = (alpha(app, 200, 200), selected(app, 200, 200));
        app.undo();
        let back = alpha(app, 200, 200);
        app.set_brush_tool(ToolKind::Pencil);
        check(
            "the move tool leaves the selection pen; Delete clears the layer under it",
            left.is_none() && cleared == 0.0 && kept && back > 0.9,
            format!("pen {left:?} alpha {cleared}->{back} selected {kept}"),
        );
    }));

    // --- Ctrl+T: scale (Shift keeps the ratio) and rotate, then Enter ---
    keys(s, Key::D, CTRL);
    keys(s, Key::M, NONE);
    drag(s, pos2(500.0, 100.0), pos2(700.0, 200.0), NONE, 4);
    s.push(Step::Do(|app| app.fill_layer()));
    s.push(Step::Wait);
    keys(s, Key::T, CTRL);
    s.push(Step::Do(|app| {
        let src = app.doc.transform.as_ref().map(|t| t.src);
        check(
            "Ctrl+T frames the selection",
            src == Some([500.0, 100.0, 700.0, 200.0]),
            format!("{src:?}"),
        );
    }));
    // bottom-right handle to (800, 240) with Shift: ratio kept → (800, 250)
    drag(s, pos2(700.0, 200.0), pos2(800.0, 240.0), SHIFT, 6);
    // drag outside the frame along a quarter circle around its middle
    let (cx, cy, r) = (650.0f32, 175.0f32, 250.0f32);
    let arc: Vec<Pos2> = (0..=9)
        .map(|i| {
            let a = (i as f32 / 9.0) * std::f32::consts::FRAC_PI_2;
            pos2(cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    drag_path(s, &arc);
    s.extend((0..4).map(|_| Step::Wait));
    s.push(Step::WaitTransform);
    s.push(Step::Do(|app| {
        let corners = app.doc.transform.as_ref().map(|t| t.corners());
        let ok = corners.is_some_and(|c| {
            (c[0] - pos2(725.0, 25.0)).length() < 1.0 && (c[2] - pos2(575.0, 325.0)).length() < 1.0
        });
        check(
            "transform frame scaled x1.5 (Shift) and rotated 90 degrees",
            ok,
            format!("{corners:?}"),
        );
        let previewing = app
            .doc
            .transform
            .as_ref()
            .is_some_and(|t| t.preview.is_some());
        check("transform preview shown", previewing, "");
    }));
    s.push(Step::Screenshot("transform.png"));
    s.push(Step::Wait);
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let b = app.doc.editor.document().selection_bounds();
        check(
            "transform applied as one command",
            app.doc.transform.is_none()
                && app.doc.editor.undo_label() == Some("transform")
                && alpha(app, 650, 300) > 0.9
                && alpha(app, 550, 150) == 0.0
                && near(b, (575, 25, 725, 325), 3),
            format!(
                "undo={:?} a(650,300)={} a(550,150)={} sel={b:?}",
                app.doc.editor.undo_label(),
                alpha(app, 650, 300),
                alpha(app, 550, 150)
            ),
        );
    }));

    // --- the move tool: drag the whole layer by (40, 40) ---
    keys(s, Key::D, CTRL);
    s.push(Step::Do(|app| app.set_canvas_tool(CanvasTool::Move)));
    drag(s, pos2(650.0, 175.0), pos2(690.0, 215.0), NONE, 8);
    s.push(Step::Do(|app| {
        check(
            "move tool moves the layer",
            app.doc.editor.undo_label() == Some("move")
                && alpha(app, 600, 50) == 0.0
                && alpha(app, 750, 350) > 0.9,
            format!(
                "undo={:?} a(600,50)={} a(750,350)={}",
                app.doc.editor.undo_label(),
                alpha(app, 600, 50),
                alpha(app, 750, 350)
            ),
        );
    }));
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check("undo the move", alpha(app, 600, 50) > 0.9, "");
    }));
    keys(s, Key::Y, CTRL);
    s.push(Step::Do(|app| {
        check("redo the move", alpha(app, 600, 50) == 0.0, "");
    }));

    // --- free deform (Ctrl + corner) and grid warp on a new block ---
    keys(s, Key::M, NONE);
    drag(s, pos2(850.0, 500.0), pos2(1000.0, 650.0), NONE, 4);
    s.push(Step::Do(|app| app.fill_layer()));
    keys(s, Key::T, CTRL);
    drag(s, pos2(1000.0, 650.0), pos2(1050.0, 700.0), CTRL, 5);
    s.push(Step::Do(|app| {
        let kind = app.doc.transform.as_ref().map(|t| t.kind());
        check(
            "Ctrl+corner switches to free deform",
            kind == Some(crate::xform::XformKind::Deform),
            format!("{kind:?}"),
        );
    }));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        check(
            "free deform applied",
            app.doc.editor.undo_label() == Some("free deform") && alpha(app, 1030, 680) > 0.5,
            format!(
                "undo={:?} a(1030,680)={}",
                app.doc.editor.undo_label(),
                alpha(app, 1030, 680)
            ),
        );
        app.grid_size = (4, 4);
        app.begin_transform(crate::xform::XformKind::Grid);
    }));
    // the middle node of the 4×4 grid over (850, 500)–(1050, 700)
    drag(s, pos2(950.0, 600.0), pos2(975.0, 625.0), NONE, 5);
    s.extend((0..3).map(|_| Step::Wait));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        check(
            "grid warp applied",
            app.doc.editor.undo_label() == Some("grid warp"),
            format!(
                "undo={:?} status={:?}",
                app.doc.editor.undo_label(),
                app.status
            ),
        );
    }));
    keys(s, Key::D, CTRL);

    // --- lasso: a dragged triangle, then a clicked one added with Shift ---
    keys(s, Key::L, NONE);
    let mut tri = Vec::new();
    for (a, b) in [
        (pos2(100.0, 500.0), pos2(300.0, 500.0)),
        (pos2(300.0, 500.0), pos2(200.0, 700.0)),
        (pos2(200.0, 700.0), pos2(100.0, 500.0)),
    ] {
        for i in 0..8 {
            tri.push(a + (b - a) * (i as f32 / 8.0));
        }
    }
    drag_path(s, &tri);
    s.push(Step::Do(|app| {
        check(
            "lasso drag selects a triangle",
            selected(app, 200, 560) && !selected(app, 120, 690) && !selected(app, 690, 215),
            format!("bounds {:?}", app.doc.editor.document().selection_bounds()),
        );
    }));
    click(s, pos2(400.0, 500.0), SHIFT);
    click(s, pos2(600.0, 500.0), NONE);
    click(s, pos2(500.0, 700.0), NONE);
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        check(
            "lasso clicks add a polygon (Shift)",
            selected(app, 500, 560) && selected(app, 200, 560) && !selected(app, 420, 690),
            format!("bounds {:?}", app.doc.editor.document().selection_bounds()),
        );
    }));

    // --- magic wand on the moved block ---
    keys(s, Key::D, CTRL);
    keys(s, Key::W, NONE);
    click(s, pos2(690.0, 215.0), NONE);
    s.push(Step::Do(|app| {
        let b = app.doc.editor.document().selection_bounds();
        check(
            "magic wand selects the block",
            near(b, (615, 65, 765, 365), 3) && selected(app, 690, 215) && !selected(app, 100, 100),
            format!("bounds {b:?}"),
        );
    }));
    keys(s, Key::D, CTRL);

    // --- folders: new folder, move the layer into it, pass-through ---
    s.push(Step::Do(|app| {
        let test = test_layer(app);
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddFolder {
            name: Some("folder".into()),
            above: Some(test),
            parent: None,
            pass_through: false,
        }) {
            stash("folder", layer as f32);
        }
        app.set_active(test, false);
    }));
    // Ctrl+[ : up, into the open folder right above
    keys(s, Key::OpenBracket, CTRL);
    s.push(Step::Do(|app| {
        let folder = stashed("folder") as LayerId;
        let loc = app.doc.editor.document().location(test_layer(app));
        check(
            "Ctrl+[ moves the layer into the folder",
            loc.as_ref().is_ok_and(|l| l.parent == Some(folder)),
            format!("{loc:?}"),
        );
        app.apply(Command::SetLayer {
            layer: folder,
            name: None,
            opacity: None,
            visible: None,
            blend: None,
            clipping: None,
            pass_through: Some(true),
            locks: None,
            selection_source: None,
        });
        let pt = app
            .doc
            .editor
            .document()
            .layer(folder)
            .is_ok_and(|l| l.props.pass_through);
        check("folder set to pass-through", pt, "");
    }));
    keys(s, Key::Z, CTRL);
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        let folder = stashed("folder") as LayerId;
        let doc = app.doc.editor.document();
        let pt = doc.layer(folder).is_ok_and(|l| l.props.pass_through);
        let loc = doc.location(test_layer(app));
        check(
            "undo pass-through and the move into the folder",
            !pt && loc.as_ref().is_ok_and(|l| l.parent.is_none()),
            format!("{loc:?}"),
        );
    }));
    keys(s, Key::Y, CTRL);
    keys(s, Key::Y, CTRL);
    s.push(Step::Do(|app| {
        let folder = stashed("folder") as LayerId;
        let doc = app.doc.editor.document();
        let pt = doc.layer(folder).is_ok_and(|l| l.props.pass_through);
        let loc = doc.location(test_layer(app));
        check(
            "redo the move and pass-through",
            pt && loc.as_ref().is_ok_and(|l| l.parent == Some(folder)),
            format!("{loc:?}"),
        );
        // painting on the folder itself is refused
        app.set_active(folder, false);
        app.set_brush_tool(ToolKind::Pencil);
    }));
    drag(s, pos2(300.0, 300.0), pos2(500.0, 500.0), NONE, 6);
    s.push(Step::Do(|app| {
        check(
            "painting on a folder is refused",
            app.doc.editor.undo_label() == Some("layer properties")
                && app.status.contains("文件夹"),
            format!(
                "undo={:?} status={:?}",
                app.doc.editor.undo_label(),
                app.status
            ),
        );
        app.set_active(test_layer(app), false);
    }));

    // --- masks: add, paint on the mask, switch it off and on ---
    s.push(Step::Do(|app| {
        crate::layers::add_mask(app, MaskInit::RevealAll);
        check(
            "new mask becomes the edit target",
            app.edit_target() == Target::Mask,
            format!("{:?}", app.edit_target()),
        );
        app.color = Color::BLACK;
    }));
    drag(s, pos2(620.0, 100.0), pos2(760.0, 100.0), NONE, 10);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let hide = layer_named(doc, "test")
            .and_then(|l| l.mask.as_ref())
            .map_or(-1.0, |m| m.value(690, 100));
        let px = render_px(app, 690, 100);
        check(
            "mask stroke hides the layer, pixels untouched",
            app.doc.editor.undo_label() == Some("mask stroke")
                && hide > 0.9
                && alpha(app, 690, 100) > 0.9
                && px[0] > 200
                && px[2] > 200,
            format!("hide={hide} alpha={} render={px:?}", alpha(app, 690, 100)),
        );
    }));
    s.push(Step::Do(|app| {
        let layer = test_layer(app);
        app.apply(Command::SetMaskEnabled {
            layer,
            enabled: false,
        });
        let off = render_px(app, 690, 100);
        app.apply(Command::SetMaskEnabled {
            layer,
            enabled: true,
        });
        let on = render_px(app, 690, 100);
        check(
            "mask off shows the layer, on hides it",
            off[0] < 30 && off[2] > 200 && on[0] > 200,
            format!("off={off:?} on={on:?}"),
        );
    }));
    keys(s, Key::Z, CTRL); // mask on
    keys(s, Key::Z, CTRL); // mask off
    keys(s, Key::Z, CTRL); // mask stroke
    s.push(Step::Do(|app| {
        let px = render_px(app, 690, 100);
        check(
            "undo the mask toggles and the mask stroke",
            px[0] < 30 && px[2] > 200 && app.doc.editor.undo_label() == Some("add mask"),
            format!("render={px:?} undo={:?}", app.doc.editor.undo_label()),
        );
    }));
    keys(s, Key::Y, CTRL);
    s.push(Step::Do(|app| {
        let px = render_px(app, 690, 100);
        check(
            "redo the mask stroke",
            px[0] > 200,
            format!("render={px:?}"),
        );
        let tree: Vec<String> = app
            .doc
            .editor
            .document()
            .layer_infos()
            .iter()
            .map(|l| format!("{}{}:{:?}", "  ".repeat(l.depth), l.name, l.kind))
            .collect();
        println!("selftest: tree={tree:?}");
    }));
}
