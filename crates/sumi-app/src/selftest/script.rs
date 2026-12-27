use super::*;

pub(super) fn script() -> Vec<Step> {
    let mut s = vec![Step::Settle];
    s.extend((0..8).map(|_| Step::Wait));
    // `SUMI_SELFTEST_ONLY=overflow`: just the layout pass, for working on it
    if std::env::var_os("SUMI_SELFTEST_ONLY").is_some_and(|v| v == "overflow") {
        overflow::overflow(&mut s);
        s.push(Step::Finish);
        return s;
    }
    // `SUMI_SELFTEST_ONLY=showcase SUMI_SHOWCASE=<file>`: open the file and
    // take a window screenshot in Chinese and in English (README pictures)
    if std::env::var_os("SUMI_SELFTEST_ONLY").is_some_and(|v| v == "showcase") {
        showcase(&mut s);
        s.push(Step::Finish);
        return s;
    }
    // Check live layer compositing and release of cached previews in the
    // actual window, without running the unrelated import and layout steps.
    if std::env::var_os("SUMI_SELFTEST_ONLY").is_some_and(|v| v == "preview") {
        preview_cache(&mut s);
        s.push(Step::Finish);
        return s;
    }
    // Exercise the factory tools, pressure controls and recall through the
    // window, independently of the GPU and document stress tests.
    if std::env::var_os("SUMI_SELFTEST_ONLY").is_some_and(|v| v == "brushes") {
        basic_tool_defaults(&mut s);
        brush_input_controls(&mut s);
        brush_feel_controls(&mut s);
        s.push(Step::Do(App::selftest_factory_presets));
        tool_record(&mut s);
        s.push(Step::Finish);
        return s;
    }
    // Single sections by name, e.g. `SUMI_SELFTEST_ONLY=illustration,file_viewer`:
    // to look into one failing check without the half hour before it. Add a
    // section here when it is needed; each must be able to start from the
    // fresh window.
    if let Some(only) = std::env::var_os("SUMI_SELFTEST_ONLY") {
        type Section = (&'static str, fn(&mut Vec<Step>));
        const SECTIONS: &[Section] = &[
            ("illustration", illustration_tools),
            ("file_viewer", file_viewer::file_viewer),
            ("references", reference_images),
            ("mcp", mcp_attach),
            ("everyday", everyday::everyday),
            ("floating", floating_views),
            ("filters", review_transform_filter),
            ("blur", selection_and_blur_options),
        ];
        for name in only.to_string_lossy().split(',') {
            match SECTIONS.iter().find(|(n, _)| *n == name) {
                Some((_, section)) => section(&mut s),
                None => s.push(Step::Do(|_| {
                    check("SUMI_SELFTEST_ONLY names a section", false, "")
                })),
            }
        }
        s.push(Step::Finish);
        return s;
    }
    migrate::first_run(&mut s);
    basic_tool_defaults(&mut s);
    mcp_attach(&mut s);
    everyday::everyday(&mut s);
    gpu_compositing(&mut s);
    preview_cache(&mut s);
    auto_choice(&mut s);
    s.push(Step::Context(|app, ctx| {
        if std::env::var_os("SUMI_GPU_TIMING").is_some() {
            crate::display_bench::run(ctx, &mut app.gpu_display);
        }
    }));
    session_timing::session_timing(&mut s);
    reference_images(&mut s);
    floating_views(&mut s);
    scratchpad(&mut s);
    color_panel(&mut s);
    canvas_background_color(&mut s);
    scratch_books(&mut s);
    wintab(&mut s);
    brush_input_controls(&mut s);
    brush_feel_controls(&mut s);
    s.push(Step::Do(App::selftest_factory_presets));
    tool_record(&mut s);
    s.push(Step::Do(visibility_commands));
    s.push(Step::Do(|app| {
        app.run_pending(crate::app::Pending::CloseDoc);
        check(
            "closing last view leaves a canvas",
            app.doc_count() == 1 && !app.modified(),
            format!("{} canvases, modified {}", app.doc_count(), app.modified()),
        );
        let original = app.ui_cfg.clone();
        let mut config = original.clone();
        config.history_steps = 3;
        app.apply_settings(config);
        app.new_document(32, 32, false);
        for _ in 0..5 {
            app.apply(Command::AddLayer {
                parent: None,
                above: None,
                name: Some("test".into()),
            });
        }
        let mut undone = 0;
        while app.doc.editor.undo_label().is_some() {
            app.undo();
            undone += 1;
        }
        check(
            "settings history limit",
            app.doc.editor.history_limit == 3 && undone == 3,
            format!("limit={}, undone={undone}", app.doc.editor.history_limit),
        );
        let normal = sumi_core::BlendMode::Normal;
        let mut config = app.ui_cfg.clone();
        config.extra_blend_modes = false;
        app.apply_settings(config.clone());
        let basic = crate::layers::blend_mode_count(app.ui_cfg.extra_blend_modes, normal);
        config.extra_blend_modes = true;
        app.apply_settings(config);
        let extra = crate::layers::blend_mode_count(app.ui_cfg.extra_blend_modes, normal);
        check(
            "settings extra blend modes",
            basic == 26
                && extra == 34
                && crate::layers::blend_mode_count(false, sumi_core::BlendMode::ColorBurn) == 34,
            format!("{basic} / {extra}"),
        );
        let mut no_unsaved = app.ui_cfg.clone();
        no_unsaved.keep_unsaved_history = false;
        app.apply_settings(no_unsaved);
        app.new_document(32, 32, false);
        app.apply(Command::AddLayer {
            parent: None,
            above: None,
            name: None,
        });
        let dir = app.session_dir().unwrap();
        check(
            "settings unsaved recovery disabled",
            !dir.join("base.snap").exists()
                && std::fs::metadata(dir.join("journal.jsonl")).is_ok_and(|m| m.len() == 0),
            "no recovery snapshot or journal entries",
        );
        // A-10: the first save gives the canvas a file, and with it a record.
        app.new_document(24, 24, false);
        let recent = app.ui_cfg.recent.clone();
        let unrecorded = app.session_dir();
        let path = std::path::PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap())
            .join("first-save-recording.sai2");
        let saved = app.save_to(path);
        let saved_to = app.session_dir();
        app.apply(Command::AddLayer {
            parent: None,
            above: None,
            name: None,
        });
        check(
            "first save starts the recovery record",
            saved
                && saved_to.is_some()
                && saved_to != unrecorded
                && std::fs::read_to_string(saved_to.unwrap().join("journal.jsonl"))
                    .is_ok_and(|journal| journal.lines().count() == 2),
            &app.status,
        );
        app.ui_cfg.recent = recent;
        app.run_pending(crate::app::Pending::CloseDoc);
        app.apply_settings(original);
    }));
    s.push(Step::Do(|app| {
        stash("settings-old-limit", app.ui_cfg.history_steps as f32);
        app.open_settings();
        app.settings.as_mut().unwrap().config.history_steps = 17;
    }));
    keys(&mut s, Key::Escape, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "settings cancel discards draft",
            app.settings.is_none()
                && app.ui_cfg.history_steps == stashed("settings-old-limit") as usize,
            app.ui_cfg.history_steps,
        );
        app.open_settings();
        app.settings.as_mut().unwrap().config.history_steps = 17;
    }));
    keys(&mut s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        check(
            "settings OK applies draft",
            app.settings.is_none()
                && app.ui_cfg.history_steps == 17
                && app.doc.editor.history_limit == 17,
            app.doc.editor.history_limit,
        );
        let path =
            std::env::temp_dir().join(format!("sumi-settings-check-{}.json", std::process::id()));
        let saved = app.ui_cfg.save(&path).is_ok();
        check(
            "settings persist",
            saved && crate::ui::config::UiConfig::load(&path) == app.ui_cfg,
            "UiConfig round trip",
        );
        let _ = std::fs::remove_file(path);
        let mut config = app.ui_cfg.clone();
        config.history_steps = stashed("settings-old-limit") as usize;
        app.apply_settings(config);
        app.open_settings();
        app.settings.as_mut().unwrap().page = 2;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Screenshot("settings-history.png"));
    s.push(Step::Do(|app| app.settings.as_mut().unwrap().page = 4));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Screenshot("settings-preferences.png"));
    s.push(Step::Do(|app| app.settings.as_mut().unwrap().page = 3));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Screenshot("settings-rendering.png"));
    keys(&mut s, Key::Escape, Modifiers::NONE);
    newly_enabled_settings(&mut s);
    selection_and_blur_options(&mut s);
    s.push(Step::Context(|app, ctx| {
        file_viewer::native_picker(app);
        app.run_act(crate::app::Act::ExportJpeg, ctx)
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::UiDrag("jpeg-quality", 0.6, None));
    s.push(Step::UiDrag("jpeg-quality", 0.6, Some(true)));
    s.push(Step::UiDrag("jpeg-quality", 0.82, None));
    s.push(Step::UiDrag("jpeg-quality", 0.82, Some(false)));
    s.push(Step::UiClick("jpeg-original"));
    s.push(Step::Wait);
    s.push(Step::Context(|_, ctx| {
        check(
            "original preview is displayed",
            ctx.read_response(egui::Id::unique("jpeg-source-pixels"))
                .is_some(),
            "",
        )
    }));
    s.push(Step::UiClick("jpeg-compressed"));
    s.push(Step::Wait);
    s.push(Step::Context(|_, ctx| {
        check(
            "decoded JPEG preview is displayed",
            ctx.read_response(egui::Id::unique("jpeg-result-pixels"))
                .is_some(),
            "",
        )
    }));
    s.push(Step::UiClick("jpeg-horizontal"));
    s.push(Step::Wait);
    s.push(Step::UiClick("jpeg-vertical"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "JPEG dialog retains the dragged quality and selected chroma mode",
            app.jpeg_export.is_some_and(|(q, mode)| {
                (79..=85).contains(&q) && mode == sumi_format::Subsampling::Yuv420
            }),
            format!("{:?}", app.jpeg_export),
        );
    }));
    keys(&mut s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let path =
            PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("menu-export.jpg");
        let bytes = std::fs::read(path).unwrap_or_default();
        let doc = app.doc.editor.document();
        check(
            "JPEG export menu writes a decodable full-size JPEG",
            bytes.starts_with(&[0xff, 0xd8, 0xff])
                && io::decode_image(&bytes)
                    .is_ok_and(|(w, h, _)| (w, h) == (doc.width, doc.height)),
            bytes.len(),
        );
    }));
    s.push(Step::Do(file_viewer::restore_picker));
    review_transform_filter(&mut s);
    review_fringe_preview(&mut s);
    s.push(Step::Do(file_viewer::native_picker));
    bitmap_exports_and_layer_ids(&mut s);
    s.push(Step::Do(file_viewer::restore_picker));
    misc_menu_actions(&mut s);
    canvas_commands_with_text_and_grid(&mut s);
    feather_selection(&mut s);
    shrink_selection_border(&mut s);
    s.push(Step::Do(|app| app.new_document(1200, 800, false)));
    s.extend((0..4).map(|_| Step::Wait));

    // 1. Pen stroke: an S-curve, pressure rising then falling, several
    //    samples per frame like a real 200 Hz tablet.
    let n = 120;
    let curve: Vec<(Pos2, f32)> = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let p = pos2(
                150.0 + 900.0 * t,
                400.0 + 220.0 * (t * std::f32::consts::TAU).sin(),
            );
            (p, (t * std::f32::consts::PI).sin().max(0.02))
        })
        .collect();
    s.push(Step::Do(|app| {
        app.set_brush_tool(ToolKind::Pencil);
        let b = app.brush_mut();
        b.size = 40.0;
        b.min_size = 0.05;
        app.color = Color([30, 30, 40]);
    }));
    s.push(Step::Pen(vec![PenEvent::Down(curve[0].0, curve[0].1)]));
    for chunk in curve[1..].chunks(4) {
        s.push(Step::Pen(
            chunk.iter().map(|&(p, f)| PenEvent::Move(p, f)).collect(),
        ));
    }
    s.push(Step::Pen(vec![PenEvent::Up(curve[n].0)]));

    // 2. New layer above, red mouse stroke across (mouse = full pressure).
    s.push(Step::Do(|app| {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("red".into()),
            above: None,
            parent: None,
        }) {
            app.doc.active_layer = layer;
        }
        app.color = Color([210, 50, 50]);
        app.brush_mut().size = 18.0;
    }));
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(150.0, 150.0))]));
    for i in 1..=20 {
        s.push(Step::Mouse(vec![MouseEvent::Move(pos2(
            150.0 + 45.0 * i as f32,
            150.0 + 25.0 * i as f32,
        ))]));
    }
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(1050.0, 650.0))]));

    // 3. Eraser via the E key, cut through both lines on the red layer.
    s.push(Step::Keys(vec![(Key::E, Modifiers::NONE)]));
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(600.0, 80.0))]));
    for i in 1..=10 {
        s.push(Step::Mouse(vec![MouseEvent::Move(pos2(
            600.0,
            80.0 + 64.0 * i as f32,
        ))]));
    }
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(600.0, 720.0))]));

    // 4. Undo the eraser with Ctrl+Z, redo it with Ctrl+Y, undo again.
    s.push(Step::Keys(vec![(Key::Z, Modifiers::COMMAND)]));
    s.push(Step::Wait);
    s.push(Step::Keys(vec![(Key::Y, Modifiers::COMMAND)]));
    s.push(Step::Wait);
    s.push(Step::Keys(vec![(Key::Z, Modifiers::COMMAND)]));

    // 5. Mixing tools over existing paint. Watercolor (C) on the bottom
    //    layer, across the dark S-curve: it drags and blurs the ink.
    s.push(Step::Keys(vec![(Key::C, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        app.doc.active_layer = app.doc.editor.document().layers[0].id;
        app.color = Color([60, 120, 200]);
        app.brush_mut().size = 70.0;
    }));
    pen_line(&mut s, pos2(200.0, 470.0), pos2(1000.0, 330.0), 0.9, 40);
    //    Brush (V, as in SAI 2) with blending on the red layer, across the
    //    red line: it picks up the red and drags it along.
    s.push(Step::Keys(vec![(Key::V, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        if let Some(l) = app.doc.editor.document().layers.last() {
            app.doc.active_layer = l.id;
        }
        app.color = Color([240, 200, 40]);
        let b = app.brush_mut();
        b.size = 45.0;
        b.blending = 0.6;
        b.persistence = 0.8;
    }));
    pen_line(&mut s, pos2(380.0, 620.0), pos2(820.0, 160.0), 1.0, 40);
    s.push(Step::Keys(vec![(Key::N, Modifiers::NONE)]));

    // 7. Selection, move, transform, folders and masks through the window.
    selection_and_layers(&mut s);

    // everything drawn so far (strokes, undo/redo, layers, selections,
    // transforms, folders, masks) is in the journal: replaying it gives the
    // same document and history, as crash recovery would
    s.push(Step::Do(|app| journal_check(app, "drawing session")));
    s.push(Step::Context(|app, ctx| {
        use sumi_format::history::{Entry, Session};
        let dir = app.session_dir().unwrap();
        let root = dir.parent().unwrap();
        let doc = sumi_core::Document::new(16, 16, None).unwrap();
        let fixture = |root: &std::path::Path, file: Option<&std::path::Path>| {
            let mut session = Session::start(root, &doc, file).unwrap();
            session.wait();
            session.record(&Entry::ClearRedo).unwrap();
            session
        };
        let file = recovery_fixture_file(app);
        let window = fixture(root, Some(&file));
        let window_dir = window.dir().to_owned();
        window.close();
        // Give the closed fixture a known leap-day creation date for the picker.
        let metadata = window_dir.join("meta.json");
        let mut meta: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&metadata).unwrap()).unwrap();
        meta["created"] = serde_json::json!(1_709_164_800_000_u64);
        std::fs::write(metadata, serde_json::to_vec(&meta).unwrap()).unwrap();
        let mcp = fixture(&sumi_format::history::mcp_root(root), None);
        app.run_act(crate::app::Act::Recover, ctx);
        let dialog = app.recover.as_ref().unwrap();
        check(
            "recovery menu lists the ended window session and excludes live MCP",
            dialog.sessions.iter().any(|s| s.dir == window_dir)
                && dialog
                    .sessions
                    .iter()
                    .all(|s| s.dir != mcp.dir() && s.dir != dir),
            format!("{} window sessions", dialog.sessions.len()),
        );
        mcp.close();
    }));
    s.push(Step::Wait);
    s.push(Step::RecoveryFixtureRow);
    s.push(Step::UiClick("sumi-recover-protect"));
    s.push(Step::UiClick("sumi-recover-protect"));
    s.push(Step::Do(|app| {
        let dialog = app.recover.as_ref().unwrap();
        let info = &dialog.sessions[dialog.selected.unwrap()];
        check(
            "unprotecting the selected record returns it to normal retention",
            !info.protected && !info.dir.join("protected").exists(),
            info.dir.display(),
        );
    }));
    s.push(Step::UiClick("sumi-recover-protect"));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Context(|app, ctx| {
        app.run_act(crate::app::Act::Recover, ctx)
    }));
    s.push(Step::Wait);
    s.push(Step::RecoveryFixtureRow);
    s.push(Step::UiClick("sumi-recover-info"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let dialog = app.recover.as_ref().unwrap();
        let info = &dialog.sessions[dialog.selected.unwrap()];
        let details = dialog.details().unwrap_or_default();
        let file = recovery_fixture_file(app);
        // At midnight UTC the local date can still be the preceding day.
        let dates_match = if cfg!(windows) {
            (details.contains("创建日期：2024-02-28 ") || details.contains("创建日期：2024-02-29 "))
                && details.matches(" 本地时间").count() == 2
        } else {
            details.contains("创建日期：2024-02-29 00:00:00 UTC")
                && details.matches(" UTC").count() == 2
        };
        check(
            "recovery details show both dates, full paths and persistent protection",
            info.file.as_ref() == Some(&file)
                && info.protected
                && details.contains(file.to_string_lossy().as_ref())
                && details.contains(info.dir.to_string_lossy().as_ref())
                && details.contains("修改日期：")
                && dates_match
                && details.contains("已保护"),
            details,
        );
    }));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::UiClick("sumi-recover-delete"));
    s.push(Step::Wait);
    s.push(Step::Context(|app, ctx| {
        let dialog = app.recover.as_ref().unwrap();
        let info = &dialog.sessions[dialog.selected.unwrap()];
        assert_eq!(info.file.as_ref(), Some(&recovery_fixture_file(app)));
        check(
            "delete waits for confirmation with the session intact",
            ctx.read_response(egui::Id::unique(("sumi-recover-confirm", "close")))
                .is_some()
                && info.dir.join("base.snap").is_file(),
            info.dir.display(),
        );
    }));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        let dialog = app.recover.as_ref().unwrap();
        let info = &dialog.sessions[dialog.selected.unwrap()];
        check(
            "cancel keeps the protected session",
            info.dir.join("protected").is_file(),
            info.dir.display(),
        );
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-recover-delete"));
    s.push(Step::Wait);
    s.push(Step::Keys(vec![(Key::Enter, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        let file = recovery_fixture_file(app);
        let dir = app.session_dir().unwrap();
        let on_disk = sumi_format::history::list(dir.parent().unwrap());
        let dialog = app.recover.as_ref().unwrap();
        check(
            "confirmed deletion removes only the fixture and updates the picker",
            on_disk.iter().all(|s| s.file.as_ref() != Some(&file))
                && dialog
                    .sessions
                    .iter()
                    .all(|s| s.file.as_ref() != Some(&file))
                && dir.join("base.snap").is_file(),
            file.display(),
        );
    }));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    // with the self-test's 1 MB history budget, older undo steps went to
    // disk, and every undo/redo above read them back correctly
    s.push(Step::Do(|app| {
        check(
            "undo history moved to disk",
            app.doc.editor.spilled_steps() > 0 && app.doc.editor.spill_error().is_none(),
            format!(
                "{} steps on disk, {} KB in memory",
                app.doc.editor.spilled_steps(),
                app.doc.editor.history_memory() / 1024
            ),
        );
    }));
    // 6. Save as .sai2, reopen it through the app, and check that the
    //    picture came back pixel for pixel.
    s.push(Step::Do(|app| {
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap_or_default());
        let path = dir.join("roundtrip.sai2");
        let before = app.doc.editor.document().render_rgba8();
        let saved = sumi_format::save(app.doc.editor.document(), &path);
        app.open_path(&path);
        check(
            "recent roundtrip first",
            app.ui_cfg.recent.first() == Some(&path),
            format!("{:?}", app.ui_cfg.recent),
        );
        check(
            "selftest config isolated",
            crate::ui::config::UiConfig::path() == dir.join("ui.json"),
            "selftest ui.json",
        );
        // A normal save must promote the current document too.
        app.ui_cfg.add_recent(&dir.join("older.png"));
        app.save(false);
        check(
            "recent saved file first",
            app.ui_cfg.recent.first() == Some(&path),
            format!("{:?}", app.ui_cfg.recent),
        );
        let after = app.doc.editor.document().render_rgba8();
        // .sai2 keeps 14-bit channels, so a few low-alpha edge pixels may
        // round differently in 8 bits; report how many and by how much.
        let (mut differ, mut worst) = (0usize, 0u8);
        for (a, b) in before.chunks(4).zip(after.chunks(4)) {
            let d = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
            differ += usize::from(d > 0);
            worst = worst.max(d);
        }
        println!(
            "selftest: sai2 save={} reopen_layers={} pixels_identical={} differing_pixels={differ} max_diff={worst}",
            saved.is_ok(),
            app.doc.editor.document().layers.len(),
            before == after
        );
        check(
            "sai2 save and reopen",
            saved.is_ok() && worst <= 3,
            format!("differing_pixels={differ} max_diff={worst}"),
        );
    }));
    s.extend((0..4).map(|_| Step::Wait));
    daily_features(&mut s);
    shape_tools(&mut s);
    shape_layer_tools(&mut s);
    text_tools(&mut s);
    text_run_tools(&mut s);
    illustration_tools(&mut s);
    guides_and_outline(&mut s);
    perspective_grids(&mut s);
    sai_assets(&mut s);
    about(&mut s);
    crash_log(&mut s);
    rename_keeps_history(&mut s);
    layer_created_assets(&mut s);
    brush_kinds(&mut s);
    pen_eraser_sources(&mut s);
    pen_layer(&mut s);
    pen_geometry_tools(&mut s);
    vector_layer_transform_steps(&mut s);
    pressure_edit_steps(&mut s);
    // what was done since the file was reopened (bucket, merge, undo…)
    s.push(Step::Do(|app| journal_check(app, "after reopening")));
    // a selection for the screenshot: the marching ants must be visible
    s.push(Step::Keys(vec![(Key::M, Modifiers::NONE)]));
    drag(
        &mut s,
        pos2(80.0, 420.0),
        pos2(520.0, 760.0),
        Modifiers::NONE,
        8,
    );
    s.extend((0..6).map(|_| Step::Wait));
    s.push(Step::WaitAnts);
    s.push(Step::Do(|app| {
        check(
            "marching ants computed",
            app.doc.ants.segment_count() >= 4 && app.show_selection,
            format!("{} segments", app.doc.ants.segment_count()),
        );
    }));
    multiple_documents(&mut s);
    docked_views(&mut s);
    sai1_import(&mut s);
    s.push(Step::Screenshot("window.png"));
    s.push(Step::Wait);
    canvas_size_operations(&mut s);
    canvas_dialog_operations(&mut s);
    tool_details(&mut s);
    brush_size_list(&mut s);
    wide_canvas_fit_and_stroke(&mut s);
    close_all_views(&mut s);
    migrate::confirm_import(&mut s);
    file_viewer::file_viewer(&mut s);
    languages::languages(&mut s);
    // `SUMI_SELFTEST_SKIP=overflow`: everything but the layout pass, which
    // then runs on its own (in parallel windows, see tools/layout-matrix.ps1)
    if std::env::var_os("SUMI_SELFTEST_SKIP").is_none_or(|v| v != "overflow") {
        overflow::overflow(&mut s);
    }
    s.push(Step::Finish);
    s
}

/// A straight pen stroke from `a` to `b` at constant pressure, `n` samples,
/// four per frame.
pub(super) fn pen_line(s: &mut Vec<Step>, a: Pos2, b: Pos2, pressure: f32, n: usize) {
    let at = |i: usize| a + (b - a) * (i as f32 / n as f32);
    s.push(Step::Pen(vec![PenEvent::Down(a, pressure)]));
    let pts: Vec<Pos2> = (1..=n).map(at).collect();
    for chunk in pts.chunks(4) {
        s.push(Step::Pen(
            chunk.iter().map(|&p| PenEvent::Move(p, pressure)).collect(),
        ));
    }
    s.push(Step::Pen(vec![PenEvent::Up(b)]));
}

/// A mouse drag from `a` to `b` in `n` moves, with modifier keys on the
/// press (and held while dragging).
pub(super) fn drag(s: &mut Vec<Step>, a: Pos2, b: Pos2, m: Modifiers, n: usize) {
    if m != Modifiers::NONE {
        s.push(Step::Hold(m));
    }
    s.push(Step::Mouse(vec![MouseEvent::DownMod(a, m)]));
    for i in 1..=n {
        s.push(Step::Mouse(vec![MouseEvent::Move(
            a + (b - a) * (i as f32 / n as f32),
        )]));
    }
    s.push(Step::Mouse(vec![MouseEvent::Up(b)]));
    if m != Modifiers::NONE {
        s.push(Step::Hold(Modifiers::NONE));
    }
    s.push(Step::Wait);
}

/// A drag along a path of points.
pub(super) fn drag_path(s: &mut Vec<Step>, pts: &[Pos2]) {
    let Some((&first, rest)) = pts.split_first() else {
        return;
    };
    s.push(Step::Mouse(vec![MouseEvent::Down(first)]));
    for &p in rest {
        s.push(Step::Mouse(vec![MouseEvent::Move(p)]));
    }
    s.push(Step::Mouse(vec![MouseEvent::Up(
        *pts.last().unwrap_or(&first),
    )]));
    s.push(Step::Wait);
}

pub(super) fn click(s: &mut Vec<Step>, p: Pos2, m: Modifiers) {
    s.push(Step::Mouse(vec![
        MouseEvent::DownMod(p, m),
        MouseEvent::Up(p),
    ]));
    s.push(Step::Wait);
}

pub(super) fn keys(s: &mut Vec<Step>, k: Key, m: Modifiers) {
    s.push(Step::Keys(vec![(k, m)]));
    s.push(Step::Wait);
}

fn showcase(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        let path = std::env::var_os("SUMI_SHOWCASE").map(PathBuf::from);
        check("SUMI_SHOWCASE names a file", path.is_some(), "not set");
        if let Some(path) = path {
            app.open_path(&path);
        }
    }));
    s.extend((0..60).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        // only the opened file: close the blank start-up canvas
        app.activate_doc(0);
        app.run_pending(crate::app::Pending::CloseDoc);
        check(
            "showcase file is the only canvas",
            app.doc_count() == 1,
            app.doc_count(),
        );
        let painting = app
            .doc
            .editor
            .document()
            .layer_infos()
            .into_iter()
            .find(|l| l.name == "painting")
            .map(|l| l.id);
        if let Some(id) = painting {
            app.set_active(id, false);
        }
    }));
    s.extend((0..30).map(|_| Step::Wait));
    s.push(Step::WaitGpu);
    for lang in [0, 1] {
        s.push(Step::Do(match lang {
            0 => |app: &mut App| {
                crate::i18n::set_lang(crate::i18n::Lang::Zh);
                app.status.clear();
            },
            _ => |app: &mut App| {
                crate::i18n::set_lang(crate::i18n::Lang::En);
                app.status.clear();
            },
        }));
        s.extend((0..20).map(|_| Step::Wait));
        s.push(Step::Screenshot(
            ["showcase-zh.png", "showcase-en.png"][lang],
        ));
    }
    s.push(Step::Do(|_| crate::i18n::set_lang(crate::i18n::Lang::Zh)));
}
