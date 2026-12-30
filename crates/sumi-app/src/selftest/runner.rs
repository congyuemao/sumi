use super::*;

impl SelfTest {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST")?);
        std::fs::create_dir_all(&dir).ok()?;
        let digest = std::env::var_os("SUMI_SELFTEST_DIGEST")
            .and_then(|_| std::fs::File::create(dir.join("digest.tsv")).ok())
            .map(|f| (f, (0, 0)));
        Some(SelfTest {
            dir,
            steps: script(),
            next: 0,
            shot_done: Arc::new(AtomicBool::new(false)),
            waiting_for_shot: false,
            held: Modifiers::NONE,
            ants_wait: None,
            filter_wait: None,
            gpu_wait: None,
            drag_timing: None,
            environment_checked: false,
            frame_check: None,
            settle: None,
            click_target: None,
            drag_anchor: None,
            digest,
        })
    }

    pub(crate) fn check_frame(&mut self, app: &App, ctx: &egui::Context) {
        if let Some(check) = self.frame_check.take() {
            check(app, ctx);
        }
    }

    pub(crate) fn environment_frame(&mut self, frame: &eframe::Frame, restore_menu: bool) {
        if !self.environment_checked {
            self.environment_checked = true;
            for (name, ok) in crate::environment::selftest_system_menu(frame, restore_menu) {
                check(name, ok, "native system menu");
            }
        }
    }

    /// Called before each frame: inject the next step's input.
    pub fn hook(app: &mut App, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(mut t) = app.selftest.take() else {
            return;
        };
        if t.next == 0 {
            ctx.add_plugin(ViewInput::default());
        }
        // The script owns the input: a real mouse, pen or keyboard used
        // while the test runs would mix into the injected drags and clicks
        // (one run failed that way: a real pointer position replaced the end
        // of a selection drag). Drop those events; the script sends its own,
        // modifier changes included.
        let before = raw.events.len();
        raw.events.retain(|e| {
            !matches!(
                e,
                Event::PointerMoved(_)
                    | Event::MouseMoved(_)
                    | Event::PointerButton { .. }
                    | Event::PointerGone
                    | Event::Touch { .. }
                    | Event::MouseWheel { .. }
                    | Event::Zoom(_)
                    | Event::Rotate(_)
                    | Event::Key { .. }
                    | Event::Text(_)
                    | Event::Ime(_)
                    | Event::ModifiersChanged(_)
                    | Event::WindowFocused(_)
                    | Event::Copy
                    | Event::Cut
                    | Event::Paste(_)
                    | Event::PasteImage(_)
                    | Event::MiddleClickPaste { .. }
            )
        });
        *DROPPED.lock().unwrap_or_else(|e| e.into_inner()) += before - raw.events.len();
        t.step(app, ctx, raw);
        app.selftest = Some(t);
        ctx.request_repaint();
    }

    pub(super) fn step(&mut self, app: &mut App, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some((last, max)) = &mut self.drag_timing {
            let now = std::time::Instant::now();
            *max = (*max).max(now - *last);
            *last = now;
        }
        if self.waiting_for_shot {
            if self.shot_done.load(Ordering::SeqCst) {
                self.waiting_for_shot = false;
                ctx.with_plugin(|p: &mut ViewInput| {
                    if p.capture_prefs {
                        check(
                            "tool preference screenshot includes floating viewport",
                            p.prefs_painted,
                            "native paint list",
                        );
                        p.capture_prefs = false;
                    }
                });
            } else {
                return;
            }
        }
        let Some(step) = self.steps.get(self.next) else {
            return;
        };
        // Skip while an AI call or a test client thread is running: the
        // document then changes at times that depend on thread scheduling.
        let client_running = MCP_TEST
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(_, t)| !t.is_finished());
        if let Some((file, last)) = &mut self.digest
            && !app.mcp_running()
            && !client_running
        {
            let key = (app.doc.editor.instance(), app.doc.editor.state_id());
            if key != *last {
                *last = key;
                use std::io::Write;
                let _ = writeln!(file, "{}	{}", self.next, digest(app.doc.editor.document()));
            }
        }
        self.next += 1;
        let floating = matches!(
            step,
            Step::ViewPen(_) | Step::ViewMouse(_) | Step::ViewKeys(_)
        );
        let reference = floating.then(|| &app.reference_views[0]);
        let area = reference.map_or(app.canvas_area, |r| r.area);
        let view = reference.map_or(app.view, |r| r.view);
        let prefs_id = egui::ViewportId::from_hash_of(("sumi-float", 4usize));
        let viewport = if matches!(step, Step::ToolPrefsClick | Step::ToolPrefsSensitivity(_)) {
            Some(prefs_id)
        } else if matches!(step, Step::FloatPencilClick) {
            Some(egui::ViewportId::from_hash_of(("sumi-float", 3usize)))
        } else {
            reference.map(|r| r.viewport_id())
        };
        let events_start = raw.events.len();
        let screen = |p: Pos2| {
            if matches!(step, Step::PadPen(_) | Step::PadMouse(..)) {
                app.scratch_pad.area.min + p.to_vec2() * app.metrics.scale
            } else {
                view.to_screen(area, p)
            }
        };
        let pen = |phase, p: Pos2, f: f32| Event::Touch {
            device_id: TouchDeviceId(1),
            id: TouchId(0),
            phase,
            pos: screen(p),
            force: Some(f),
        };
        let held = self.held;
        let button_mod = |p: Pos2, pressed, modifiers| Event::PointerButton {
            pos: screen(p),
            button: if let Step::PadMouse(_, button) = step {
                *button
            } else {
                PointerButton::Primary
            },
            pressed,
            modifiers,
        };
        let button = |p: Pos2, pressed| button_mod(p, pressed, held);
        match step {
            Step::CanvasDialogChoosePreset(name) => {
                let presets = &app.ui_cfg.canvas_presets;
                let index = presets.iter().position(|p| p.name == *name);
                check(
                    "CanvasDialog preset appears in the catalog",
                    index.is_some(),
                    name,
                );
                if let Some(index) = index {
                    self.steps.splice(
                        self.next..self.next,
                        [
                            Step::UiClick("nc-preset"),
                            Step::Wait,
                            Step::UiChoice("nc-preset", index, presets.len()),
                            Step::Wait,
                        ],
                    );
                }
            }
            Step::GridBox => {
                let steps = grid_box_steps(app);
                self.steps.splice(self.next..self.next, steps);
            }
            Step::GridGeometry(name, expected) => {
                let grid = app
                    .doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .ok()
                    .and_then(|l| l.grid.as_deref());
                let ok = grid.is_some_and(|g| {
                    let points = |g: &sumi_core::persgrid::PerspectiveGrid| {
                        g.corners
                            .into_iter()
                            .chain(g.opposite().into_iter().flatten())
                            .chain([g.red, g.anchor])
                            .map(|p| g.to_canvas(p))
                            .collect::<Vec<_>>()
                    };
                    let a = points(g);
                    let b = points(expected);
                    g.edit_valid()
                        && g.divisions == expected.divisions
                        && g.surface == expected.surface
                        && g.red_finite == expected.red_finite
                        && (g.angle - expected.angle).abs() < 1e-6
                        && a.len() == b.len()
                        && a.iter()
                            .zip(b)
                            .all(|(p, q)| (p[0] - q[0]).hypot(p[1] - q[1]) < 0.01)
                });
                check(name, ok, format!("{grid:?}"));
            }
            Step::ToolPrefsSensitivity(pressed) => {
                let m = app.metrics;
                let pos = pos2(
                    m.border + m.pad + 160.0 * m.scale,
                    m.title_h + m.pad + 100.0 * m.scale,
                );
                raw.events.extend([
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: *pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            Step::FloatPencilClick => {
                let rect = ctx.with_plugin(|p: &mut ViewInput| p.pencil_rect).flatten();
                check("detached pencil cell is present", rect.is_some(), "");
                if let Some(rect) = rect {
                    let pos = rect.center();
                    raw.events.push(Event::PointerMoved(pos));
                    for pressed in [true, false] {
                        raw.events.push(Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        });
                    }
                }
            }
            Step::ToolPrefsClick => {
                // Client coordinates of the density-assist checkbox in the native panel.
                let m = app.metrics;
                let pos = pos2(
                    m.border + m.pad + 7.0 * m.scale,
                    m.title_h + m.pad + 44.0 * m.scale,
                );
                raw.events.push(Event::PointerMoved(pos));
                for pressed in [true, false] {
                    raw.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            Step::Wait => {}
            Step::Settle => {
                let rect = ctx.content_rect();
                let s = self.settle.get_or_insert_with(|| Settle {
                    start: std::time::Instant::now(),
                    rect,
                    stable: 0,
                    frames: 0,
                    resized_at: 0,
                });
                s.frames += 1;
                if s.rect == rect {
                    s.stable += 1;
                } else {
                    s.rect = rect;
                    s.stable = 0;
                    s.resized_at = s.frames;
                }
                let waited = s.start.elapsed();
                if (s.stable < 8 || waited < std::time::Duration::from_millis(300))
                    && waited < std::time::Duration::from_secs(10)
                {
                    self.next -= 1;
                } else {
                    eprintln!(
                        "selftest: window settled after {} frames ({waited:?}), last resize at frame {}, {:?}",
                        s.frames,
                        s.resized_at,
                        rect.size()
                    );
                    self.settle = None;
                }
            }
            Step::McpLive => {
                let p = app.mcp_progress();
                if app.mcp_running()
                    && app.mcp.snapshots > stashed("mcp-snapshots") as usize
                    && p.completed >= 3
                    && p.completed < p.total
                {
                    check(
                        "MCP live snapshot before completion",
                        true,
                        format!("{}/{}", p.completed, p.total),
                    );
                    let layers = app.doc.editor.document().layers.len();
                    let tabs = app.doc_count();
                    check(
                        "MCP blocks direct user command",
                        app.apply(Command::AddLayer {
                            name: None,
                            above: None,
                            parent: None,
                        })
                        .is_none(),
                        "worker owns editor",
                    );
                    app.run_act(crate::app::Act::New, ctx);
                    app.run_act(crate::app::Act::NewLayer, ctx);
                    app.run_act(crate::app::Act::NewGrid(2), ctx);
                    app.run_act(crate::app::Act::NewGrid(3), ctx);
                    app.run_act(crate::app::Act::NewPerspectiveRuler(2), ctx);
                    app.run_act(crate::app::Act::GridSnap(2), ctx);
                    app.switch_doc(0);
                    check(
                        "MCP blocks editing menus and tab swap",
                        layers == app.doc.editor.document().layers.len()
                            && tabs == app.doc_count()
                            && app.active == stashed("mcp-live-tab") as usize,
                        "unchanged",
                    );
                    stash("mcp-zoom", app.view.zoom);
                    app.run_act(crate::app::Act::ZoomIn, ctx);
                    stash("mcp-partial-layers", layers as f32);
                } else if MCP_TEST
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|(start, t)| !t.is_finished() && start.elapsed().as_secs() < 30)
                {
                    self.next -= 1;
                } else {
                    check(
                        "MCP live snapshot before completion",
                        false,
                        "batch ended or timed out before a live snapshot",
                    );
                    app.stop_mcp();
                }
            }
            Step::McpWait => {
                let mut job = MCP_TEST.lock().unwrap();
                if let Some((started, thread)) = job.as_ref() {
                    if thread.is_finished() {
                        let (_, thread) = job.take().unwrap();
                        let result = thread
                            .join()
                            .unwrap_or_else(|_| Err("client panicked".into()));
                        check(
                            "MCP real transport client",
                            result.is_ok(),
                            format!("{result:?}"),
                        );
                    } else if started.elapsed() > std::time::Duration::from_secs(30) {
                        check("MCP client completed before timeout", false, "30 seconds");
                        job.take();
                    } else {
                        self.next -= 1;
                    }
                }
            }
            Step::Context(f) => f(app, ctx),
            Step::CancelFilterInFlight => {
                let active = app.filter.as_ref().is_some_and(|d| d.preview_pending())
                    && app.filter_worker_running();
                check(
                    "cancel while a filter calculation is outstanding",
                    active || untimed(),
                    "Escape",
                );
                for pressed in [true, false] {
                    raw.events.push(Event::Key {
                        key: Key::Escape,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            Step::WaitFilterWorker => {
                if app.filter_worker_running() {
                    self.next -= 1;
                }
            }
            Step::WaitGpu => {
                let start = self.gpu_wait.get_or_insert_with(std::time::Instant::now);
                if !app.gpu_display.starting() {
                    self.gpu_wait = None;
                } else if start.elapsed().as_secs() < 20 {
                    self.next -= 1;
                } else {
                    check("GPU pipelines compiled", false, "20 s timeout");
                    self.gpu_wait = None;
                }
            }
            Step::WaitTransform => {
                let start = self.filter_wait.get_or_insert_with(std::time::Instant::now);
                if app
                    .doc
                    .transform
                    .as_ref()
                    .is_none_or(|t| t.preview_settled())
                {
                    self.filter_wait = None;
                } else if start.elapsed().as_secs() < 20 {
                    self.next -= 1;
                } else {
                    check("transform preview caught up", false, "20 s timeout");
                    self.filter_wait = None;
                }
            }
            Step::WaitFilter => {
                let start = self.filter_wait.get_or_insert_with(std::time::Instant::now);
                if app.filter.as_ref().is_some_and(|d| d.preview_ready()) {
                    self.filter_wait = None;
                } else if start.elapsed().as_secs() < 20 {
                    self.next -= 1;
                } else {
                    check("current filter preview arrived", false, "20 s timeout");
                    self.filter_wait = None;
                }
            }
            Step::MeasureFilterDrag(true) => {
                self.drag_timing = Some((std::time::Instant::now(), Default::default()));
            }
            Step::MeasureFilterDrag(false) => {
                let (_, max) = self.drag_timing.take().unwrap();
                check(
                    "large blur drag max frame interval",
                    max <= std::time::Duration::from_millis(100) || untimed(),
                    format!("{max:?}"),
                );
            }
            Step::WaitAnts => {
                let start = self.ants_wait.get_or_insert_with(std::time::Instant::now);
                if app.doc.ants.poll() && start.elapsed() < std::time::Duration::from_secs(10) {
                    self.next -= 1;
                } else {
                    self.ants_wait = None;
                }
            }
            Step::Pen(evs) | Step::PadPen(evs) | Step::ViewPen(evs) | Step::WinTab(evs, _) => {
                // Same order egui-winit produces for Windows Ink.
                for e in evs {
                    match *e {
                        PenEvent::Down(p, f) => raw.events.extend([
                            pen(TouchPhase::Start, p, f),
                            Event::PointerMoved(screen(p)),
                            button(p, true),
                        ]),
                        PenEvent::Move(p, f) => {
                            raw.events.extend([
                                pen(TouchPhase::Move, p, f),
                                Event::PointerMoved(screen(p)),
                            ]);
                        }
                        PenEvent::Up(p) => raw.events.extend([
                            pen(TouchPhase::End, p, 0.0),
                            button(p, false),
                            Event::PointerGone,
                        ]),
                    }
                }
                if let Step::WinTab(_, eraser) = step {
                    // Native floating-window tests may leave OS focus on a
                    // closed child. The synthetic tablet owns root focus.
                    raw.viewports
                        .entry(egui::ViewportId::ROOT)
                        .or_default()
                        .focused = Some(true);
                    let packets = evs
                        .iter()
                        .map(|e| {
                            let (pressure, buttons) = match *e {
                                PenEvent::Down(_, force) | PenEvent::Move(_, force) => {
                                    (100 + (force * 1000.0).round() as u32, 1)
                                }
                                PenEvent::Up(_) => (100, 0),
                            };
                            crate::tablet::Packet {
                                pressure,
                                buttons,
                                cursor: if *eraser { 42 } else { 7 },
                                status: if *eraser { 0x10 } else { 0 },
                                ..Default::default()
                            }
                        })
                        .collect();
                    // Deliberately conflicting Ink force proves it cannot
                    // overwrite the selected backend in the canvas path.
                    for event in &mut raw.events {
                        if let Event::Touch { force, .. } = event {
                            *force = Some(1.0);
                        }
                    }
                    app.tablet.fake(packets);
                }
            }
            Step::Mouse(evs) | Step::PadMouse(evs, _) | Step::ViewMouse(evs) => {
                for e in evs {
                    match *e {
                        MouseEvent::Down(p) => raw
                            .events
                            .extend([Event::PointerMoved(screen(p)), button(p, true)]),
                        MouseEvent::DownMod(p, m) => raw
                            .events
                            .extend([Event::PointerMoved(screen(p)), button_mod(p, true, m)]),
                        MouseEvent::Move(p) => raw.events.push(Event::PointerMoved(screen(p))),
                        MouseEvent::Up(p) => raw.events.push(button(p, false)),
                        MouseEvent::Right(p) => {
                            raw.events.push(Event::PointerMoved(screen(p)));
                            for pressed in [true, false] {
                                raw.events.push(Event::PointerButton {
                                    pos: screen(p),
                                    button: PointerButton::Secondary,
                                    pressed,
                                    modifiers: Modifiers::NONE,
                                });
                            }
                        }
                    }
                }
            }
            Step::RevealToolOption(id) => {
                // A clipped widget still has a response. Position the docked column
                // within its normal scroll range before injecting the actual click.
                let scroll_id = egui::Id::unique("sumi-mid-scroll").with("track");
                if let (Some(target), Some(track)) =
                    (ctx.read_response(*id), ctx.read_response(scroll_id))
                {
                    let arrow = track.rect.width();
                    let top = track.rect.top() - arrow - app.metrics.pad;
                    let bottom = track.rect.bottom() + arrow;
                    let (offset, content) = app.selftest_tool_scroll();
                    *offset = (*offset + target.rect.center().y - (top + bottom) / 2.)
                        .clamp(0., (content - (bottom - top)).max(0.));
                }
            }
            Step::UiClick(_)
            | Step::DialogButton(..)
            | Step::UiNamedId(..)
            | Step::UiRightClick(_)
            | Step::ColorToggle(_)
            | Step::UiChoice(..)
            | Step::AssetPick(..)
            | Step::ToolCell(..)
            | Step::CustomShortcutRow
            | Step::RecoveryFixtureRow
            | Step::TextOptionClick(_) => {
                let (label, widget_id) = match step {
                    Step::DialogButton(dialog, index) => {
                        let area = egui::Id::unique((*dialog, "dialog"));
                        let id = egui::AreaState::load(ctx, area).map(|state| {
                            let x = state.rect().left() + app.metrics.border;
                            egui::Id::unique(("sumi-dlg-btn", x as i32, *index))
                        });
                        ("dialog footer button", id.unwrap_or(egui::Id::NULL))
                    }
                    Step::UiNamedId(label, id) => (*label, *id),
                    Step::AssetPick(AssetKind::Paper, _) => {
                        ("layer paper", egui::Id::unique("sumi-paper"))
                    }
                    Step::AssetPick(AssetKind::BrushTexture, _) => {
                        ("brush texture", egui::Id::unique(("sumi-shape", 1usize)))
                    }
                    Step::RecoveryFixtureRow => {
                        let file = recovery_fixture_file(app);
                        let row = app.recover.as_ref().and_then(|d| {
                            d.sessions
                                .iter()
                                .position(|s| s.file.as_ref() == Some(&file))
                        });
                        (
                            "recovery fixture row",
                            egui::Id::unique(("sumi-recover-row", row.expect("fixture is listed"))),
                        )
                    }
                    Step::CustomShortcutRow => (
                        "custom shortcut row",
                        egui::Id::unique((
                            "sumi-keys-row",
                            crate::keymap::actions().len() + app.tool.custom().unwrap(),
                        )),
                    ),
                    Step::ToolCell(set, cell) => (
                        "tool grid cell",
                        egui::Id::unique(("sumi-grid", *set, *cell)),
                    ),
                    // Match the two UiBuilder::id_salt scopes of the tool panel.
                    Step::TextOptionClick(id) => (
                        *id,
                        egui::ViewportId::ROOT
                            .root_ui_id()
                            .with(egui::IdSalt::new("sumi-mid"))
                            .with(egui::IdSalt::new("mcp-edit-lock"))
                            .with(*id),
                    ),
                    Step::ColorToggle(index) => (
                        "colour panel toggle",
                        egui::Id::unique(("sumi-color-toggle", *index)),
                    ),
                    Step::UiClick(id) | Step::UiRightClick(id) | Step::UiChoice(id, _, _) => {
                        (*id, egui::Id::unique(*id))
                    }
                    _ => unreachable!(),
                };
                let response = ctx.read_response(widget_id);
                if file_viewer::wait_for_row(step, response.is_some(), ctx) {
                    self.next -= 1;
                    return;
                }
                // Between frames `read_response` answers from the pass before
                // the last one, while egui hit-tests against the last one. A
                // widget that moved in between (window still resizing, a
                // panel that just opened) would be missed: click only once
                // it stood still for a frame.
                let seen = self.click_target.take().filter(|t| t.0 == widget_id);
                let moved = response.as_ref().is_some_and(|r| {
                    seen.is_none_or(|(_, rect, tries)| rect != r.rect && tries < 30)
                });
                if moved {
                    let tries = seen.map_or(0, |t| t.2 + 1);
                    self.click_target = response.as_ref().map(|r| (widget_id, r.rect, tries));
                    self.next -= 1;
                    return;
                }
                check("UI control is present", response.is_some(), label);
                if let Some(response) = response {
                    let choice = match step {
                        Step::UiChoice(_, index, count) => Some((*index, *count, 0.0)),
                        Step::AssetPick(kind, Some(name)) => {
                            let builtins: &[&str] = match kind {
                                AssetKind::Paper => &["【无质感】"],
                                AssetKind::BrushTexture => &["【无纹理】", "【图层纸张】"],
                                _ => unreachable!(),
                            };
                            let picker = app.assets.picker(builtins, &[(*kind, "")]);
                            let index = picker.index(*kind, name);
                            check(
                                "created texture is offered in the picker",
                                index.is_some(),
                                name,
                            );
                            let Some(index) = index else { return };
                            // The built-in rows end with one short separator.
                            let separator = (9.0 * app.metrics.scale).round();
                            Some((index - 1, picker.items.len() - 1, separator))
                        }
                        _ => None,
                    };
                    let pos = if let Some((index, count, separator)) = choice {
                        let row_h = (20.0 * app.metrics.scale).round();
                        let height = count as f32 * row_h + separator + 4.0;
                        let screen = ctx.content_rect();
                        let mut top = response.rect.max.y - 1.0;
                        if top + height > screen.max.y {
                            top = (response.rect.min.y - height + 1.0).max(screen.min.y);
                        }
                        pos2(
                            response.rect.center().x,
                            top + 2.0 + separator + row_h * (index as f32 + 0.5),
                        )
                    } else {
                        response.rect.center()
                    };
                    raw.events.push(Event::PointerMoved(pos));
                    for pressed in [true, false] {
                        raw.events.push(Event::PointerButton {
                            pos,
                            button: if matches!(step, Step::UiRightClick(_)) {
                                PointerButton::Secondary
                            } else {
                                PointerButton::Primary
                            },
                            pressed,
                            modifiers: Modifiers::NONE,
                        });
                    }
                }
            }
            Step::UiDrag(id, fraction, pressed) | Step::ShapeDrag(id, fraction, pressed) => {
                let widget_id = if matches!(step, Step::ShapeDrag(..)) {
                    egui::Id::unique(("shape", *id))
                } else if *id == "dialog-hue" || *id == "dialog-saturation" {
                    egui::Id::unique((
                        "color-dialog-bar",
                        if *id == "dialog-hue" { 3usize } else { 4usize },
                    ))
                } else {
                    egui::Id::unique(*id)
                };
                let response = ctx.read_response(widget_id);
                check("UI drag control is present", response.is_some(), id);
                if let Some(response) = response {
                    let rect = response.rect.shrink(2.0);
                    let pos = pos2(rect.left() + rect.width() * fraction, rect.center().y);
                    raw.events.push(Event::PointerMoved(pos));
                    if let Some(pressed) = pressed {
                        raw.events.push(Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed: *pressed,
                            modifiers: Modifiers::NONE,
                        });
                    }
                }
            }
            Step::UiDragV(id, dy, pressed) => {
                // a hover (no button, no offset) or a press finds the widget
                // again; hover first, or the press frame's pointer jump
                // counts as drag distance
                if *pressed == Some(true) || (pressed.is_none() && *dy == 0.0) {
                    let response = ctx.read_response(egui::Id::unique(*id));
                    check("UI drag control is present", response.is_some(), id);
                    self.drag_anchor = response.map(|r| r.rect.center());
                }
                if let Some(anchor) = self.drag_anchor {
                    let pos = anchor + egui::vec2(0.0, *dy);
                    raw.events.push(Event::PointerMoved(pos));
                    if let Some(pressed) = pressed {
                        raw.events.push(Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed: *pressed,
                            modifiers: Modifiers::NONE,
                        });
                    }
                }
            }
            Step::OpenMenu(key) => {
                // Menu mnemonics inspect the frame's held modifiers. Keep Alt
                // down until the next Hold step, unlike ordinary shortcut taps.
                raw.events.push(Event::ModifiersChanged(Modifiers::ALT));
                for pressed in [true, false] {
                    raw.events.push(Event::Key {
                        key: *key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::ALT,
                    });
                }
            }
            Step::Keys(keys) | Step::ViewKeys(keys) => {
                for &(key, modifiers) in keys {
                    raw.events.push(Event::ModifiersChanged(modifiers));
                    for pressed in [true, false] {
                        raw.events.push(Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers,
                        });
                    }
                    raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
                }
            }
            Step::Events(events) => {
                for event in events {
                    if matches!(event, Event::Copy | Event::Cut | Event::Paste(_)) {
                        // A failed text setup must never fall through to the
                        // canvas image clipboard or another focused TextEdit.
                        let inline = app.text_edit.is_some()
                            && ctx.memory(|m| m.has_focus(egui::Id::unique("canvas-text-input")));
                        check("Text clipboard event has an inline target", inline, "");
                        if !inline {
                            continue;
                        }
                    }
                    raw.events.push(event.clone());
                }
            }
            Step::Hold(m) => {
                self.held = *m;
                raw.events.push(Event::ModifiersChanged(*m));
            }
            Step::Do(f) => f(app),
            Step::FrameCheck(f) => self.frame_check = Some(*f),
            Step::Screenshot(_) | Step::ToolPrefsScreenshot => {
                let name = match step {
                    Step::Screenshot(name) => *name,
                    _ => {
                        ctx.with_plugin(|p: &mut ViewInput| p.capture_prefs = true)
                            .unwrap();
                        "tool-prefs.png"
                    }
                };
                let path = self.dir.join(name);
                let done = self.shot_done.clone();
                done.store(false, Ordering::SeqCst);
                self.waiting_for_shot = true;
                ctx.request_screenshot(move |img| {
                    let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let ok = io::encode_png(&bytes, img.size[0] as u32, img.size[1] as u32)
                        .map(|png| std::fs::write(&path, png).is_ok())
                        .unwrap_or(false);
                    eprintln!(
                        "selftest: window screenshot {} {}",
                        path.display(),
                        if ok { "saved" } else { "FAILED" }
                    );
                    done.store(true, Ordering::SeqCst);
                });
            }
            Step::Finish => {
                ctx.input(|i| {
                    let vp = i.viewport();
                    println!(
                        "selftest: pixels_per_point={} monitor={:?} inner={:?} maximized={:?} canvas_area={:?}",
                        i.pixels_per_point(),
                        vp.monitor_size,
                        vp.inner_rect.map(|r| r.size()),
                        vp.maximized,
                        app.canvas_area.size(),
                    );
                });
                let doc = app.doc.editor.document();
                let path = self.dir.join("canvas.png");
                let saved = io::write_png(doc, &path).is_ok();
                println!(
                    "selftest: canvas {}x{} saved={saved}",
                    doc.width, doc.height
                );
                for l in doc.layer_infos() {
                    println!(
                        "selftest: layer {} {:?} tiles={} opacity={}",
                        l.id, l.name, l.tiles, l.opacity
                    );
                }
                println!(
                    "selftest: undo={:?} redo={:?} status={:?}",
                    app.doc.editor.undo_label(),
                    app.doc.editor.redo_label(),
                    app.status
                );
                let failures = FAILURES.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let passed = *PASSED.lock().unwrap_or_else(|e| e.into_inner());
                let dropped = *DROPPED.lock().unwrap_or_else(|e| e.into_inner());
                println!("selftest: real input events ignored={dropped}");
                if !failures.is_empty() {
                    for f in &failures {
                        eprintln!("selftest: FAILED {f}");
                    }
                    eprintln!("selftest: {} CHECK(S) FAILED", failures.len());
                }
                println!("selftest: checks passed={passed} failed={}", failures.len());
                if !failures.is_empty() {
                    std::process::exit(1);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if let Some(viewport) = viewport {
            let events = raw.events.split_off(events_start);
            ctx.with_plugin(|p: &mut ViewInput| {
                check(
                    "floating input consumed before next batch",
                    p.pending.is_none(),
                    "",
                );
                p.pending = Some((viewport, events));
            })
            .expect("selftest viewport input plugin");
            ctx.request_repaint_of(viewport);
        }
    }
}

/// `SUMI_SELFTEST_UNTIMED`: the machine draws with its processor alone, so
/// the two checks that depend on its speed say nothing about the program.
fn untimed() -> bool {
    std::env::var_os("SUMI_SELFTEST_UNTIMED").is_some()
}
