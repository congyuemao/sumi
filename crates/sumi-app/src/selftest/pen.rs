use super::*;

pub(super) fn pressure_edit_steps(s: &mut Vec<Step>) {
    use crate::app::pen::{PenMode, PenTool};
    use sumi_core::linework::{PenCurve, PenNode, PenStyle, PressureChannel, PressureMark};

    fn mark(app: &App) -> Option<PressureMark> {
        app.pen_layer()?
            .paths()
            .first()?
            .nodes
            .first()?
            .pressure_points
            .first()
            .cloned()
    }

    s.push(Step::Do(|app| {
        app.new_document(400, 256, true);
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddPenLayer {
            name: Some("笔压".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) else {
            return;
        };
        app.set_active(layer, false);
        app.apply(Command::PenPath {
            layer,
            nodes: vec![PenNode::at(50.0, 128.0), PenNode::at(350.0, 128.0)],
            style: PenStyle {
                size: 18.0,
                min_density: 0.0,
                color: Color([42, 65, 117]),
                ..Default::default()
            },
            curve: PenCurve::Normal,
            closed: false,
            symmetry: None,
        });
        app.select_pen_tool(PenTool::Pressure, PenMode::Basic);
        app.pen.pressure_channel = PressureChannel::Width;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| app.zoom_to(1.0)));
    s.push(Step::Wait);
    drag(s, pos2(50.0, 128.0), pos2(90.0, 128.0), Modifiers::NONE, 3);
    s.push(Step::Do(|app| {
        let values = app.pen_layer().and_then(|w| {
            w.paths()
                .first()
                .map(|p| (p.nodes[0].pressure, p.nodes[0].density_pressure))
        });
        check(
            "horizontal pressure drag increases only width past 100%",
            values.is_some_and(|(w, d)| w > 1.2 && d == Some(1.0)),
            format!("{values:?}"),
        );
    }));
    s.push(Step::UiClick("pen-pressure-density"));
    s.push(Step::Wait);
    drag(
        s,
        pos2(200.0, 128.0),
        pos2(145.0, 128.0),
        Modifiers::NONE,
        4,
    );
    s.push(Step::Do(|app| {
        let point = mark(app);
        check(
            "pressing the curve inserts a density knot and edits it",
            app.pen.pressure_channel == PressureChannel::Density
                && point.as_ref().is_some_and(|m| {
                    (m.at - 0.5).abs() < 0.02
                        && m.pressure >= 1.0
                        && m.density_pressure.is_some_and(|d| d < 0.7)
                }),
            format!("{point:?}"),
        );
        app.undo();
        check(
            "adding and dragging the pressure point is one undo",
            mark(app).is_none(),
            "",
        );
        app.redo();
    }));
    drag(
        s,
        pos2(200.0, 128.0),
        pos2(245.0, 128.0),
        Modifiers::COMMAND,
        3,
    );
    s.push(Step::Do(|app| {
        let point = mark(app);
        check(
            "pressure point slides on its segment",
            point.as_ref().is_some_and(|m| {
                (m.at - 0.65).abs() < 0.02 && m.density_pressure.is_some_and(|d| d < 0.7)
            }),
            format!("{point:?}"),
        );
        let doc = app.doc.editor.document();
        let saved = sumi_format::save_bytes(doc).and_then(|b| sumi_format::load_bytes(&b));
        let expected = app.pen_layer();
        check(
            "edited pressure handles survive saving and reopening",
            saved.is_ok_and(|f| {
                f.doc
                    .layer(app.doc.active_layer)
                    .ok()
                    .and_then(|l| l.linework.clone())
                    == expected
            }),
            "",
        );
    }));
    click(s, pos2(140.0, 128.0), Modifiers::NONE);
    let box_mod = Modifiers {
        shift: true,
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    drag(s, pos2(110.0, 93.0), pos2(270.0, 160.0), box_mod, 3);
    drag(
        s,
        pos2(245.0, 128.0),
        pos2(225.0, 128.0),
        Modifiers::NONE,
        3,
    );
    s.push(Step::Do(|app| {
        let knots = |app: &App| {
            app.pen_layer()
                .and_then(|w| {
                    w.paths().first().map(|p| {
                        p.nodes[0]
                            .pressure_points
                            .iter()
                            .filter_map(|q| q.density_pressure)
                            .collect::<Vec<_>>()
                    })
                })
                .unwrap_or_default()
        };
        let after = knots(app);
        app.undo();
        let before = knots(app);
        check(
            "Shift+Ctrl marquee adjusts both selected pressure points in one undo",
            after.len() == 2
                && before.len() == 2
                && before.iter().zip(&after).all(|(a, b)| a - b > 0.15),
            format!("before={before:?} after={after:?}"),
        );
        app.redo();
    }));
    s.push(Step::Screenshot("pen-edit.png"));
    drag(s, pos2(120.0, 96.0), pos2(165.0, 158.0), Modifiers::ALT, 3);
    click(s, pos2(245.0, 128.0), Modifiers::ALT);
    s.push(Step::Do(|app| {
        check(
            "Alt marquee deselects the left knot and Alt click deletes the selected knot",
            app.pen_layer().is_some_and(|w| {
                w.shapes[0].paths[0].points.len() == 2
                    && w.shapes[0].paths[0].points[0].pressure.len() == 1
            }) && mark(app).is_some_and(|q| q.at < 0.5),
            "",
        );
        app.undo();
        check(
            "undo restores the slid pressure point",
            app.pen_layer().is_some_and(|w| {
                w.shapes[0].paths[0].points[0]
                    .pressure
                    .iter()
                    .any(|m| (m.pos - 0.65).abs() < 0.02)
            }),
            "",
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        app.pen.pressure_channel = PressureChannel::Width;
        app.set_brush_tool(ToolKind::Pencil);
    }));
}

/// Exercise intersection sampling across two pen layers through the canvas.
pub(super) fn pen_eraser_sources(s: &mut Vec<Step>) {
    use crate::app::pen::{PenMode, PenTool};
    use sumi_core::linework::{EraseExtent, PenCurve, PenLayerScope, PenNode, PenStyle};

    s.push(Step::Do(|app| {
        for (name, segments) in [
            ("erase target", vec![(200., 500., 600., 500.)]),
            (
                "crossing source",
                vec![(300., 410., 300., 590.), (500., 410., 500., 590.)],
            ),
        ] {
            let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddPenLayer {
                name: Some(name.into()),
                above: Some(app.doc.active_layer),
                parent: None,
            }) else {
                return;
            };
            for (x1, y1, x2, y2) in segments {
                app.apply(Command::PenPath {
                    layer,
                    nodes: vec![PenNode::at(x1, y1), PenNode::at(x2, y2)],
                    closed: false,
                    style: PenStyle {
                        size: 6.0,
                        ..PenStyle::default()
                    },
                    curve: PenCurve::Bezier,
                    symmetry: None,
                });
            }
        }
        let layer = layer_named(app.doc.editor.document(), "erase target")
            .unwrap()
            .id;
        app.set_active(layer, false);
        app.select_pen_tool(PenTool::Eraser, PenMode::Basic);
        app.pen.erase_target = PenLayerScope::Current;
        app.pen.erase_extent = EraseExtent::Intersection;
        app.pen.intersection_source = Some(PenLayerScope::All);
    }));
    click(s, pos2(400.0, 500.0), Modifiers::NONE);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let layer = doc.layer(app.doc.active_layer).unwrap();
        check(
            "line eraser stops at crossings on another layer",
            layer.pixel(250, 500)[3] > 0.9
                && layer.pixel(400, 500)[3] == 0.0
                && layer.pixel(550, 500)[3] > 0.9,
            "",
        );
        let expected = layer.linework.clone();
        let saved = sumi_format::save_bytes(doc).and_then(|b| sumi_format::load_bytes(&b));
        check(
            "split pen records survive sai2",
            saved.is_ok_and(|s| {
                layer_named(&s.doc, "erase target").is_some_and(|l| l.linework == expected)
            }),
            "",
        );
        app.undo();
        check(
            "cross-layer erase undoes in one step",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(400, 500)[3]
                > 0.9,
            "",
        );
        for name in ["erase target", "crossing source"] {
            if let Some(l) = layer_named(app.doc.editor.document(), name) {
                app.apply(Command::DeleteLayer { layer: l.id });
            }
        }
        app.pen.intersection_source = None;
        app.pen.erase_extent = EraseExtent::Touched;
    }));
}

pub(super) fn pen_layer(s: &mut Vec<Step>) {
    fn pen(app: &App) -> Option<std::sync::Arc<sumi_core::linework::Linework>> {
        layer_named(app.doc.editor.document(), "pen-test").and_then(|l| l.linework.clone())
    }
    fn pa(app: &App, x: i32, y: i32) -> f32 {
        layer_named(app.doc.editor.document(), "pen-test").map_or(-1.0, |l| l.pixel(x, y)[3])
    }
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddPenLayer {
            name: Some("pen-test".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
        app.select_pen_tool(
            crate::app::pen::PenTool::Pen,
            crate::app::pen::PenMode::Basic,
        );
        app.brush_mut().size = 6.0;
        check(
            "a pen layer shows the pen tools",
            app.pen_active() && app.brush().size == 6.0,
            "",
        );
    }));
    s.push(Step::Wait);
    s.push(Step::RevealToolOption(egui::Id::unique(
        "sumi-pen-hook-range",
    )));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-pen-hook-range"));
    s.push(Step::Do(|app| {
        check(
            "freehand Anti-Hook is adjustable in screen pixels",
            app.pen_brush().details.anti_hook == Some(5),
            "",
        );
        app.pen_brush_mut().details.anti_hook = None;
    }));
    s.push(Step::Do(|app| {
        stash(
            "review-preview-visible",
            f32::from(app.ui_cfg.show_brush_preview),
        );
        app.ui_cfg.show_brush_preview = true;
        let first = app
            .custom_tools
            .iter()
            .position(|c| c.set == 2 && c.cell == 6 && c.pen.is_none())
            .unwrap();
        let second = app
            .custom_tools
            .iter()
            .position(|c| c.set == 2 && c.cell == 7 && c.pen.is_none())
            .unwrap();
        app.custom_tools[first].cell = 7;
        app.custom_tools[second].cell = 6;
        app.pen.tab = 2;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    // The Anti-Hook step above scrolled the tool column down; on a short
    // window that hides the grid, so bring each cell back before clicking.
    s.push(Step::RevealToolOption(egui::Id::unique((
        "sumi-grid",
        2usize,
        6usize,
    ))));
    s.push(Step::Wait);
    s.push(Step::ToolCell(2, 6));
    s.push(Step::Do(|app| {
        check(
            "linework selection pen survives raster cell reorder",
            app.tool.selection_pen() == Some(false)
                && app
                    .tool
                    .custom()
                    .is_some_and(|i| app.custom_tools[i].cell == 7),
            "",
        );
    }));
    // The shortcut picks the same Ver.1 selection pen as the tool cell.
    s.push(Step::Context(|app, ctx| {
        let panel = (app.tool, app.tool_ui.set);
        app.set_brush_tool(ToolKind::Pencil);
        let handled = app.run_action("Tool_selpen", ctx);
        check(
            "the selection pen shortcut picks the tool cell's linework selection pen",
            handled && (app.tool, app.tool_ui.set) == panel,
            format!("{:?} set {} vs {panel:?}", app.tool, app.tool_ui.set),
        );
    }));
    s.push(Step::ToolCell(2, 7));
    s.push(Step::Do(|app| {
        check(
            "linework selection eraser survives raster cell reorder",
            app.tool.selection_pen() == Some(true)
                && app
                    .tool
                    .custom()
                    .is_some_and(|i| app.custom_tools[i].cell == 6),
            "",
        );
        for cell in &mut app.custom_tools {
            if cell.set == 2 && cell.pen.is_none() && [6, 7].contains(&cell.cell) {
                cell.cell = 13 - cell.cell;
            }
        }
        app.pen.tab = 0;
    }));
    s.push(Step::Wait);
    s.push(Step::RevealToolOption(egui::Id::unique((
        "sumi-grid",
        0usize,
        0usize,
    ))));
    s.push(Step::Wait);
    s.push(Step::ToolCell(0, 0));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        if let Some(egui::TextureId::Managed(id)) = app.preview_texture_id() {
            stash("review-basic-preview", id as f32);
        }
        app.pen.tab = 1;
    }));
    s.push(Step::Wait);
    s.push(Step::RevealToolOption(egui::Id::unique((
        "sumi-grid",
        1usize,
        0usize,
    ))));
    s.push(Step::Wait);
    s.push(Step::ToolCell(1, 0));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check("binary linework rebuilds the strip using its ink brush", app.preview_uses_binary_ink() && matches!(app.preview_texture_id(), Some(egui::TextureId::Managed(id)) if id as f32 != stashed("review-basic-preview")), "");
        app.pen.tab = 0;
        app.select_pen_tool(crate::app::pen::PenTool::Pen, crate::app::pen::PenMode::Basic);
        app.ui_cfg.show_brush_preview = stashed("review-preview-visible") != 0.;
    }));
    pen_line(s, pos2(200.0, 300.0), pos2(600.0, 300.0), 1.0, 16);
    s.push(Step::Do(|app| {
        let paths = pen(app).map_or(0, |w| w.path_count());
        check(
            "the pen draws a vector line",
            paths == 1
                && pa(app, 400, 300) > 0.9
                && app.doc.editor.undo_label() == Some("pen line"),
            format!("{paths} paths, alpha {}", pa(app, 400, 300)),
        );
        app.select_pen_tool(
            crate::app::pen::PenTool::Eraser,
            crate::app::pen::PenMode::Basic,
        );
        app.brush_mut().size = 20.0;
    }));
    drag(
        s,
        pos2(400.0, 250.0),
        pos2(400.0, 350.0),
        Modifiers::NONE,
        6,
    );
    s.push(Step::Do(|app| {
        let paths = pen(app).map_or(9, |w| w.path_count());
        check(
            "修正液 rubs out where it touches (the line falls apart in two)",
            paths == 2 && pa(app, 400, 300) == 0.0 && pa(app, 250, 300) > 0.9,
            format!("{paths} paths"),
        );
        app.undo();
        app.select_pen_tool(
            crate::app::pen::PenTool::Edit,
            crate::app::pen::PenMode::Basic,
        );
    }));
    drag(
        s,
        pos2(400.0, 300.0),
        pos2(400.0, 400.0),
        Modifiers::SHIFT | Modifiers::ALT,
        8,
    );
    s.push(Step::Do(|app| {
        check(
            "编辑路径 drags a line",
            pa(app, 400, 400) > 0.9 && pa(app, 400, 300) < 0.05,
            format!(
                "alpha at new {} old {}",
                pa(app, 400, 400),
                pa(app, 400, 300)
            ),
        );
        app.select_pen_tool(
            crate::app::pen::PenTool::Curve,
            crate::app::pen::PenMode::Basic,
        );
    }));
    click(s, pos2(200.0, 550.0), Modifiers::NONE);
    click(s, pos2(400.0, 650.0), Modifiers::NONE);
    click(s, pos2(600.0, 550.0), Modifiers::NONE);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let w = pen(app);
        let nodes = w
            .as_ref()
            .and_then(|w| w.paths().last().map(|p| p.nodes.len()))
            .unwrap_or(0);
        check(
            "曲线 makes a line through the clicked points",
            w.is_some_and(|w| w.path_count() == 2) && nodes == 3 && pa(app, 400, 650) > 0.5,
            format!("{nodes} nodes"),
        );
        // the 二值 group: a binary line
        app.pen.tab = 1;
        app.select_pen_tool(
            crate::app::pen::PenTool::Pen,
            crate::app::pen::PenMode::Binary,
        );
    }));
    pen_line(s, pos2(200.0, 450.0), pos2(600.0, 470.0), 1.0, 12);
    s.push(Step::Do(|app| {
        let mut partial = 0;
        let mut full = 0;
        for y in 430..490 {
            for x in 190..610 {
                let a = pa(app, x, y);
                if a > 0.999 {
                    full += 1;
                } else if a > 0.0 {
                    partial += 1;
                }
            }
        }
        check(
            "the 二值 group draws binary pen lines",
            full > 300 && partial == 0,
            format!("{full} full, {partial} partial"),
        );
        app.pen.tab = 0;
        app.select_pen_tool(
            crate::app::pen::PenTool::Edit,
            crate::app::pen::PenMode::Basic,
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Screenshot("pen.png"));
    s.push(Step::Do(|app| {
        use sumi_core::linework::{PenCurve, PenNode, PenStyle};
        app.pen.curve = PenCurve::Bezier;
        check(
            "Bezier mode selected",
            app.pen_curve() == PenCurve::Bezier,
            "",
        );
        app.pen.mode = crate::app::pen::PenMode::Ver1;
        check(
            "Ver.1 forces its curve",
            app.pen_curve() == PenCurve::Ver1,
            "",
        );
        app.pen.mode = crate::app::pen::PenMode::Basic;
        let mut a = PenNode::at(200.0, 200.0);
        a.handle_in = Some([140.0, 200.0]);
        a.handle_out = Some([260.0, 200.0]);
        app.apply(Command::PenPath {
            symmetry: None,
            layer: app.doc.active_layer,
            nodes: vec![a, PenNode::at(600.0, 200.0)],
            closed: false,
            style: PenStyle::default(),
            curve: PenCurve::Bezier,
        });
    }));
    s.push(Step::Do(|app| {
        app.pen.tool = crate::app::pen::PenTool::Pen;
    }));
    s.push(Step::Wait);
    s.push(Step::Screenshot("bezier-options.png"));
    s.push(Step::Do(|app| {
        app.pen.tool = crate::app::pen::PenTool::Edit;
    }));
    click(s, pos2(200.0, 200.0), Modifiers::NONE);
    drag(
        s,
        pos2(260.0, 200.0),
        pos2(260.0, 240.0),
        Modifiers::CTRL,
        4,
    );
    s.push(Step::Do(|app| {
        let n = pen(app).unwrap().paths().last().unwrap().nodes[0].clone();
        let near = |a: Option<[f64; 2]>, b: [f64; 2]| {
            a.is_some_and(|a| (a[0] - b[0]).hypot(a[1] - b[1]) < 1.0)
        };
        check(
            "Smooth Bezier handle rotates the opposite handle at its original length",
            near(n.handle_out, [260.0, 240.0]) && near(n.handle_in, [150.077, 166.718]),
            format!("{n:?}"),
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Screenshot("bezier-handles.png"));
    drag(
        s,
        pos2(260.0, 240.0),
        pos2(280.0, 250.0),
        Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::NONE
        },
        4,
    );
    s.push(Step::Do(|app| {
        let n = pen(app).unwrap().paths().last().unwrap().nodes[0].clone();
        let near = |a: Option<[f64; 2]>, b: [f64; 2]| {
            a.is_some_and(|a| (a[0] - b[0]).hypot(a[1] - b[1]) < 1.0)
        };
        check(
            "Shift+Alt bends one Bezier handle",
            near(n.handle_out, [280.0, 250.0]) && near(n.handle_in, [150.077, 166.718]),
            format!("{n:?}"),
        );
    }));
    drag(
        s,
        pos2(200.0, 200.0),
        pos2(220.0, 210.0),
        Modifiers::CTRL,
        4,
    );
    s.push(Step::Do(|app| {
        let n = pen(app).unwrap().paths().last().unwrap().nodes[0].clone();
        let near = |a: Option<[f64; 2]>, b: [f64; 2]| {
            a.is_some_and(|a| (a[0] - b[0]).hypot(a[1] - b[1]) < 1.0)
        };
        check(
            "Bezier node drag translates handles",
            near(n.handle_out, [300.0, 260.0]) && near(n.handle_in, [170.077, 176.718]),
            format!("{n:?}"),
        );
        app.undo();
        let n = pen(app).unwrap().paths().last().unwrap().nodes[0].clone();
        check(
            "Bezier drag is one undo step",
            near(n.handle_out, [280.0, 250.0]) && (n.x - 200.0).abs() < 1.0,
            format!("{n:?}"),
        );
        app.pen.curve = sumi_core::linework::PenCurve::Normal;
    }));
    drag(
        s,
        pos2(280.0, 250.0),
        pos2(310.0, 310.0),
        Modifiers::CTRL | Modifiers::SHIFT,
        4,
    );
    s.push(Step::Do(|app| {
        let w = pen(app).unwrap();
        let paths = w.paths();
        let n = &paths.last().unwrap().nodes[0];
        let ok = n.handle_out.zip(n.handle_in).is_some_and(|(h, op)| {
            (h[0] - 328.54).hypot(h[1] - 280.34) < 2.0
                && (op[0] - 150.077).hypot(op[1] - 166.718) < 1.5
        });
        check(
            "Shift+Ctrl stretches a handle along its original direction",
            ok,
            format!("{n:?}"),
        );
    }));
    drag(
        s,
        pos2(200.0, 200.0),
        pos2(180.0, 220.0),
        Modifiers::CTRL | Modifiers::ALT,
        4,
    );
    s.push(Step::Do(|app| {
        let w = pen(app).unwrap();
        let paths = w.paths();
        let n = &paths.last().unwrap().nodes[0];
        let ok = n.handle_out.zip(n.handle_in).is_some_and(|(h, op)| {
            (h[0] - 180.0).hypot(h[1] - 220.0) < 1.5 && (op[0] - 220.0).hypot(op[1] - 180.0) < 1.5
        });
        check(
            "Ctrl+Alt redraws equal opposite handles from the anchor",
            ok && !n.sharp,
            format!("{n:?}"),
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        if let Some(l) = layer_named(app.doc.editor.document(), "pen-test") {
            let id = l.id;
            app.apply(Command::DeleteLayer { layer: id });
        }
        app.select_pen_tool(
            crate::app::pen::PenTool::Pen,
            crate::app::pen::PenMode::Basic,
        );
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
}

pub(super) fn pen_geometry_tools(s: &mut Vec<Step>) {
    use crate::app::pen::{PathEditMode, PenMode, PenTool};
    use sumi_core::linework::{PenCurve, PenNode, PenStyle};
    fn positions(app: &App) -> Vec<[f64; 2]> {
        app.pen_layer()
            .filter(|w| w.path_count() == 1)
            .map(|w| {
                sumi_core::linework::abs_nodes(&w.shapes[0].paths[0])
                    .into_iter()
                    .map(|n| n.point)
                    .collect()
            })
            .unwrap_or_default()
    }
    fn near(p: [f64; 2], at: [f64; 2]) -> bool {
        (p[0] - at[0]).hypot(p[1] - at[1]) < 2.0
    }
    s.push(Step::Do(|app| {
        let Some(Outcome::LayerAdded { layer: parent }) = app.apply(Command::AddFolder {
            name: Some("pen review folder".into()),
            above: Some(app.doc.active_layer),
            parent: None,
            pass_through: false,
        }) else {
            return;
        };
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddPenLayer {
            name: Some("pen-geometry-test".into()),
            above: None,
            parent: Some(parent),
        }) else {
            return;
        };
        app.set_active(layer, false);
        let mut a = PenNode::at(240.0, 320.0);
        a.sharp = true;
        let mut b = PenNode::at(440.0, 320.0);
        b.sharp = true;
        app.apply(Command::PenPath {
            layer,
            nodes: vec![a, b],
            closed: false,
            style: PenStyle::default(),
            curve: PenCurve::Normal,
            symmetry: None,
        });
        app.select_pen_tool(PenTool::Edit, PenMode::Basic);
        app.pen.edit_mode = PathEditMode::Edit;
    }));
    for hidden in [true, false] {
        if hidden {
            s.push(Step::Do(|app| {
                let folder = app
                    .doc
                    .editor
                    .document()
                    .location(app.doc.active_layer)
                    .unwrap()
                    .parent
                    .unwrap();
                app.toggle_layer_visibility(folder);
            }));
        } else {
            s.push(Step::Do(|app| {
                let folder = app
                    .doc
                    .editor
                    .document()
                    .location(app.doc.active_layer)
                    .unwrap()
                    .parent
                    .unwrap();
                app.apply(
                    serde_json::from_value(
                        serde_json::json!({"op":"set_layer","layer":folder,"locks":{"paint":true}}),
                    )
                    .unwrap(),
                );
            }));
        }
        s.push(Step::Mouse(vec![MouseEvent::DownMod(
            pos2(340., 320.),
            Modifiers::SHIFT,
        )]));
        s.push(Step::Do(|app| {
            check(
                "review hidden or locked parent blocks pen gesture",
                !app.pen_dragging() && (app.status.contains("隐藏") || app.status.contains("锁定")),
                &app.status,
            )
        }));
        s.push(Step::Mouse(vec![MouseEvent::Up(pos2(390., 350.))]));
        s.push(Step::Do(|app| app.undo()));
    }
    click(s, pos2(340., 320.), Modifiers::CTRL);
    click(s, pos2(340., 320.), Modifiers::NONE);
    s.push(Step::Do(|app| {
        let inserted = app.selected_pen_nodes();
        app.undo();
        let gone = app.selected_pen_nodes().is_empty();
        app.redo();
        check(
            "review02 undo and redo resolve the inserted node by ID",
            inserted.len() == 1
                && inserted[0].node == 1
                && gone
                && app.selected_pen_nodes() == inserted,
            "",
        );
        app.undo();
    }));
    let copy = Modifiers::SHIFT | Modifiers::CTRL;
    drag(s, pos2(340.0, 320.0), pos2(420.0, 440.0), copy, 4);
    s.push(Step::Do(|app| {
        check(
            "Shift+Ctrl copies the grabbed path",
            app.pen_layer().is_some_and(|w| w.path_count() == 2),
            "",
        );
    }));
    for (last_move, release, expected) in [
        (pos2(520., 440.), pos2(490., 400.), 2),
        (pos2(490., 400.), pos2(520., 440.), 1),
    ] {
        s.push(Step::Mouse(vec![MouseEvent::DownMod(
            pos2(440., 320.),
            copy,
        )]));
        s.push(Step::Mouse(vec![MouseEvent::Move(last_move)]));
        s.push(Step::Mouse(vec![MouseEvent::Up(release)]));
        if expected == 2 {
            s.push(Step::Do(|app| {
                check(
                    "review07 release outside cancels connect",
                    app.pen_layer().is_some_and(|w| w.path_count() == 2),
                    "",
                )
            }));
        } else {
            s.push(Step::Do(|app| {
                let connected = app.pen_layer().is_some_and(|w| w.path_count() == 1);
                check(
                    "review07 release on endpoint connects without a final move",
                    connected,
                    "",
                );
                if connected {
                    app.undo();
                }
            }));
        }
    }
    drag(s, pos2(440.0, 320.0), pos2(520.0, 440.0), copy, 5);
    s.push(Step::Do(|app| {
        let p = positions(app);
        check(
            "Shift+Ctrl connects the grabbed control points",
            p.len() == 4 && near(p[3], [320.0, 440.0]),
            format!("{p:?}"),
        );
        app.undo();
        check(
            "undo restores both paths",
            app.pen_layer().is_some_and(|w| w.path_count() == 2),
            "",
        );
        app.redo();
    }));
    click(s, pos2(520.0, 440.0), Modifiers::SHIFT | Modifiers::ALT);
    drag(
        s,
        pos2(440.0, 320.0),
        pos2(485.0, 315.0),
        Modifiers::SHIFT,
        3,
    );
    s.push(Step::Do(|app| {
        let p = positions(app);
        check(
            "deformation leaves fixed anchors in place",
            p.len() == 4
                && near(p[1], [485.0, 315.0])
                && near(p[2], [520.0, 440.0])
                && near(p[0], [240.0, 320.0]),
            format!("{p:?}"),
        );
        app.undo();
    }));
    fn frame(s: &mut Vec<Step>) {
        drag(
            s,
            pos2(430.0, 295.0),
            pos2(535.0, 455.0),
            Modifiers::CTRL,
            4,
        );
        keys(s, Key::T, Modifiers::COMMAND);
        s.push(Step::Wait);
    }
    frame(s);
    drag(
        s,
        pos2(480.0, 380.0),
        pos2(520.0, 400.0),
        Modifiers::NONE,
        3,
    );
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let p = positions(app);
        check(
            "cancelled vector selection transform leaves all points untouched",
            app.doc.transform.is_none()
                && p.len() == 4
                && near(p[1], [440.0, 320.0])
                && near(p[2], [520.0, 440.0]),
            format!("{p:?}"),
        );
    }));
    frame(s);
    drag(
        s,
        pos2(480.0, 380.0),
        pos2(520.0, 400.0),
        Modifiers::NONE,
        3,
    );
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let p = positions(app);
        check(
            "the transform frame moves only the selected nodes",
            p.len() == 4
                && near(p[0], [240.0, 320.0])
                && near(p[1], [480.0, 340.0])
                && near(p[2], [560.0, 460.0])
                && near(p[3], [320.0, 440.0]),
            format!("{p:?}"),
        );
        app.undo();
    }));
    frame(s);
    drag(
        s,
        pos2(521.0, 441.0),
        pos2(561.0, 501.0),
        Modifiers::NONE,
        3,
    );
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let p = positions(app);
        check(
            "the transform frame scales only the selected nodes",
            p.len() == 4
                && near(p[1], [440.0, 320.0])
                && near(p[2], [560.0, 500.0])
                && near(p[3], [320.0, 440.0]),
            format!("{p:?}"),
        );
        app.undo();
    }));
    frame(s);
    drag(
        s,
        pos2(620.0, 380.0),
        pos2(480.0, 520.0),
        Modifiers::NONE,
        4,
    );
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let p = positions(app);
        check(
            "the transform frame rotates the group around its center",
            p.len() == 4
                && near(p[1], [540.0, 340.0])
                && near(p[2], [420.0, 420.0])
                && near(p[3], [320.0, 440.0]),
            format!("{p:?}"),
        );
        app.pen.edit_mode = PathEditMode::Edit;
        if let Some(l) = layer_named(app.doc.editor.document(), "pen review folder") {
            let layer = l.id;
            app.apply(Command::DeleteLayer { layer });
        }
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
}

/// Move and scale editable objects using the move tool, frame handles and width control.
pub(super) fn vector_layer_transform_steps(s: &mut Vec<Step>) {
    fn mode(s: &mut Vec<Step>, index: usize) {
        let id = egui::Id::unique(("tf-kind", index));
        s.push(Step::RevealToolOption(id));
        s.push(Step::Wait);
        s.push(Step::UiNamedId("vector transform mode", id));
        s.push(Step::Wait);
    }
    const NONE: Modifiers = Modifiers::NONE;
    fn path(app: &App) -> Option<sumi_core::linework::PenPathInfo> {
        app.pen_layer()?.paths().into_iter().next()
    }
    s.push(Step::Do(|app| {
        stash("vector-transform-tab", app.active as f32);
        stash("vector-transform-scroll", *app.selftest_tool_scroll().0);
        stash(
            "vector-transform-width",
            u8::from(app.tool_gestures.keep_line_width) as f32,
        );
        stash(
            "vector-transform-cut",
            u8::from(app.tool_gestures.cut_plain) as f32,
        );
        stash(
            "vector-transform-pick",
            u8::from(app.tool_gestures.pick_plain) as f32,
        );
        app.new_document(240, 200, false);
        app.tool_gestures.keep_line_width = false;
        app.tool_gestures.cut_plain = true;
        app.tool_gestures.pick_plain = false;
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddShapeLayer {
            name: None,
            above: None,
            parent: None,
        }) {
            app.set_active(layer, false);
            app.apply(Command::AddFigure {
                layer,
                kind: Default::default(),
                rect: [40., 40., 80., 80.],
                color: Color::BLACK,
                symmetry: None,
            });
        }
        app.set_canvas_tool(CanvasTool::Move);
        app.request_fit();
    }));
    s.extend((0..3).map(|_| Step::Wait));
    drag(s, pos2(60., 60.), pos2(100., 76.), NONE, 4);
    s.push(Step::Do(|app| {
        let b = path(app).and_then(|p| p.bounds);
        check(
            "shape move changes editable path coordinates",
            b == Some([80., 56., 120., 96.]),
            format!("{b:?}"),
        );
    }));
    keys(s, Key::T, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "Ctrl+T frames editable shapes",
            app.doc.transform.is_some(),
            &app.status,
        );
    }));
    mode(s, 1);
    drag(s, pos2(122., 98.), pos2(166., 142.), NONE, 4);
    s.push(Step::Do(|app| {
        check(
            "scale mode previews editable shapes before commit",
            app.doc
                .transform
                .as_ref()
                .is_some_and(|t| t.kind() == crate::xform::XformKind::Scale)
                && app
                    .doc
                    .transform
                    .as_ref()
                    .and_then(|t| t.preview.as_ref())
                    .is_some()
                && path(app).and_then(|p| p.bounds) == Some([80., 56., 120., 96.]),
            &app.status,
        );
    }));
    mode(s, 3);
    drag(s, pos2(166., 142.), pos2(78., 142.), NONE, 4);
    s.push(Step::Do(|app| {
        check(
            "rotation mode rotates a corner of the scaled frame",
            app.doc.transform.as_ref().is_some_and(|t| {
                t.kind() == crate::xform::XformKind::Rotate
                    && t.matrix()[0].abs() < 0.05
                    && (t.matrix()[3] - 2.).abs() < 0.1
            }),
            &app.status,
        );
    }));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let bounds = path(app).and_then(|p| p.bounds);
        check(
            "frame scales the filled path",
            bounds.is_some_and(|b| (b[2] - 162.).abs() < 1.),
            format!("{bounds:?}"),
        );
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        }) {
            use sumi_core::linework::{PenNode, PenStyle};
            app.set_active(layer, false);
            app.apply(Command::PenPath {
                layer,
                symmetry: None,
                curve: Default::default(),
                closed: false,
                style: PenStyle {
                    size: 4.,
                    ..Default::default()
                },
                nodes: vec![PenNode::at(50., 50.), PenNode::at(90., 90.)],
            });
        }
    }));
    keys(s, Key::T, Modifiers::COMMAND);
    drag(s, pos2(94., 94.), pos2(142., 142.), NONE, 4);
    s.push(Step::RevealToolOption(egui::Id::unique("tf-keepw")));
    s.push(Step::Wait);
    s.push(Step::Context(|_, ctx| {
        let button = ctx.read_response(egui::Id::unique("tf-keepw"));
        check(
            "ink width checkbox is visible and clickable",
            button
                .as_ref()
                .is_some_and(|b| b.enabled() && b.interact_rect.contains(b.rect.center())),
            format!("{:?}", button.map(|b| (b.rect, b.interact_rect))),
        );
    }));
    s.push(Step::UiClick("tf-keepw"));
    s.push(Step::Do(|app| {
        check(
            "the width checkbox updates the active transform before Enter",
            app.doc.transform.is_some() && app.tool_gestures.keep_line_width,
            &app.status,
        );
    }));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let line = path(app);
        check(
            "toggling keep width during scaling preserves editable ink width",
            app.tool_gestures.keep_line_width
                && line.as_ref().is_some_and(|p| {
                    p.size == Some(4.) && p.nodes.get(1).is_some_and(|n| (n.x - 134.).abs() < 1.)
                }),
            format!("{:?}", line.map(|p| (p.size, p.bounds))),
        );
        *app.selftest_tool_scroll().0 = stashed("vector-transform-scroll");
        app.tool_gestures.keep_line_width = stashed("vector-transform-width") != 0.;
        app.tool_gestures.cut_plain = stashed("vector-transform-cut") != 0.;
        app.tool_gestures.pick_plain = stashed("vector-transform-pick") != 0.;
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("vector-transform-tab") as usize);
    }));
}
