use super::*;

#[cfg_attr(
    not(windows),
    allow(
        unused_variables,
        clippy::ptr_arg,
        reason = "the AI connection is Windows-only"
    )
)]
pub(super) fn mcp_attach(s: &mut Vec<Step>) {
    #[cfg(windows)]
    {
        s.push(Step::Context(|app, ctx| {
            check("MCP defaults to disabled", !crate::ui::config::UiConfig::default().mcp_enabled, "opt-in");
            app.new_document(96, 96, false);
            stash("mcp-initial-tabs", (app.doc_count() - 1) as f32);
            app.set_mcp_enabled(true, ctx);
            check("MCP enabled in window", app.ui_cfg.mcp_enabled, &app.status);
            app.ui_cfg.save(&crate::ui::config::UiConfig::path()).unwrap();
            check("MCP enabled setting persists", crate::ui::config::UiConfig::load(&crate::ui::config::UiConfig::path()).mcp_enabled, "isolated ui.json");
            let namespace = app.mcp_namespace();
            *MCP_TEST.lock().unwrap() = Some((std::time::Instant::now(), std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
                rt.block_on(async {
                    use rmcp::{ServiceExt, model::CallToolRequestParams};
                    let pipe = sumi_mcp::attach::connect(namespace.as_deref()).map_err(|e| e.to_string())?;
                    let (stdio, relay) = tokio::io::duplex(64 * 1024);
                    let task = tokio::spawn(sumi_mcp::attach::relay(relay, pipe));
                    let client = ().serve(stdio).await.map_err(|e| e.to_string())?;
                    let info = client.call_tool(CallToolRequestParams::new("document_info")).await.map_err(|e| e.to_string())?;
                    let v: serde_json::Value = serde_json::from_str(&info.content[0].as_text().unwrap().text).map_err(|e| e.to_string())?;
                    if v["width"] != 96 { return Err(format!("wrong active document: {v}")); }
                    let result = client.call_tool(CallToolRequestParams::new("draw_stroke").with_arguments(serde_json::json!({
                        "layer": v["layers"][0]["id"], "brush": {"size": 12, "color": "#ff0000"},
                        "points": [{"x":15,"y":32}, {"x":75,"y":32}], "preview": "auto"
                    }).as_object().unwrap().clone())).await.map_err(|e| e.to_string())?;
                    if result.is_error == Some(true) { return Err(format!("{result:?}")); }
                    client.cancel().await.map_err(|e| e.to_string())?;
                    task.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
                    Ok(())
                })
            })));
        }));
        s.push(Step::McpWait);
        s.push(Step::Screenshot("mcp-window.png"));
        s.push(Step::Context(|app, ctx| {
            let painted = app
                .doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(40, 32)[3]
                > 0.5;
            check(
                "MCP stroke changes window canvas",
                painted,
                "red stroke at (40,32)",
            );
            check(
                "MCP stroke has window undo step",
                app.doc.editor.can_undo(),
                format!("{:?}", app.doc.editor.undo_label()),
            );
            app.undo();
            check(
                "window undo removes MCP stroke",
                app.doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .unwrap()
                    .pixel(40, 32)[3]
                    == 0.0,
                "shared history",
            );
            app.redo();
            check(
                "window redo restores MCP stroke",
                app.doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .unwrap()
                    .pixel(40, 32)[3]
                    > 0.5,
                "shared history",
            );
            if let Some(dir) = app.session_dir() {
                let replay = sumi_format::history::replay(&dir, sumi_format::history::Replay::Full);
                check(
                    "MCP edits replay from recovery journal",
                    replay.as_ref().is_ok_and(|ed| {
                        ed.document()
                            .layer(app.doc.active_layer)
                            .unwrap()
                            .pixel(40, 32)[3]
                            > 0.5
                    }),
                    format!("{}", replay.is_ok()),
                );
            }
            stash("mcp-original-tab", app.active as f32);
            stash("mcp-tab-count", app.doc_count() as f32);
            let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
            let original = dir.join("mcp-original.sai2");
            let saved = dir.join("mcp-new.sai2");
            let png = dir.join("mcp-export.png");
            launch_mcp_calls(
                app,
                vec![
                    ("save_file", serde_json::json!({"path": original})),
                    ("new_document", serde_json::json!({"width":48,"height":40})),
                    ("save_file", serde_json::json!({"path": saved})),
                    ("open_file", serde_json::json!({"path": original})),
                    ("export_png", serde_json::json!({"path": png})),
                    (
                        "export_jpeg",
                        serde_json::json!({"path":dir.join("mcp-export.JPEG")}),
                    ),
                ],
            );
            ctx.request_repaint();
        }));
        s.push(Step::McpWait);
        s.push(Step::Context(|app, ctx| {
            check(
                "MCP new/open each create a tab",
                app.doc_count() == stashed("mcp-tab-count") as usize + 2,
                app.doc_count(),
            );
            let original = stashed("mcp-original-tab") as usize;
            let (doc, _) = app.document_render_source(original);
            check(
                "MCP new/open preserve original tab",
                doc.layers[0].pixel(40, 32)[3] > 0.5,
                doc.width,
            );
            check(
                "MCP open activates loaded document",
                app.doc.editor.document().width == 96,
                app.doc.editor.document().width,
            );
            check(
                "a file the user has open stays that tab's own",
                app.doc.file.is_none()
                    && app.doc_name() == "mcp-original"
                    && !app.modified()
                    && !app.view_info(original).1,
                format!("{:?}", app.doc.file),
            );
            let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
            let saved = sumi_format::load(&dir.join("mcp-new.sai2"));
            check(
                "MCP save targets newly active tab",
                saved.is_ok_and(|l| l.doc.width == 48 && l.doc.height == 40),
                "48x40",
            );
            let png = std::fs::read(dir.join("mcp-export.png")).unwrap_or_default();
            check(
                "MCP export targets opened tab",
                io::decode_image(&png).is_ok_and(|(w, h, _)| w == 96 && h == 96),
                "96x96",
            );
            app.switch_doc(original);
            launch_mcp_calls(
                app,
                vec![(
                    "clear_layer",
                    serde_json::json!({"layer":app.doc.active_layer}),
                )],
            );
            ctx.request_repaint();
        }));
        s.push(Step::McpWait);
        s.push(Step::Context(|app, _| {
            check(
                "MCP follows user tab switch",
                app.doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .unwrap()
                    .pixel(40, 32)[3]
                    == 0.0,
                "original tab cleared",
            );
            let (opened, _) = app.document_render_source(app.doc_count() - 1);
            check(
                "MCP leaves inactive tab unchanged",
                opened.layers[0].pixel(40, 32)[3] > 0.5,
                "opened tab retains stroke",
            );
        }));
        mcp_exchange_file_checks(s);
        mcp_beside_the_user_checks(s);
        mcp_window_checks(s);
        mcp_partial_redraw_checks(s);
        mcp_live_checks(s);
        mcp_multi_client_checks(s);
        s.push(Step::Context(|app, ctx| {
            app.set_mcp_enabled(false, ctx);
            app.ui_cfg
                .save(&crate::ui::config::UiConfig::path())
                .unwrap();
            check(
                "MCP disabled setting persists",
                !crate::ui::config::UiConfig::load(&crate::ui::config::UiConfig::path())
                    .mcp_enabled,
                "isolated ui.json",
            );
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let _enter = rt.enter();
            check(
                "MCP endpoint gone after disable",
                sumi_mcp::attach::connect(app.mcp_namespace().as_deref()).is_err(),
                "real named pipe closed",
            );
            while app.doc_count() > stashed("mcp-initial-tabs") as usize {
                app.run_pending(crate::app::Pending::CloseDoc);
            }
        }));
    }
}

/// A-07: a Photoshop file an AI client wrote or opened is not the document's
/// own file. 保存 would write native bytes into it, and an export would make
/// unsaved work look saved.
#[cfg(windows)]
fn mcp_exchange_file_checks(s: &mut Vec<Step>) {
    fn psd() -> PathBuf {
        PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("mcp-exchange.psd")
    }
    s.push(Step::Context(|app, ctx| {
        app.new_document(40, 40, false);
        app.apply(sumi_core::command::Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        });
        launch_mcp_calls(app, vec![("save_file", serde_json::json!({"path": psd()}))]);
        ctx.request_repaint();
    }));
    s.push(Step::McpWait);
    s.push(Step::Context(|app, ctx| {
        check(
            "MCP Photoshop export leaves the work unsaved",
            psd().is_file() && app.doc.file.is_none() && app.modified(),
            format!("{:?}", app.doc.file),
        );
        launch_mcp_calls(app, vec![("open_file", serde_json::json!({"path": psd()}))]);
        ctx.request_repaint();
    }));
    s.push(Step::McpWait);
    s.push(Step::Context(|app, _| {
        check(
            "MCP opened Photoshop file is only a source",
            app.doc.file.is_none()
                && !app.modified()
                && app.doc.doc_title.as_deref() == Some("mcp-exchange"),
            format!("{:?} {:?}", app.doc.file, app.doc.doc_title),
        );
        let before = std::fs::read(psd()).unwrap_or_default();
        check(
            "native save refuses a Photoshop name",
            !app.save_to(psd()) && std::fs::read(psd()).is_ok_and(|now| now == before),
            &app.status,
        );
        for _ in 0..2 {
            app.run_pending(crate::app::Pending::CloseDoc);
        }
    }));
}

/// A call must not take the picture away under the user's hands, nor move
/// them to another layer than the nearest one left.
#[cfg(windows)]
fn mcp_beside_the_user_checks(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        app.new_document(120, 80, false);
        app.set_canvas_tool(CanvasTool::Text);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.begin_text(pos2(20., 40.), Modifiers::NONE)
    }));
    s.push(Step::Wait);
    s.push(Step::Events(vec![Event::Text("ab".into())]));
    s.push(Step::Context(|app, ctx| {
        launch_checked_calls(
            app,
            vec![(
                "document_info",
                serde_json::json!({}),
                Expected::Error("the user is drawing"),
            )],
        );
        ctx.request_repaint();
    }));
    s.push(Step::McpWait);
    s.push(Step::Context(|app, ctx| {
        check(
            "an AI call does not end the text being typed",
            app.text_edit
                .as_ref()
                .is_some_and(|e| e.plain_text() == "ab"),
            app.text_edit.is_some(),
        );
        app.finish_text(false);
        app.set_brush_tool(ToolKind::Pencil);
        let bottom = app.doc.active_layer;
        app.new_layer();
        let middle = app.doc.active_layer;
        app.new_layer();
        app.set_active(middle, false);
        stash("beside-bottom", bottom as f32);
        launch_mcp_calls(
            app,
            vec![("delete_layer", serde_json::json!({"layer": middle}))],
        );
        ctx.request_repaint();
    }));
    s.push(Step::McpWait);
    s.push(Step::Do(|app| {
        check(
            "after the AI deletes the user's layer the one below is active",
            app.doc.active_layer as f32 == stashed("beside-bottom")
                && app.doc.editor.document().layers.len() == 2,
            app.doc.active_layer,
        );
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
}

/// Set once the selftest saw both clients connected; the clients wait for it.
#[cfg(windows)]
static MULTI_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
fn mcp_multi_client_checks(s: &mut Vec<Step>) {
    use std::sync::atomic::Ordering;
    s.push(Step::Context(|app, ctx| {
        let namespace = app.mcp_namespace();
        // An empty layer of the user's, so leftovers show and undo stops at it.
        let Some(sumi_core::command::Outcome::LayerAdded { layer: id }) =
            app.apply(sumi_core::command::Command::AddLayer {
                name: Some("multi-client".into()),
                above: None,
                parent: None,
            })
        else {
            check("multi-client layer added", false, &app.status);
            return;
        };
        app.set_active(id, false);
        stash("multi-layer", id as f32);
        let layer = serde_json::json!(id);
        MULTI_SEEN.store(false, Ordering::Release);
        *MCP_TEST.lock().unwrap() = Some((
            std::time::Instant::now(),
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                rt.block_on(async {
                    use rmcp::{ServiceExt, model::CallToolRequestParams};
                    let ns = namespace.as_deref();
                    let pipe = sumi_mcp::attach::connect_waiting(ns)
                        .await
                        .map_err(|e| e.to_string())?;
                    let a = ().serve(pipe).await.map_err(|e| e.to_string())?;
                    let pipe = sumi_mcp::attach::connect_waiting(ns)
                        .await
                        .map_err(|e| e.to_string())?;
                    let b = ().serve(pipe).await.map_err(|e| e.to_string())?;
                    let started = std::time::Instant::now();
                    while !MULTI_SEEN.load(Ordering::Acquire) {
                        if started.elapsed().as_secs() > 10 {
                            return Err("window never saw two clients".to_string());
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    let call = |name: &'static str, args: serde_json::Value| {
                        CallToolRequestParams::new(name)
                            .with_arguments(args.as_object().unwrap().clone())
                    };
                    let text = |r: &rmcp::model::CallToolResult| {
                        r.content
                            .first()
                            .and_then(|b| b.as_text())
                            .map(|t| t.text.clone())
                            .unwrap_or_default()
                    };
                    for (client, y, color) in [(&a, 20, "#ff0000"), (&b, 44, "#0000ff")] {
                        let r = client
                            .call_tool(call(
                                "draw_stroke",
                                serde_json::json!({
                                    "layer": layer, "brush": {"size": 8, "color": color},
                                    "points": [{"x": 10, "y": y}, {"x": 80, "y": y}]
                                }),
                            ))
                            .await
                            .map_err(|e| e.to_string())?;
                        if r.is_error == Some(true) {
                            return Err(format!("draw_stroke: {}", text(&r)));
                        }
                    }
                    let r = a
                        .call_tool(call("undo", serde_json::json!({})))
                        .await
                        .map_err(|e| e.to_string())?;
                    if r.is_error != Some(true) || !text(&r).contains("another connected AI client")
                    {
                        return Err(format!("A undid B's stroke: {}", text(&r)));
                    }
                    // Simultaneous calls wait their turn instead of failing.
                    let (ra, rb) = tokio::join!(
                        a.call_tool(call("document_info", serde_json::json!({}))),
                        b.call_tool(call("document_info", serde_json::json!({})))
                    );
                    for r in [ra, rb] {
                        let r = r.map_err(|e| e.to_string())?;
                        if r.is_error == Some(true) {
                            return Err(format!("queued call: {}", text(&r)));
                        }
                    }
                    for (client, who) in [(&b, "B"), (&a, "A")] {
                        let r = client
                            .call_tool(call("undo", serde_json::json!({})))
                            .await
                            .map_err(|e| e.to_string())?;
                        if r.is_error == Some(true) {
                            return Err(format!("{who} undo: {}", text(&r)));
                        }
                    }
                    a.cancel().await.map_err(|e| e.to_string())?;
                    b.cancel().await.map_err(|e| e.to_string())?;
                    Ok(())
                })
            }),
        ));
        // The pipe thread lists clients without the UI thread.
        let started = std::time::Instant::now();
        while app.mcp_clients_connected() < 2 && started.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let status = app.mcp_status();
        check(
            "two AI clients connect to one window at once",
            app.mcp_clients_connected() == 2 && status.contains('2'),
            &status,
        );
        MULTI_SEEN.store(true, Ordering::Release);
        ctx.request_repaint();
    }));
    s.push(Step::McpWait);
    s.push(Step::Context(|app, _| {
        let id = stashed("multi-layer") as sumi_core::LayerId;
        let empty = app
            .doc
            .editor
            .document()
            .layer(id)
            .map(|l| (l.pixel(40, 20)[3], l.pixel(40, 44)[3]))
            .ok();
        check(
            "both AI clients' strokes undone, user's layer kept",
            empty == Some((0.0, 0.0)),
            format!("{empty:?}"),
        );
        app.undo();
        check(
            "user's layer is the next undo step",
            app.doc.editor.document().layer(id).is_err(),
            "multi-client layer removed",
        );
    }));
}

#[cfg(windows)]
fn mcp_window_checks(s: &mut Vec<Step>) {
    use Expected::{Error, Field, Success};
    use serde_json::json;
    s.push(Step::Do(|app| {
        app.new_document(64, 64, false);
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color([32, 64, 96]);
        stash(
            "mcp-pad-visible",
            u8::from(app.ui_cfg.show_scratchpad) as f32,
        );
        stash("mcp-wheel-visible", u8::from(app.ui_cfg.show_wheel) as f32);
        app.ui_cfg.show_wheel = false;
        app.ui_cfg.show_scratchpad = true;
        app.scratch_pad.clear();
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let stroke = |y| json!({"brush":{"base":"window","tool":"binary","size":8,"color":"#de670a"},
            "points":[{"x":4,"y":y},{"x":40,"y":y}]});
        launch_checked_calls(app, vec![
            ("window_state", json!({}), Field("/current_tool/brush/size", json!(app.brush().size))),
            ("draw_stroke", json!({"layer":app.doc.active_layer,"brush":{"base":"window"},"points":[{"x":6,"y":15},{"x":50,"y":15}]}), Success),
            ("scratch_paint", json!({"strokes":[stroke(8),stroke(18)]}), Field("/pad",json!(app.scratch_pad.size()))),
            ("scratch_paint", json!({"clear":true}), Error("only paint")),
            ("scratch_pick",json!({"points":[[20,8],[20,18]]}),Field("/colors",json!(["#de670a","#de670a"]))),
        ]);
    }));
    s.push(Step::McpWait);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let mut manual =
            sumi_core::Editor::new(Document::new(doc.width, doc.height, doc.background).unwrap());
        let mut brush = app.brush().clone();
        brush.color = Color([32, 64, 96]);
        manual
            .apply(Command::Stroke {
                layer: manual.document().layers[0].id,
                brush,
                points: sumi_mcp::points(&[(6., 15.), (50., 15.)]),
                target: Target::Pixels,
                symmetry: None,
            })
            .unwrap();
        check(
            "window brush matches manual parameters pixel for pixel",
            doc.render_rgba8() == manual.document().render_rgba8(),
            "same points and UI brush",
        );
        check(
            "AI painted both scratch strokes; refused clear preserved them",
            [8., 18.]
                .iter()
                .all(|&y| app.scratch_pad.pick(pos2(20., y)) == Some(Color([222, 103, 10]))),
            "current page",
        );
        check(
            "scratch paint retains foreground",
            app.color == Color([32, 64, 96]),
            app.color,
        );
    }));
    // the pad's own undo button (Ctrl+Z stays the canvas's, as without AI)
    s.push(Step::UiClick("sumi-pad-undo"));
    s.push(Step::Do(|app| {
        check("one pad undo removes both AI strokes",
            [8.,18.].iter().all(|&y|app.scratch_pad.pick(pos2(20.,y))==Some(Color::WHITE)) && app.doc.editor.can_undo(), "local history");
        let path = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("mcp-reference.png");
        let write_image = |rgba: [u8;4]| std::fs::write(&path, io::encode_png(&rgba.repeat(16),4,4).unwrap()).unwrap();
        write_image([26,43,60,255]);
        app.open_reference_image(&path).unwrap();
        write_image([79,80,97,255]); // same path, two distinguishable decoded images
        launch_checked_calls(app, vec![
            ("set_window_colors", json!({"background":"#123456"}), Success),
            ("draw_stroke", json!({"layer":app.doc.active_layer,"brush":{"base":"window","color":"#109bc2"},"points":[{"x":8,"y":30},{"x":52,"y":30}]}), Success),
            ("set_window_swatches",json!({"cells":[{"index":2,"color":"#975310"}]}), Success),
            ("set_reference",json!({"path":path}), Success),
            ("pick_color",json!({"reference":true,"x":1,"y":1}), Field("/color",json!("#4f5061"))),
        ]);
    }));
    s.push(Step::McpWait);
    s.push(Step::Do(|app| {
        check(
            "AI canvas ink sets foreground",
            app.color == Color([16, 155, 194]),
            app.color,
        );
        check(
            "AI sets background",
            app.bg_color == Color([18, 52, 86]),
            app.bg_color,
        );
        let set = &app.ui_cfg.swatch_sets[app.ui_cfg.active_swatch_set];
        check(
            "AI updates active swatch page",
            set.cells.get(2) == Some(&Some([151, 83, 16])),
            "cell 2",
        );
        let saved = crate::ui::config::UiConfig::load(&crate::ui::config::UiConfig::path());
        check(
            "AI swatch persists in window settings",
            saved.swatch_sets[saved.active_swatch_set].cells.get(2) == Some(&Some([151, 83, 16])),
            "self-test ui.json",
        );
        check(
            "AI opens a second reference window",
            app.reference_images.len() == 2,
            app.reference_images.len(),
        );
        launch_checked_calls(
            app,
            vec![
                ("set_reference", json!({"clear":true}), Success),
                (
                    "window_state",
                    json!({}),
                    Field(
                        "/references",
                        json!([{"id":0,"index":0,"filename":"mcp-reference.png","width":4,"height":4}]),
                    ),
                ),
                ("set_reference", json!({"window":0}), Success),
                (
                    "pick_color",
                    json!({"reference":true,"x":1,"y":1}),
                    Field("/color", json!("#1a2b3c")),
                ),
                ("set_reference", json!({"clear":true}), Success),
                (
                    "set_window_swatches",
                    json!({"cells":[{"index":2,"color":null}]}),
                    Success,
                ),
            ],
        );
    }));
    s.push(Step::McpWait);
    s.push(Step::Do(|app| {
        check(
            "adopting and clearing keep user's reference",
            app.reference_images.len() == 1,
            app.reference_images.len(),
        );
        app.reference_images.clear();
        app.remember_reference_images();
        app.ui_cfg.show_scratchpad = stashed("mcp-pad-visible") != 0.;
        app.ui_cfg.show_wheel = stashed("mcp-wheel-visible") != 0.;
    }));
}

#[cfg(windows)]
/// An AI call composites only the tiles it changed on the CPU canvas.
fn mcp_partial_redraw_checks(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        app.ui_cfg.rendering = crate::ui::config::Rendering::Cpu;
        app.new_document(1024, 1024, false);
        let layer = app.doc.active_layer;
        app.apply(Command::Fill {
            layer,
            color: Color([90, 120, 150]),
            opacity: 1.,
            target: Target::Pixels,
        });
    }));
    s.push(Step::Wait);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        stash("mcp-uploads", app.canvas_tiles().uploads as f32);
        launch_checked_calls(
            app,
            vec![(
                "draw_stroke",
                serde_json::json!({"layer":app.doc.active_layer,"brush":{"size":10,"color":"#202020"},
                    "points":[{"x":900,"y":900},{"x":1000,"y":1000}]}),
                Expected::Success,
            )],
        );
    }));
    s.push(Step::McpWait);
    s.push(Step::Wait);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let uploads = app.canvas_tiles().uploads as f32 - stashed("mcp-uploads");
        let tiles = app.canvas_tiles().pixels.len();
        check(
            "AI stroke recomposites only its tiles on the CPU canvas",
            tiles == 16 && (1.0..=4.0).contains(&uploads),
            format!("{uploads} of {tiles} tiles composited again"),
        );
        app.selftest_shown_pixels_match("AI stroke on the CPU canvas");
    }));
}

#[cfg(windows)]
pub(super) fn mcp_live_checks(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        app.new_document(512, 512, false);
        app.apply(Command::AddLayer {
            name: Some("user base".into()),
            above: None,
            parent: None,
        });
        stash("mcp-live-tab", app.active as f32);
        stash("mcp-snapshots", app.mcp.snapshots as f32);
        let namespace = app.mcp_namespace();
        let layer = app.doc.active_layer;
        *MCP_TEST.lock().unwrap() = Some((
            std::time::Instant::now(),
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                rt.block_on(async {
                    use rmcp::{ServiceExt, model::CallToolRequestParams};
                    let pipe = sumi_mcp::attach::connect(namespace.as_deref())
                        .map_err(|e| e.to_string())?;
                    let client = ().serve(pipe).await.map_err(|e| e.to_string())?;
                    // Many more than can be painted before the script has
                    // pressed Escape: 300 took two seconds on a fast day, and
                    // then there was nothing left to stop.
                    const STROKES: u64 = 3000;
                    let commands: Vec<_> = (0..STROKES)
                        .map(|i| {
                            serde_json::json!({
                                "op":"stroke", "layer":layer,
                                "brush":{"size":100,"color":"#e04020"},
                                "points":[{"x":30,"y":30+i%450},{"x":480,"y":30+i%450}]
                            })
                        })
                        .collect();
                    let result = client
                        .call_tool(
                            CallToolRequestParams::new("apply_commands").with_arguments(
                                serde_json::json!({"commands":commands,"on_error":"rollback"})
                                    .as_object()
                                    .unwrap()
                                    .clone(),
                            ),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    let body: serde_json::Value =
                        serde_json::from_str(&result.content[0].as_text().unwrap().text)
                            .map_err(|e| e.to_string())?;
                    let applied = body["applied"].as_u64().unwrap_or(0);
                    if !(3..STROKES).contains(&applied)
                        || body["rolled_back"] != false
                        || !body["stopped"]
                            .as_str()
                            .unwrap_or("")
                            .contains("stopped by the user")
                    {
                        return Err(format!("expected kept partial batch: {body}"));
                    }
                    stash("mcp-applied", applied as f32);
                    let paused = client
                        .call_tool(CallToolRequestParams::new("document_info"))
                        .await
                        .map_err(|e| e.to_string())?;
                    if paused.is_error != Some(true)
                        || !paused.content[0]
                            .as_text()
                            .unwrap()
                            .text
                            .contains("the user paused the AI")
                    {
                        return Err(format!("call was accepted while paused: {paused:?}"));
                    }
                    client.cancel().await.map_err(|e| e.to_string())?;
                    Ok(())
                })
            }),
        ));
        ctx.request_repaint();
    }));
    s.push(Step::McpLive);
    s.push(Step::Pen(vec![
        PenEvent::Down(pos2(100.0, 100.0), 1.0),
        PenEvent::Move(pos2(150.0, 150.0), 1.0),
        PenEvent::Up(pos2(150.0, 150.0)),
    ]));
    s.push(Step::Context(|app, _| {
        check(
            "MCP canvas input cannot start a user stroke",
            app.mcp_running() && app.mcp_input_idle(),
            "input dispatched while AI paints",
        );
        // Absolute zoom is applied by canvas layout on the next frame.
        check(
            "MCP permits view changes",
            app.mcp_running() && app.view.zoom != stashed("mcp-zoom"),
            "zoom while worker is running",
        );
    }));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::McpWait);
    s.push(Step::Screenshot("mcp-live-stopped.png"));
    s.push(Step::Context(|app, _| {
        use sumi_core::command::Author;
        check(
            "MCP stop pauses and returns editor",
            app.mcp.paused && !app.mcp_running(),
            "user may take over",
        );
        check(
            "stopped batch reflects last kept ink",
            app.color == Color([224, 64, 32]),
            app.color,
        );
        let applied = stashed("mcp-applied") as usize;
        let painted = app.doc.editor.document().render_rgba8();
        let step = app.doc.editor.undo_step().unwrap();
        check(
            "MCP partial history author is AI",
            step.author == Author::Agent,
            format!("{step:?}"),
        );
        let end = app.doc.editor.state_id();
        app.undo();
        check(
            "window single undo retains rest of batch",
            app.doc.editor.state_id() != end
                && app
                    .doc
                    .editor
                    .undo_step()
                    .is_some_and(|s| s.batch == step.batch),
            applied,
        );
        check(
            "window undo status names AI",
            app.status.contains("AI"),
            &app.status,
        );
        app.redo();
        check(
            "window single redo restores partial result",
            app.doc.editor.document().render_rgba8() == painted,
            "exact pixels",
        );
        app.history_batch(false);
        check(
            "window batch undo stops at user history",
            app.doc
                .editor
                .undo_step()
                .is_some_and(|s| s.author == Author::User),
            "user base layer stays",
        );
        check(
            "window batch undo removes AI paint",
            app.doc
                .editor
                .document()
                .layers
                .iter()
                .all(|l| l.tiles.is_empty()),
            "all kept strokes undone",
        );
        app.history_batch(true);
        check(
            "window batch redo restores every kept command",
            app.doc.editor.document().render_rgba8() == painted,
            applied,
        );
        if let Some(dir) = app.session_dir() {
            let replay = sumi_format::history::replay(&dir, sumi_format::history::Replay::Full);
            check(
                "MCP journal restores author and batch tags",
                replay.is_ok_and(|ed| {
                    ed.document().render_rgba8() == painted
                        && ed
                            .undo_step()
                            .is_some_and(|s| s.author == Author::Agent && s.batch == step.batch)
                }),
                "replayed live journal",
            );
        }
    }));
    s.push(Step::Keys(vec![(Key::Z, Modifiers::CTRL | Modifiers::ALT)]));
    s.push(Step::Do(|app| {
        check(
            "batch undo default shortcut",
            app.doc
                .editor
                .undo_step()
                .is_some_and(|s| s.author == sumi_core::command::Author::User),
            "Ctrl+Alt+Z",
        );
    }));
    s.push(Step::Keys(vec![(Key::Y, Modifiers::CTRL | Modifiers::ALT)]));
    s.push(Step::Do(|app| {
        use sumi_core::command::Author;
        check(
            "batch redo default shortcut",
            app.doc
                .editor
                .undo_step()
                .is_some_and(|s| s.author == Author::Agent),
            "Ctrl+Alt+Y",
        );
        check(
            "paused user can edit",
            app.apply(Command::AddLayer {
                name: Some("takeover".into()),
                above: None,
                parent: None,
            })
            .is_some(),
            "new user step",
        );
        check(
            "takeover history belongs to user",
            app.doc
                .editor
                .undo_step()
                .is_some_and(|s| s.author == Author::User),
            "author reset when editor returns",
        );
    }));
    s.push(Step::UiClick("sumi-mcp-control"));
    s.push(Step::Context(|app, ctx| {
        check(
            "Continue button resumes connection",
            !app.mcp.paused,
            "real status bar input",
        );
        launch_mcp_calls(
            app,
            vec![
                ("document_info", serde_json::json!({})),
                ("add_layer", serde_json::json!({"name":"after-continue"})),
            ],
        );
        ctx.request_repaint();
    }));
    s.push(Step::McpWait);
    s.push(Step::Do(|app| {
        check(
            "MCP accepted after Continue",
            !app.mcp.paused
                && app
                    .doc
                    .editor
                    .undo_step()
                    .is_some_and(|s| s.author == sumi_core::command::Author::Agent),
            "same real pipe endpoint",
        );
    }));
}

#[cfg(windows)]
enum Expected {
    Success,
    Error(&'static str),
    Field(&'static str, serde_json::Value),
}

#[cfg(windows)]
pub(super) fn launch_mcp_calls(app: &App, calls: Vec<(&'static str, serde_json::Value)>) {
    launch_checked_calls(
        app,
        calls
            .into_iter()
            .map(|(n, a)| (n, a, Expected::Success))
            .collect(),
    );
}

#[cfg(windows)]
fn launch_checked_calls(app: &App, calls: Vec<(&'static str, serde_json::Value, Expected)>) {
    let namespace = app.mcp_namespace();
    *MCP_TEST.lock().unwrap() = Some((
        std::time::Instant::now(),
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(async {
                use rmcp::{ServiceExt, model::CallToolRequestParams};
                let pipe =
                    sumi_mcp::attach::connect(namespace.as_deref()).map_err(|e| e.to_string())?;
                let client = ().serve(pipe).await.map_err(|e| e.to_string())?;
                for (name, args, expected) in calls {
                    let result = client
                        .call_tool(
                            CallToolRequestParams::new(name)
                                .with_arguments(args.as_object().unwrap().clone()),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    let text = &result
                        .content
                        .first()
                        .and_then(|b| b.as_text())
                        .ok_or("missing tool text")?
                        .text;
                    match expected {
                        Expected::Error(message)
                            if result.is_error == Some(true) && text.contains(message) => {}
                        Expected::Error(message) => {
                            return Err(format!("{name}: expected {message:?}, got {text}"));
                        }
                        _ if result.is_error == Some(true) => {
                            return Err(format!("{name}: {text}"));
                        }
                        Expected::Field(field, value) => {
                            let body: serde_json::Value =
                                serde_json::from_str(text).map_err(|e| e.to_string())?;
                            if body.pointer(field) != Some(&value) {
                                return Err(format!(
                                    "{name}{field}: expected {value}, got {:?}",
                                    body.pointer(field)
                                ));
                            }
                        }
                        Expected::Success => {}
                    }
                }
                client.cancel().await.map_err(|e| e.to_string())?;
                Ok(())
            })
        }),
    ));
}
