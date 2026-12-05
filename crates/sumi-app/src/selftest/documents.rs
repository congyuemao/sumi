use super::*;

pub(super) fn wide_canvas_fit_and_stroke(s: &mut Vec<Step>) {
    use crate::ui::config::Rendering;
    s.push(Step::Context(|app, ctx| {
        ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::unique("large-canvas-ui"),
                (
                    app.ui_cfg.rendering,
                    app.ui_cfg.show_navigator,
                    app.ui_cfg.show_all_panels,
                    app.ui_cfg.detached[0],
                ),
            );
            d.insert_temp(
                egui::Id::unique("large-canvas-start"),
                std::time::Instant::now(),
            );
        });
        app.ui_cfg.rendering = Rendering::Cpu;
        app.ui_cfg.show_navigator = true;
        app.ui_cfg.show_all_panels = true;
        app.ui_cfg.detached[0] = false;
        app.new_document(100_000, 100_000, true);
        app.set_brush_tool(ToolKind::Pencil);
        ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::unique("large-canvas-brush"),
                (app.brush().size, app.color),
            )
        });
        app.brush_mut().size = 256.;
        app.color = Color::BLACK;
        app.request_fit();
    }));
    s.push(Step::Wait);
    for (start, end) in [(1200., 1800.), (98_000., 98_600.)] {
        s.push(Step::Pen(vec![PenEvent::Down(pos2(start, start), 1.)]));
        s.push(Step::Pen(vec![PenEvent::Move(pos2(end, start), 1.)]));
        s.push(Step::Pen(vec![PenEvent::Up(pos2(end, start))]));
    }
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::FrameCheck(|app, ctx| {
        let doc = app.doc.editor.document();
        let tiles = &doc.layers[0].tiles;
        let area = app.canvas_area;
        check(
            "100000 square CPU canvas fits with ink at both ends",
            (doc.width, doc.height) == (100_000, 100_000)
                && tiles.len() <= 48
                && tiles.keys().any(|&(x, y)| x < 12 && y < 12)
                && tiles.keys().any(|&(x, y)| x > 375 && y > 375)
                && area.contains(app.view.to_screen(area, pos2(0., 0.)))
                && area.contains(app.view.to_screen(area, pos2(100_000., 100_000.))),
            format!("{} painted tiles at zoom {}", tiles.len(), app.view.zoom),
        );
        let nav = app.canvas_tiles().navigator_size();
        check(
            "navigator shows a bounded square preview",
            ctx.read_response(egui::Id::unique("sumi-nav-preview"))
                .is_some()
                && nav.is_some_and(|[w, h]| w == h && (1..=384).contains(&w)),
            format!("{nav:?}"),
        );
        check(
            "distant strokes exceed clipboard image budget",
            app.copy_region().is_none(),
            "bounded extraction",
        );
        let elapsed = ctx
            .data(|d| d.get_temp::<std::time::Instant>(egui::Id::unique("large-canvas-start")))
            .unwrap()
            .elapsed();
        check(
            "large canvas fit, two strokes and navigator within 10 seconds",
            elapsed < std::time::Duration::from_secs(10),
            format!("{elapsed:?}"),
        );
    }));
    s.push(Step::Context(|app, ctx| {
        let (size, color) = ctx
            .data(|d| d.get_temp(egui::Id::unique("large-canvas-brush")))
            .unwrap();
        app.brush_mut().size = size;
        app.color = color;
        (
            app.ui_cfg.rendering,
            app.ui_cfg.show_navigator,
            app.ui_cfg.show_all_panels,
            app.ui_cfg.detached[0],
        ) = ctx
            .data(|d| d.get_temp(egui::Id::unique("large-canvas-ui")))
            .unwrap();
    }));
}

/// Exercise the newly enabled controls against input, pixels and disk state.
pub(super) fn newly_enabled_settings(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        let root = crate::ui::config::UiConfig::path()
            .parent()
            .unwrap()
            .to_path_buf();
        app.ui_cfg.save(&root.join("settings-before.json")).unwrap();
        for (name, ok) in crate::environment::selftest(&root) {
            check(name, ok, "environment setting effect");
        }
        app.selftest_layer_preferences();
        for (name, ok) in app.selftest_keyboard_settings() {
            check(name, ok, "key events through egui");
        }
        let mut saved = app.ui_cfg.clone();
        saved.spring_tool = true;
        saved.spring_group = true;
        saved.spring_color = true;
        saved.spring_function = true;
        saved.spring_drag = true;
        saved.spring_min_ms = 475;
        saved.repeat_tool = true;
        saved.repeat_group = true;
        saved.modifier_suppress_ms = 625;
        saved.cpu_cores = 1;
        saved.cpu_assignment = sumi_core::parallelism::CpuAssignment::System;
        saved.process_priority = crate::ui::config::ProcessPriority::High;
        saved.alt_space_system_menu = true;
        saved.history_directory = Some(root.join("history-persistence-fixture"));
        saved.pending_history_directory = Some(root.join("history-pending-fixture"));
        saved.allow_hidden_layer_adjustments = true;
        saved.merge_clipping_without_mask = true;
        saved.legacy_scroll_range = true;
        saved.stabilized_brush_circle = true;
        saved.actual_brush_circle = true;
        saved.relative_brush_size = true;
        let path = root.join("new-settings-roundtrip.json");
        check(
            "all newly enabled settings persist",
            saved.save(&path).is_ok() && crate::ui::config::UiConfig::load(&path) == saved,
            "non-default values",
        );
        let mut config = app.ui_cfg.clone();
        config.cpu_cores = 1;
        config.cpu_assignment = sumi_core::parallelism::CpuAssignment::Fastest;
        app.apply_settings(config.clone());
        check(
            "CPU core count is ignored by the pinned assignment",
            sumi_core::parallelism::workers() == sumi_core::parallelism::available(),
            "one worker per core",
        );
        config.cpu_assignment = sumi_core::parallelism::CpuAssignment::System;
        app.apply_settings(config);
        check(
            "settings apply CPU worker limit",
            sumi_core::parallelism::workers() == 1,
            "one worker",
        );
        app.new_document(256, 256, true);
        app.set_brush_tool(ToolKind::Pencil);
        *app.brush_mut() = ToolKind::Pencil.preset();
        app.brush_mut().size = 40.0;
        app.brush_mut().min_size = 0.0;
        app.stabilizer = sumi_core::stabilizer::Level::Plain(15);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Pen(vec![
        PenEvent::Down(pos2(40.0, 50.0), 0.25),
        PenEvent::Move(pos2(160.0, 50.0), 0.25),
    ]));
    s.push(Step::Do(|app| {
        let area = app.canvas_area;
        let pointer = app.view.to_screen(area, pos2(160.0, 50.0));
        app.ui_cfg.stabilized_brush_circle = false;
        let raw = app.brush_circle(area, pointer).0;
        app.ui_cfg.stabilized_brush_circle = true;
        let delayed = app.brush_circle(area, pointer).0;
        check(
            "stabilized circle toggle follows drawn endpoint",
            raw == pointer && delayed.distance(raw) > 30.0 * app.view.zoom,
            format!("{raw:?} / {delayed:?}"),
        );
        app.ui_cfg.actual_brush_circle = false;
        let full = app.brush_circle(area, pointer).1;
        app.ui_cfg.actual_brush_circle = true;
        let pressed = app.brush_circle(area, pointer).1;
        check(
            "actual circle toggle applies pressure",
            (full - 20.0 * app.view.zoom).abs() < 0.01 && (pressed / full - 0.25).abs() < 0.01,
            format!("{full} / {pressed}"),
        );
        app.ui_cfg.legacy_scroll_range = false;
        let normal = app.canvas_scroll_bounds(area);
        app.ui_cfg.legacy_scroll_range = true;
        let legacy = app.canvas_scroll_bounds(area);
        check(
            "Ver.1 scroll range doubles viewport margins",
            (legacy.width() - normal.width() - area.width()).abs() < 0.1
                && (legacy.height() - normal.height() - area.height()).abs() < 0.1,
            "half viewport versus full viewport on each side",
        );
    }));
    s.push(Step::Pen(vec![PenEvent::Up(pos2(160.0, 50.0))]));
    s.push(Step::Do(|app| {
        app.ui_cfg.relative_brush_size = false;
        app.ui_cfg.modifier_suppress_ms = 0;
        stash("size-drag-state", app.doc.editor.state_id() as f32);
    }));
    drag(
        s,
        pos2(100.0, 100.0),
        pos2(160.0, 100.0),
        Modifiers::CTRL | Modifiers::ALT,
        3,
    );
    s.push(Step::Do(|app| {
        check(
            "absolute Ctrl+Alt drag sets diameter",
            (app.brush().size - 60.0).abs() < 0.1,
            app.brush().size,
        );
        app.ui_cfg.relative_brush_size = true;
        app.brush_mut().size = 40.0;
    }));
    drag(
        s,
        pos2(100.0, 100.0),
        pos2(160.0, 100.0),
        Modifiers::CTRL | Modifiers::ALT,
        3,
    );
    s.push(Step::Do(|app| {
        check(
            "relative Ctrl+Alt drag retains starting radius",
            app.brush().size > 140.0 && app.brush().size < 160.0,
            app.brush().size,
        );
        check(
            "size drag paints no pixels",
            app.doc.editor.state_id() as f32 == stashed("size-drag-state"),
            "no undo entry",
        );
        let path = crate::ui::config::UiConfig::path().with_file_name("settings-before.json");
        app.apply_settings(crate::ui::config::UiConfig::load(&path));
        app.stabilizer = sumi_core::stabilizer::Level::default();
        app.keymap
            .save(&path.with_file_name("keys-before.json"))
            .unwrap();
        app.keymap.set(
            "Brush_LineMode",
            vec![crate::keymap::Chord::new(Key::F10, Modifiers::NONE)],
        );
        app.ui_cfg.spring_function = false;
        app.ui_cfg.rendering = crate::ui::config::Rendering::Auto;
        app.gpu_display.pin_gpu = true;
        app.new_document(530, 290, true);
        app.brush_mut().size = 6.0;
        app.color = Color::BLACK;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    keys(s, Key::F10, Modifiers::NONE);
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(30.0, 100.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(300.0, 260.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(220.0, 100.0))]));
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU replaced straight preview", true)
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(220.0, 100.0))]));
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "straight-line shortcut paints start to endpoint only",
            layer.pixel(125, 100)[3] > 0.5 && layer.pixel(300, 260)[3] == 0.0,
            "intermediate drag bend is discarded",
        );
    }));
    keys(s, Key::F10, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let path = crate::ui::config::UiConfig::path().with_file_name("settings-before.json");
        app.keymap = crate::keymap::Keymap::load(&path.with_file_name("keys-before.json"));
        app.apply_settings(crate::ui::config::UiConfig::load(&path));
    }));
}

pub(super) fn gpu_compositing(s: &mut Vec<Step>) {
    use crate::ui::config::Rendering;
    s.push(Step::Do(|app| {
        check(
            "CPU rendering is the default",
            crate::ui::config::UiConfig::default().rendering == Rendering::Cpu,
            "",
        );
        app.ui_cfg.rendering = Rendering::Auto;
        app.gpu_display.pin_gpu = true;
        app.new_document(530, 290, true);
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color([170, 50, 120]);
    }));
    s.push(Step::Wait);
    s.push(Step::Pen(vec![PenEvent::Down(pos2(40.0, 40.0), 0.7)]));
    s.push(Step::Pen(vec![PenEvent::Move(pos2(100.0, 80.0), 0.9)]));
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU live stroke", true)
    }));
    s.push(Step::Pen(vec![PenEvent::Up(pos2(140.0, 80.0))]));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU committed stroke", true);
        stash("gpu-rendered", app.gpu_display.rendered as f32);
        stash("gpu-uploaded", app.gpu_display.uploaded as f32);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "GPU idle frame does no compositing",
            app.gpu_display.rendered as f32 == stashed("gpu-rendered"),
            "",
        );
    }));
    drag(s, pos2(60.0, 100.0), pos2(100.0, 120.0), Modifiers::NONE, 3);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU second stroke", true);
        if !app.gpu_display.no_adapter {
            check(
                "GPU only recomposites the dirty tile",
                app.gpu_display.rendered as f32 - stashed("gpu-rendered") == 1.0,
                "",
            );
            check(
                "GPU only uploads the edited layer tile",
                app.gpu_display.uploaded as f32 - stashed("gpu-uploaded") == 1.0,
                "",
            );
        }
        app.undo();
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU undo", true);
        app.redo();
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU redo", true);
        app.new_document(530, 290, false);
        app.apply(Command::AddFolder {
            name: None,
            above: None,
            parent: None,
            pass_through: true,
        });
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU composites a folder document", true);
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU document switch restores pixels", true);
        app.apply(Command::AddMask {
            layer: app.doc.active_layer,
            init: MaskInit::RevealAll,
        });
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU composites a layer mask", true);
        app.undo();
        let layer = app.doc.active_layer;
        app.apply(Command::SetLayerEffect {
            layer,
            fringe: None,
            binary: Some(sumi_core::layer::BinaryColor {
                threshold: 50,
                extra: 0,
            }),
        });
    }));
    s.push(Step::Wait);
    // layer effects: worked out on the CPU, composited on the GPU
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU composites binary color", true);
        app.undo();
        let layer = app.doc.active_layer;
        app.apply(Command::SetLayerEffect {
            layer,
            fringe: Some(sumi_core::layer::Fringe {
                kind: "watr".into(),
                width: 6,
                strength: 80,
            }),
            binary: None,
        });
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU composites a water fringe", true);
        let layer = app.doc.active_layer;
        // found or not (SAI's textures may be missing here), the GPU draws it
        let name = sumi_core::texture::names(sumi_core::texture::Kind::Paper)
            .into_iter()
            .next()
            .unwrap_or_else(|| "no such paper".into());
        app.apply(Command::SetPaper {
            layer,
            paper: Some(sumi_core::layer::PaperTexture {
                name,
                strength: 80,
                scale: 100,
                flag: 0,
            }),
        });
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU composites fringe and paper", true);
        app.undo();
        app.undo();
        // a folder's paper (done in the shader), with a texture of our own
        let root = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join("gpu-assets");
        let dir = root.join("papertex");
        std::fs::create_dir_all(&dir).unwrap();
        let (width, height) = (53, 41);
        let t = sumi_core::texture::Texture {
            width,
            height,
            gray: (0..width * height).map(|i| (i * 29 % 256) as u8).collect(),
        };
        std::fs::write(dir.join("gpu paper.bmp"), t.to_bmp()).unwrap();
        stash_assets(std::mem::replace(&mut app.ui_cfg.sai_assets, vec![root]));
        app.apply_asset_roots();
        let layer = app.doc.active_layer;
        let Some(Outcome::LayerAdded { layer: folder }) = app.apply(Command::GroupLayers {
            layers: vec![layer],
            name: None,
        }) else {
            check("grouping for folder paper", false, "");
            return;
        };
        app.apply(Command::SetPaper {
            layer: folder,
            paper: Some(sumi_core::layer::PaperTexture {
                name: "gpu paper".into(),
                strength: 90,
                scale: 100,
                flag: 0,
            }),
        });
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU composites a folder's paper", true);
        let doc = app.doc.editor.document();
        let papered = doc.tile_program((0, 0), None).is_ok_and(|p| {
            p.ops
                .iter()
                .any(|o| matches!(o, sumi_core::document::Op::Paper { .. }))
        });
        check("the folder's paper is in the GPU program", papered, "");
        app.undo();
        app.undo();
        app.ui_cfg.sai_assets = take_assets();
        app.apply_asset_roots();
        app.set_canvas_tool(CanvasTool::Move);
    }));
    s.push(Step::Wait);
    // moving pixels: the GPU draws the preview itself
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(90.0, 70.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(110.0, 80.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(150.0, 110.0))]));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU shows moved pixels", true);
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(150.0, 110.0))]));
    s.extend((0..2).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU after the move", true);
        app.undo();
        app.set_canvas_tool(CanvasTool::Picker);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU after undoing the move", true);
        app.ui_cfg.rendering = Rendering::Cpu;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("CPU setting takes effect live", false);
        app.ui_cfg.rendering = Rendering::LowPower;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU power setting takes effect live", true);
        if let Some(stats) = app.gpu_display.stats() {
            check(
                "GPU source cache stays bounded",
                stats.texture_bytes <= crate::gpu_display::SOURCE_BUDGET,
                stats.texture_bytes,
            );
        }
        app.ui_cfg.rendering = Rendering::HighPerformance;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("GPU high performance setting takes effect live", true);
        app.ui_cfg.rendering = Rendering::Cpu;
        app.gpu_display.pin_gpu = false;
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
    s.push(Step::Wait);
}

/// "自动" measures both sides and shows what either draws correctly.
pub(super) fn auto_choice(s: &mut Vec<Step>) {
    use crate::gpu_display::Work;
    use sumi_core::BlendMode;
    s.push(Step::Do(|app| {
        app.ui_cfg.rendering = crate::ui::config::Rendering::Auto;
        app.gpu_display.pin_gpu = false;
        // with the navigator shown, the CPU draws every idle redraw anyway
        // and 自动 shows that; hide it so both sides get timed
        stash("navigator", f32::from(u8::from(app.ui_cfg.show_navigator)));
        app.ui_cfg.show_navigator = false;
        app.new_document(530, 290, true);
        filled_layer(app, [40, 90, 200], BlendMode::Multiply, 0.8);
        filled_layer(app, [230, 200, 30], BlendMode::Normal, 0.6);
        // toggled below: a layer with pixels, so every toggle redraws
        app.doc.active_layer = filled_layer(app, [20, 160, 90], BlendMode::Screen, 0.7);
    }));
    s.push(Step::Wait);
    // compiled on a worker thread (the unit tests check the frame does not
    // wait; here the driver's shader cache may make it quick)
    s.push(Step::WaitGpu);
    for _ in 0..6 {
        s.push(Step::Do(|app| {
            let layer = app.doc.active_layer;
            let visible = app
                .doc
                .editor
                .document()
                .layer(layer)
                .is_ok_and(|l| l.props.visible);
            app.apply(Command::SetLayer {
                layer,
                name: None,
                opacity: None,
                visible: Some(!visible),
                blend: None,
                clipping: None,
                pass_through: None,
                locks: None,
                selection_source: None,
            });
        }));
        s.push(Step::Wait);
        s.push(Step::Do(|app| {
            let active = app.gpu_display.active;
            app.selftest_display_pixels("自动 shows the faster side's redraw", active);
        }));
    }
    s.push(Step::Do(|app| {
        if !app.gpu_display.no_adapter {
            let [cpu, gpu] = app.gpu_display.measured(Work::Plain);
            check(
                "自动 timed both CPU and GPU redraws",
                cpu > 0 && gpu > 0,
                format!("{cpu} {gpu}"),
            );
        }
        app.ui_cfg.show_navigator = stashed("navigator") != 0.0;
        app.ui_cfg.rendering = crate::ui::config::Rendering::Cpu;
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
    s.push(Step::Wait);
}

/// Open a synthetic Ver.1 archive via the recent-files action, then inspect
/// the imported tab after a frame. The format unit test reproduces these bytes.
pub(super) fn sai1_import(s: &mut Vec<Step>) {
    const FIXTURE: &[u8] = include_bytes!("../../../sumi-format/tests/data/sai1-import.sai");
    s.push(Step::Context(|app, ctx| {
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        let path = dir.join("old-project.SAI");
        let broken = dir.join("truncated.sai");
        let index = app.active;
        let count = app.doc_count();
        stash("sai1-previous", index as f32);
        stash("sai1-count", count as f32);
        if let Err(e) =
            std::fs::write(&broken, &FIXTURE[..32]).and_then(|()| std::fs::write(&path, FIXTURE))
        {
            check("write SAI1 window fixtures", false, e);
            return;
        }
        app.open_path(&broken);
        check(
            "truncated SAI1 leaves the current document open",
            app.active == index && app.doc_count() == count && app.status.contains("打开失败"),
            &app.status,
        );
        let recent = app.ui_cfg.recent.clone();
        app.ui_cfg.add_recent(&path);
        app.run_act(crate::app::Act::Recent(0), ctx);
        app.ui_cfg.recent = recent;
        check(
            "recent menu opens SAI1 as an unsaved new tab",
            app.doc_count() == count + 1
                && app.doc.file.is_none()
                && app.modified()
                && app.doc_name() == "old-project"
                && app.doc.active_layer == app.doc.editor.document().file_extra.current_layer,
            &app.status,
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let count = stashed("sai1-count") as usize;
        if app.doc_count() != count + 1 {
            return;
        }
        let doc = app.doc.editor.document();
        let layer = doc
            .layers
            .first()
            .and_then(|g| g.children.as_ref())
            .and_then(|c| c.first());
        check(
            "SAI1 folder and positioned red tile reach the editor",
            (doc.width, doc.height) == (80, 64)
                && layer.is_some_and(|l| {
                    l.props.name == "Ink"
                        && l.mask.as_ref().is_some_and(|m| {
                            m.enabled && m.value(31, 0) == 1.0 && m.value(32, 0) == 0.0
                        })
                        && l.pixel(32, 0) == [1.0, 0.0, 0.0, 1.0]
                }),
            app.doc_name(),
        );
        let warnings = crate::i18n::notices(&app.doc.open_warnings);
        check(
            "SAI1 skipped records reach open warnings",
            warnings.iter().any(|w| w.contains("zzzz"))
                && warnings.iter().any(|w| w.contains("/future")),
            warnings.join(" · "),
        );
        app.doc.open_warnings.clear();
        app.request_close_doc(app.active);
        check(
            "closing a fresh SAI1 import asks to save",
            matches!(app.unsaved, Some(crate::app::Pending::CloseDoc)),
            "",
        );
        app.unsaved = None;
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        let original = dir.join("old-project.SAI");
        app.save_to(original.clone());
        check(
            "the SAI1 source cannot be overwritten",
            app.modified()
                && app.doc.file.is_none()
                && std::fs::read(&original).is_ok_and(|b| b == FIXTURE),
            &app.status,
        );
        let dest = dir.join("old-project.sai2");
        let recent = app.ui_cfg.recent.clone();
        app.save_to(dest.clone());
        check(
            "Save As adopts the new SAI2 path and clears the modified flag",
            app.doc.file.as_ref() == Some(&dest)
                && !app.modified()
                && sumi_format::load(&dest).is_ok_and(|loaded| {
                    loaded.doc.render_rgba8() == app.doc.editor.document().render_rgba8()
                }),
            &app.status,
        );
        app.ui_cfg.recent = recent;
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("sai1-previous") as usize);
    }));
    s.push(Step::Wait);
}

pub(super) struct ViewSnapshot {
    index: usize,
    count: usize,
    pixels: Vec<u8>,
    undone_pixels: Vec<u8>,
    state: u64,
    undo: Option<String>,
    redo: Option<String>,
    session: Option<PathBuf>,
    view: crate::canvas::View,
    layer: LayerId,
    color: Color,
    tool: ToolKind,
}
pub(super) static VIEW_SNAPSHOT: Mutex<Option<ViewSnapshot>> = Mutex::new(None);

pub(super) fn multiple_documents(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        app.new_reference_view();
        app.new_reference_view();
        check(
            "multiple reference views opened",
            app.reference_views.len() == 2,
            "two views",
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let pixels = app.doc.editor.document().render_rgba8();
        let state = app.doc.editor.state_id();
        let undo = app.doc.editor.undo_label().map(str::to_owned);
        let redo = app.doc.editor.redo_label().map(str::to_owned);
        app.undo();
        let undone_pixels = app.doc.editor.document().render_rgba8();
        app.redo();
        *VIEW_SNAPSHOT.lock().unwrap() = Some(ViewSnapshot {
            index: app.active,
            count: app.doc_count(),
            pixels,
            undone_pixels,
            state,
            undo,
            redo,
            session: app.session_dir(),
            view: app.view,
            layer: app.doc.active_layer,
            color: app.color,
            tool: app.tool.brush(),
        });
        app.new_document(320, 240, false);
        {
            let snapshot_guard = VIEW_SNAPSHOT.lock().unwrap();
            let snapshot = snapshot_guard.as_ref().unwrap();
            check(
                "reference views follow parked document",
                app.reference_views.iter().all(|v| {
                    v.document == snapshot.index
                        && app.document_render_source(v.document).0.render_rgba8()
                            == snapshot.pixels
                }),
                "original pixels after tab switch",
            );
            check(
                "reference view initially fits independently",
                !app.reference_views[0].needs_fit
                    && app.reference_views[0].view.zoom > 0.0
                    && app.reference_views[0].view.zoom <= 1.0,
                app.reference_views[0].view.zoom,
            );
            let other_zoom = app.reference_views[1].view.zoom;
            app.reference_views[0].view.zoom = 2.0;
            app.reference_views[0].view.mirror = true;
            check(
                "reference navigation is independent",
                app.reference_views[1].view.zoom == other_zoom
                    && !app.reference_views[1].view.mirror,
                "second reference unchanged",
            );
        }
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color::BLACK;
        check(
            "new canvas opens another tab",
            app.doc_count() == VIEW_SNAPSHOT.lock().unwrap().as_ref().unwrap().count + 1,
            app.doc_count(),
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    pen_line(s, pos2(40.0, 60.0), pos2(260.0, 160.0), 1.0, 16);
    s.push(Step::Wait);
    keys(s, Key::Tab, Modifiers::CTRL | Modifiers::SHIFT);
    s.push(Step::Do(|app| {
        check(
            "Ctrl+Shift+Tab switches to previous view",
            app.active == VIEW_SNAPSHOT.lock().unwrap().as_ref().unwrap().index,
            app.active,
        );
    }));
    keys(s, Key::Tab, Modifiers::CTRL);
    s.push(Step::Do(|app| {
        check(
            "Ctrl+Tab switches to next view",
            app.active == VIEW_SNAPSHOT.lock().unwrap().as_ref().unwrap().count,
            app.active,
        );
    }));
    s.push(Step::Do(|app| {
        let snapshot = VIEW_SNAPSHOT.lock().unwrap().take().unwrap();
        // Check the actual second view even if a keyboard assertion failed.
        let second = snapshot.count;
        app.switch_doc(second);
        let pixels = app.doc.editor.document().render_rgba8();
        check(
            "second canvas receives stroke",
            app.modified() && pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 250),
            "painted pixels",
        );
        check(
            "views have independent journals",
            app.session_dir().is_some() && app.session_dir() != snapshot.session,
            "separate session directories",
        );
        app.switch_doc(snapshot.index);
        check(
            "first canvas pixels unchanged",
            app.doc.editor.document().render_rgba8() == snapshot.pixels,
            "pixel comparison",
        );
        check(
            "first canvas history intact",
            app.doc.editor.state_id() == snapshot.state
                && app.doc.editor.undo_label().map(str::to_owned) == snapshot.undo
                && app.doc.editor.redo_label().map(str::to_owned) == snapshot.redo,
            "state and undo/redo labels",
        );
        check(
            "first canvas view and layer intact",
            app.view.zoom == snapshot.view.zoom
                && app.view.offset == snapshot.view.offset
                && app.view.angle == snapshot.view.angle
                && app.view.mirror == snapshot.view.mirror
                && app.doc.active_layer == snapshot.layer
                && app.session_dir() == snapshot.session,
            "view, layer, journal",
        );
        app.undo();
        check(
            "first canvas undo still works",
            app.doc.editor.document().render_rgba8() == snapshot.undone_pixels,
            "undo pixels",
        );
        app.redo();
        check(
            "first canvas redo still works",
            app.doc.editor.document().render_rgba8() == snapshot.pixels,
            "redo pixels",
        );
        app.request_close_doc(second);
        check(
            "modified tab close asks to save",
            matches!(app.unsaved, Some(crate::app::Pending::CloseDoc)),
            "close prompt",
        );
        // Answer the dialog's discard branch without a native file picker.
        app.unsaved = None;
        app.new_reference_view();
        app.run_pending(crate::app::Pending::CloseDoc);
        check(
            "closing document closes its reference views",
            app.reference_views.len() == 2,
            app.reference_views.len(),
        );
        app.reference_views.clear();
        check(
            "reference views closed",
            app.reference_views.is_empty(),
            "closed",
        );
        app.switch_doc(snapshot.index);
        check(
            "second tab closes independently",
            app.doc_count() == snapshot.count
                && app.doc.editor.document().render_rgba8() == snapshot.pixels,
            "remaining document",
        );
        // The hook temporarily takes SelfTest out of App, so prompts behave
        // exactly as they do in an interactive session here.
        app.request(crate::app::Pending::Close);
        let first_prompt = app.active;
        check(
            "quit asks about inactive modified views",
            matches!(app.unsaved, Some(crate::app::Pending::Close)),
            first_prompt,
        );
        app.unsaved = None;
        app.run_pending(crate::app::Pending::Close);
        check(
            "quit advances to the next modified view",
            matches!(app.unsaved, Some(crate::app::Pending::Close)) && app.active > first_prompt,
            app.active,
        );
        app.cancel_pending();
        app.switch_doc(snapshot.index);
        check(
            "cancel quit keeps all views",
            app.doc_count() == snapshot.count,
            app.doc_count(),
        );
        app.color = snapshot.color;
        app.set_brush_tool(snapshot.tool);
    }));
    s.push(Step::Wait);
}

/// Color and tool to restore after [`docked_views`].
static DOCKED_SAVED: Mutex<Option<(Color, ToolKind)>> = Mutex::new(None);

/// SAI View_New: a second view of the same canvas as a tab of the main
/// window, with its own navigation, sharing the document and its textures.
pub(super) fn docked_views(s: &mut Vec<Step>) {
    // as a user clicking the canvas: an earlier step leaves a visible field
    // (still drawn, so not a stale-focus bug) with keyboard focus, which
    // would swallow the H (mirror) shortcut below
    s.push(Step::Context(|_, ctx| {
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        })
    }));
    s.push(Step::Do(|app| {
        stash("docked-tabs", app.doc_count() as f32);
        stash("docked-return", app.active as f32);
        stash("docked-floating", app.reference_views.len() as f32);
        *DOCKED_SAVED.lock().unwrap() = Some((app.color, app.tool.brush()));
        app.new_document(200, 150, false);
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color::BLACK;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    // 视图 → 新建视图 (the first item), through the real menu.
    s.push(Step::OpenMenu(Key::V));
    s.push(Step::Hold(Modifiers::NONE));
    keys(s, Key::Enter, Modifiers::NONE);
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::FrameCheck(|app, ctx| {
        let first = stashed("docked-tabs") as usize;
        let second = first + 1;
        check(
            "new view opens as a main-window tab of the same canvas",
            app.doc_count() == second + 1
                && app.active == second
                && app.tab_document(second) == app.tab_document(first)
                && app.reference_views.len() == stashed("docked-floating") as usize,
            format!("{} views, active {}", app.doc_count(), app.active),
        );
        check(
            "new view is shown in the view selector",
            ctx.read_response(egui::Id::unique(("view-tab", second)))
                .is_some(),
            second,
        );
        check(
            "both views carry the canvas name",
            app.view_info(first).0 == app.view_info(second).0,
            app.view_info(second).0,
        );
        check(
            "new view starts fitted",
            app.view.zoom > 0.0 && app.view.zoom <= 1.0 && !app.view.mirror,
            app.view.zoom,
        );
    }));
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        stash("docked-first-zoom", app.view_info(first).2);
        app.zoom_to(2.0);
    }));
    s.push(Step::Wait);
    keys(s, Key::H, Modifiers::NONE);
    s.extend((0..2).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        check(
            "zoom and flip of one view leave the other alone",
            (app.view.zoom - 2.0).abs() < 1e-4
                && app.view.mirror
                && app.view_info(first).2 == stashed("docked-first-zoom"),
            format!("{} / {}", app.view.zoom, app.view_info(first).2),
        );
    }));
    pen_line(s, pos2(30.0, 40.0), pos2(170.0, 110.0), 1.0, 16);
    s.push(Step::Wait);
    keys(s, Key::Tab, Modifiers::CTRL | Modifiers::SHIFT);
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        let second = first + 1;
        check(
            "previous view keeps its own zoom and flip",
            app.active == first
                && app.view.zoom == stashed("docked-first-zoom")
                && !app.view.mirror,
            format!("active {}, zoom {}", app.active, app.view.zoom),
        );
        let (doc_a, tiles_a) = app.document_render_source(first);
        let (doc_b, tiles_b) = app.document_render_source(second);
        check(
            "views share one document and one texture cache",
            std::ptr::eq(doc_a, doc_b) && std::ptr::eq(tiles_a, tiles_b),
            "same editor document and tiles",
        );
        let pixels = app.doc.editor.document().render_rgba8();
        check(
            "stroke drawn in one view is in the other",
            app.modified() && pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 128),
            "painted pixels",
        );
    }));
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        let second = first + 1;
        // clicking the active view's tab hides it (SAI's SC_MINIMIZE)
        app.hide_view(first);
        check(
            "hiding the active view shows the most recently used one",
            app.active == second && app.view_hidden(first) && !app.view_hidden(second),
            format!("active {}", app.active),
        );
        app.show_view(first);
        check(
            "a hidden view's tab shows it again",
            app.active == first && !app.view_hidden(first),
            format!("active {}", app.active),
        );
        // a tab dragged to another place keeps the active view
        app.move_view(second, first);
        check(
            "a view tab moves to where it is dropped",
            app.active == second && app.tab_document(first) == app.tab_document(second),
            format!("active {}", app.active),
        );
        app.move_view(first, second);
        check(
            "and back",
            app.active == first,
            format!("active {}", app.active),
        );
        // a layer dropped on the other view's tab is copied there
        let layers = app.doc.editor.document().walk().len();
        app.copy_layer_to_view(app.doc.active_layer, second);
        check(
            "a layer dropped on another view's tab is copied to its canvas",
            app.active == second && app.doc.editor.document().walk().len() == layers + 1,
            format!(
                "active {}, layers {}",
                app.active,
                app.doc.editor.document().walk().len()
            ),
        );
        app.undo();
        app.switch_doc(first);
        app.new_reference_view();
        // the selector scrolls to its last entries (the floating views)
        app.tab_first = usize::MAX;
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::FrameCheck(|app, ctx| {
        let floating = app.reference_views.len() - 1;
        check(
            "a floating view is listed in the view selector",
            ctx.read_response(egui::Id::unique(("view-tab", app.doc_count() + floating)))
                .is_some(),
            floating,
        );
    }));
    s.push(Step::Do(|app| {
        app.close_reference_view(app.reference_views.len() - 1);
        check(
            "closing a floating view from the selector closes it",
            app.reference_views.len() == stashed("docked-floating") as usize,
            app.reference_views.len(),
        );
    }));
    s.extend((0..2).map(|_| Step::Wait));
    // restored views: windows inside the view area (SAI's SC_RESTORE)
    s.push(Step::Do(|app| {
        stash("restored-full-area", app.canvas_area.width());
        app.restore_views();
    }));
    s.extend((0..4).map(|_| Step::Wait));
    s.push(Step::Screenshot("restored-views.png"));
    s.push(Step::FrameCheck(|app, ctx| {
        let first = stashed("docked-tabs") as usize;
        let second = first + 1;
        let other = ctx.read_response(egui::Id::unique(("view-window", second)));
        check(
            "restored views are windows in the view area",
            other.is_some()
                && app.canvas_area.is_positive()
                && app.canvas_area.width() < stashed("restored-full-area"),
            format!("{:?} / {:?}", other.map(|r| r.rect), app.canvas_area),
        );
        check(
            "the other window of the same canvas keeps its tiles too",
            !app.extra_regions.is_empty(),
            app.extra_regions.len(),
        );
    }));
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        app.show_view(first + 1);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::FrameCheck(|app, ctx| {
        let first = stashed("docked-tabs") as usize;
        check(
            "the window clicked comes to the front as the active view",
            app.active == first + 1
                && ctx
                    .read_response(egui::Id::unique(("view-window", first)))
                    .is_some(),
            app.active,
        );
    }));
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        app.views_maximized = true;
        app.show_view(first);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        check(
            "maximizing fills the view area again",
            (app.canvas_area.width() - stashed("restored-full-area")).abs() < 1.0
                && app.extra_regions.is_empty(),
            app.canvas_area.width(),
        );
    }));
    s.push(Step::Screenshot("docked-view-other.png"));
    keys(s, Key::Tab, Modifiers::CTRL);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let first = stashed("docked-tabs") as usize;
        let second = first + 1;
        check(
            "returning to a view restores its navigation",
            app.active == second && (app.view.zoom - 2.0).abs() < 1e-4 && app.view.mirror,
            format!("active {}, zoom {}", app.active, app.view.zoom),
        );
        // The hook takes SelfTest out of App here, so prompts are real.
        app.request_close_doc(second);
        check(
            "closing one view of an unsaved canvas asks nothing",
            app.unsaved.is_none()
                && app.doc_count() == second
                && app.active == first
                && app.modified(),
            format!("{} views, active {}", app.doc_count(), app.active),
        );
        app.request_close_doc(first);
        check(
            "closing the last view asks to save",
            matches!(app.unsaved, Some(crate::app::Pending::CloseDoc)),
            "close prompt",
        );
        // The dialog's discard branch, without a native file picker.
        app.unsaved = None;
        app.run_pending(crate::app::Pending::CloseDoc);
        check(
            "the canvas closes with its last view",
            app.doc_count() == first,
            app.doc_count(),
        );
        app.switch_doc(stashed("docked-return") as usize);
        if let Some((color, tool)) = DOCKED_SAVED.lock().unwrap().take() {
            app.color = color;
            app.set_brush_tool(tool);
        }
    }));
    s.push(Step::Wait);
}

/// A layer with `blend` and `opacity`, filled with `color`, on top.
fn filled_layer(
    app: &mut App,
    color: [u8; 3],
    blend: sumi_core::BlendMode,
    opacity: f32,
) -> LayerId {
    let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    }) else {
        panic!("layer for the preview cache check")
    };
    app.apply(Command::Fill {
        layer,
        color: Color(color),
        opacity: 1.0,
        target: Target::Pixels,
    });
    app.apply(Command::SetLayer {
        layer,
        name: None,
        opacity: Some(opacity),
        visible: None,
        blend: Some(blend),
        clipping: None,
        pass_through: None,
        locks: None,
        selection_source: None,
    });
    layer
}

/// One-layer previews (dragging a layer's opacity, moving its pixels)
/// composite through the kept layers below and above it, and show what a
/// full composite shows.
pub(super) fn preview_cache(s: &mut Vec<Step>) {
    use sumi_core::BlendMode;
    s.push(Step::Do(|app| {
        app.ui_cfg.rendering = crate::ui::config::Rendering::Cpu;
        app.new_document(530, 290, true);
        filled_layer(app, [40, 90, 200], BlendMode::Multiply, 0.8);
        let target = filled_layer(app, [230, 200, 30], BlendMode::Normal, 0.6);
        filled_layer(app, [20, 160, 90], BlendMode::Screen, 0.7);
        filled_layer(app, [120, 30, 160], BlendMode::Overlay, 0.5);
        filled_layer(app, [250, 250, 250], BlendMode::Multiply, 0.4);
        app.doc.active_layer = target;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        stash("cached-uploads", app.canvas_tiles().cached_uploads as f32);
        let layer = app.doc.active_layer;
        // a drag on the opacity slider: the same merged change, three times
        for opacity in [0.5, 0.4, 0.3] {
            app.apply_merging(
                Command::SetLayer {
                    layer,
                    name: None,
                    opacity: Some(opacity),
                    visible: None,
                    blend: None,
                    clipping: None,
                    pass_through: None,
                    locks: None,
                    selection_source: None,
                },
                (u64::from(layer) << 8) | 1,
            );
        }
        check(
            "opacity drag keeps the layers around the dragged one",
            app.canvas_tiles().kept_for() == Some(layer),
            "",
        );
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "opacity drag composites through the kept layers",
            app.canvas_tiles().cached_uploads as f32 > stashed("cached-uploads"),
            app.canvas_tiles().cached_uploads,
        );
        app.selftest_display_pixels("opacity drag through kept layers", false);
        check(
            "kept layers are freed once nothing is dragged",
            app.canvas_tiles().kept_for().is_none(),
            "",
        );
        stash("cached-uploads", app.canvas_tiles().cached_uploads as f32);
        app.set_canvas_tool(CanvasTool::Move);
    }));
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(200.0, 150.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(215.0, 155.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(240.0, 170.0))]));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        check(
            "moving pixels composites through the kept layers",
            app.canvas_tiles().cached_uploads as f32 > stashed("cached-uploads"),
            app.canvas_tiles().cached_uploads,
        );
        app.selftest_display_pixels("moving pixels through kept layers", false);
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(240.0, 170.0))]));
    s.extend((0..2).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        app.selftest_display_pixels("moved pixels after the drag", false);
        check(
            "kept layers are freed after the move",
            app.canvas_tiles().kept_for().is_none(),
            "",
        );
        app.set_canvas_tool(CanvasTool::Picker);
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
    s.push(Step::Wait);
}

thread_local! {
    static ASSETS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The asset folders while a step uses its own.
fn stash_assets(v: Vec<PathBuf>) {
    ASSETS.with(|a| *a.borrow_mut() = v);
}

fn take_assets() -> Vec<PathBuf> {
    ASSETS.with(|a| std::mem::take(&mut *a.borrow_mut()))
}
