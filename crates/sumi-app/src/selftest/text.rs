use super::*;

/// Exercise text creation, editing and movement through the window tools.
pub(super) fn text_tools(s: &mut Vec<Step>) {
    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        command: true,
        ..NONE
    };
    fn content(app: &App) -> String {
        app.doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .ok()
            .and_then(|l| l.text.as_ref())
            .map_or_else(String::new, |t| t.plain_text())
    }
    s.push(Step::Do(|app| {
        app.set_canvas_tool(CanvasTool::Text);
        app.text_defaults.size = 24.0;
        app.color = Color([255, 0, 0]);
        stash("text-before", app.doc.editor.state_id() as f32);
        stash(
            "text-layers",
            app.doc.editor.document().layer_infos().len() as f32,
        );
    }));
    click(s, pos2(100.0, 100.0), NONE);
    s.push(Step::Do(|app| {
        check(
            "Text blank click starts inline without a layer",
            app.text_edit.is_some() && app.doc.editor.state_id() == stashed("text-before") as u64,
            "",
        );
    }));
    s.push(Step::Events(vec![Event::Text("abcd".into())]));
    s.push(Step::Do(|app| {
        check(
            "Text input creates a rendered layer",
            content(app) == "abcd"
                && app
                    .doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .is_ok_and(|l| !l.tiles.is_empty()),
            content(app),
        );
    }));
    s.push(Step::Do(|app| app.new_reference_view()));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        stash("text-floating-state", app.doc.editor.state_id() as f32);
        ctx.with_plugin(|p: &mut ViewInput| {
            p.focused = Some(app.reference_views[0].viewport_id());
        });
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        check(
            "Text floating view has injected keyboard focus",
            ctx.input_for(app.reference_views[0].viewport_id(), |i| i.focused),
            "scripted viewport focus",
        );
    }));
    s.push(Step::ViewKeys(vec![
        (Key::B, NONE),
        (Key::Z, CTRL),
        (Key::Escape, NONE),
        (Key::Enter, CTRL),
    ]));
    s.push(Step::Context(|app, ctx| {
        check(
            "Floating keys preserve main text edit and block shortcuts",
            app.text_edit
                .as_ref()
                .is_some_and(|e| e.plain_text() == "abcd")
                && app.tool.canvas() == Some(CanvasTool::Text)
                && app.doc.editor.state_id() == stashed("text-floating-state") as u64,
            content(app),
        );
        ctx.with_plugin(|p: &mut ViewInput| p.focused = None);
        ctx.send_viewport_cmd_to(
            app.reference_views[0].viewport_id(),
            egui::ViewportCommand::Close,
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: "中文".into(),
        active_range_chars: Some(0..2),
    })]));
    s.push(Step::Do(|app| {
        check(
            "IME preedit leaves document unchanged",
            content(app) == "abcd",
            content(app),
        );
    }));
    s.push(Step::FrameCheck(|app, ctx| {
        let ime = ctx.output(|o| o.ime);
        check(
            "Inline text enables native IME",
            ime.is_some(),
            format!("{ime:?}"),
        );
        let mut t = (**app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap())
        .clone();
        t.runs[0].text.push_str("中文");
        let carets = sumi_core::text::caret_positions(&t);
        let caret = carets.last().unwrap().map(|p| {
            app.view
                .to_screen(app.canvas_area, pos2(p[0] as f32, p[1] as f32))
        });
        check(
            "IME candidate rectangle follows preedit cursor",
            ime.is_some_and(|i| {
                i.cursor_rect
                    .center()
                    .distance(egui::Rect::from_two_pos(caret[0], caret[1]).center())
                    < 1.0
            }),
            "",
        );
    }));
    s.push(Step::Screenshot("text-ime.png"));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Commit(
        "中文".into(),
    ))]));
    s.push(Step::Do(|app| {
        check(
            "IME commit inserts Chinese",
            content(app) == "abcd中文",
            content(app),
        );
    }));
    keys(s, Key::ArrowLeft, NONE);
    keys(s, Key::ArrowLeft, NONE);
    keys(s, Key::Backspace, NONE);
    s.push(Step::Do(|app| {
        check(
            "Text backspace deletes in middle",
            content(app) == "abc中文",
            content(app),
        );
    }));
    keys(s, Key::ArrowLeft, Modifiers::SHIFT);
    s.push(Step::Events(vec![Event::Text("X".into())]));
    s.push(Step::Do(|app| {
        check(
            "Text typing replaces selection",
            content(app) == "abX中文",
            content(app),
        );
    }));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: "拼音".into(),
        active_range_chars: Some(0..2),
    })]));
    s.push(Step::Screenshot("text-ime-middle.png"));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: String::new(),
        active_range_chars: None,
    })]));
    keys(s, Key::End, NONE);
    keys(s, Key::Enter, NONE);
    s.push(Step::Events(vec![
        Event::Key {
            key: Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: NONE,
        },
        Event::Text("B".into()),
        Event::Key {
            key: Key::B,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: NONE,
        },
    ]));
    keys(s, Key::Z, CTRL);
    keys(s, Key::Y, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Text Enter inserts newline and B stays in text tool",
            content(app) == "abX中文\nB" && app.tool.canvas() == Some(CanvasTool::Text),
            content(app),
        );
        check(
            "Text editing blocks document undo and redo",
            app.text_edit.is_some() && content(app) == "abX中文\nB",
            "",
        );
    }));
    s.push(Step::Do(|app| {
        stash("text-view-zoom", app.view.zoom);
        stash("text-view-angle", app.view.angle);
        stash("text-view-mirror", if app.view.mirror { 1.0 } else { 0.0 });
        stash("text-view-offset-x", app.view.offset.x);
        stash("text-view-offset-y", app.view.offset.y);
        app.view.zoom = 1.25;
        app.view.angle = 0.4;
        app.view.mirror = true;
        app.view.center_on(app.canvas_area, pos2(100.0, 100.0));
        app.text_defaults.vertical = true;
    }));
    keys(s, Key::ArrowUp, Modifiers::SHIFT);
    s.push(Step::FrameCheck(|app, ctx| {
        let t = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap();
        let carets = sumi_core::text::caret_positions(t);
        let i = app.text_edit.as_ref().unwrap().caret;
        let caret = carets[i].map(|p| {
            app.view
                .to_screen(app.canvas_area, pos2(p[0] as f32, p[1] as f32))
        });
        let expected = egui::Rect::from_two_pos(caret[0], caret[1]).expand(0.5);
        check(
            "Vertical IME caret follows zoom rotation and mirror",
            t.vertical && ctx.output(|o| o.ime.is_some_and(|ime| ime.cursor_rect == expected)),
            "",
        );
    }));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: "拼音".into(),
        active_range_chars: Some(0..2),
    })]));
    s.push(Step::Screenshot("text-vertical.png"));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: String::new(),
        active_range_chars: None,
    })]));
    s.push(Step::Do(|app| {
        app.view.zoom = stashed("text-view-zoom");
        app.view.angle = stashed("text-view-angle");
        app.view.mirror = stashed("text-view-mirror") != 0.0;
        app.view.offset = egui::vec2(stashed("text-view-offset-x"), stashed("text-view-offset-y"));
        app.text_defaults.vertical = false;
    }));
    keys(s, Key::End, CTRL);
    keys(s, Key::Home, NONE);
    keys(s, Key::ArrowUp, NONE);
    keys(s, Key::End, Modifiers::SHIFT);
    s.push(Step::Do(|app| app.text_clip_probe = None));
    s.push(Step::Events(vec![Event::Copy]));
    s.push(Step::Do(|app| {
        check(
            "Text Copy captures selected characters without deleting",
            app.text_clip_probe.take().as_deref() == Some("abX中文")
                && content(app) == "abX中文\nB",
            content(app),
        );
    }));
    s.push(Step::Events(vec![Event::Cut]));
    s.push(Step::Do(|app| {
        check(
            "Text Cut uses selected characters",
            app.text_clip_probe.take().as_deref() == Some("abX中文") && content(app) == "\nB",
            content(app),
        );
    }));
    s.push(Step::Events(vec![Event::Paste("abX中文".into())]));
    keys(s, Key::End, CTRL);
    s.push(Step::Screenshot("text-inline.png"));
    s.push(Step::Wait);
    keys(s, Key::Enter, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Ctrl Enter commits inline text",
            app.text_edit.is_none() && content(app) == "abX中文\nB",
            content(app),
        );
    }));
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Text creation and all changes undo in one step",
            app.doc.editor.state_id() == stashed("text-before") as u64
                && app.doc.editor.document().layer_infos().len() == stashed("text-layers") as usize,
            "",
        );
        // Cancellation must not create a redo branch.
        app.doc.editor.clear_redo();
    }));
    click(s, pos2(100.0, 100.0), NONE);
    s.push(Step::Events(vec![Event::Text("取消🙂文字".into())]));
    keys(s, Key::Escape, NONE);
    s.push(Step::Do(|app| {
        check(
            "Text Escape restores document and history without redo",
            app.text_edit.is_none()
                && app.doc.editor.state_id() == stashed("text-before") as u64
                && !app.doc.editor.can_redo()
                && app.doc.editor.document().layer_infos().len() == stashed("text-layers") as usize,
            "",
        );
    }));
    click(s, pos2(100.0, 100.0), NONE);
    s.push(Step::Events(vec![Event::Text("中文".into())]));
    keys(s, Key::A, CTRL);
    keys(s, Key::Delete, NONE);
    keys(s, Key::Enter, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Empty new text removes layer and history",
            app.doc.editor.state_id() == stashed("text-before") as u64
                && !app.doc.editor.can_redo()
                && app.doc.editor.document().layer_infos().len() == stashed("text-layers") as usize,
            "",
        );
    }));
    click(s, pos2(100.0, 100.0), NONE);
    s.push(Step::Events(vec![Event::Text("Hello\n文字".into())]));
    keys(s, Key::Enter, CTRL);
    s.push(Step::Do(|app| {
        app.color = Color([0, 0, 255]);
        stash("text-existing", app.doc.editor.state_id() as f32);
    }));
    click(s, pos2(114.0, 110.0), NONE);
    s.push(Step::Do(|app| {
        check(
            "Text click finds nearby existing character boundary",
            app.text_edit
                .as_ref()
                .is_some_and(|e| e.plain_text() == "Hello\n文字" && e.caret == 1),
            format!("caret={:?}", app.text_edit.as_ref().map(|e| e.caret)),
        );
        app.text_defaults.size = 48.0;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        // Like SAI: without a selection a panel change leaves the text alone
        // and applies to what is typed next.
        check(
            "Text options without a selection leave the text and history alone",
            app.doc.editor.state_id() == stashed("text-existing") as u64 && app.text_edit.is_some(),
            "",
        );
    }));
    s.push(Step::Events(vec![Event::Text("Z".into())]));
    s.push(Step::Do(|app| {
        let t = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap();
        let red = Color([255, 0, 0]);
        check(
            "Typed text takes the panel size and the neighbour's color",
            t.runs.len() == 3
                && t.runs[0].text == "H"
                && (t.runs[1].text.as_str(), t.runs[1].size) == ("Z", 48.0)
                && t.runs[2].size == t.runs[0].size
                && t.runs[0].size != 48.0
                && t.runs.iter().all(|r| r.color == red),
            format!(
                "{:?}",
                t.runs
                    .iter()
                    .map(|r| (r.text.as_str(), r.size, r.color))
                    .collect::<Vec<_>>()
            ),
        );
        app.set_brush_tool(ToolKind::Pencil);
        check("Switch tool commits text", app.text_edit.is_none(), "");
        app.undo();
        check(
            "Undo restores text options",
            app.doc.editor.state_id() == stashed("text-existing") as u64,
            "",
        );
        app.set_canvas_tool(CanvasTool::Text);
    }));
    drag(s, pos2(110.0, 110.0), pos2(150.0, 140.0), CTRL, 4);
    s.push(Step::Do(|app| {
        let t = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap();
        check(
            "Ctrl drag moves text",
            (t.origin[0] - 140.0).abs() < 0.1 && (t.origin[1] - 130.0).abs() < 0.1,
            format!("{:?}", t.origin),
        );
        app.undo();
        check(
            "Text drag is one undo step",
            app.doc.editor.state_id() == stashed("text-existing") as u64,
            "",
        );
    }));
    click(s, pos2(114.0, 110.0), NONE);
    keys(s, Key::A, CTRL);
    keys(s, Key::Delete, NONE);
    keys(s, Key::Enter, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Empty existing text retains text layer per SetText",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .is_ok_and(|l| {
                    l.text.as_ref().is_some_and(|t| t.plain_text().is_empty()) && l.tiles.is_empty()
                }),
            "",
        );
        app.undo();
    }));
    click(s, pos2(114.0, 110.0), NONE);
    s.push(Step::Events(vec![Event::Text("中文".into())]));
    keys(s, Key::Escape, NONE);
    s.push(Step::Do(|app| {
        check(
            "Cancel existing text restores exact content",
            content(app) == "Hello\n文字"
                && app.doc.editor.state_id() == stashed("text-existing") as u64
                && !app.doc.editor.can_redo(),
            content(app),
        );
    }));
    for during_paint in [false, true] {
        click(s, pos2(114.0, 110.0), NONE);
        s.push(Step::Events(vec![Event::Text("F".into())]));
        s.push(Step::Do(if during_paint {
            |app| app.selftest_text_focus(true)
        } else {
            |app| app.selftest_text_focus(false)
        }));
        s.push(Step::Do(|app| {
            check(
                "Text focus handoff retains committed content",
                content(app) == "HFello\n文字",
                content(app),
            );
            app.undo();
            check(
                "Text focus handoff commits one undo step",
                app.doc.editor.state_id() == stashed("text-existing") as u64,
                "",
            );
        }));
    }
    click(s, pos2(114.0, 110.0), NONE);
    s.push(Step::Events(vec![Event::Text("L".into())]));
    s.push(Step::Do(|app| {
        let text_layer = app.doc.active_layer;
        let other = app
            .doc
            .editor
            .document()
            .layer_infos()
            .iter()
            .find(|l| l.id != text_layer)
            .unwrap()
            .id;
        app.set_active(other, false);
        check(
            "Switch layer commits inline edit",
            app.text_edit.is_none(),
            "",
        );
        app.undo();
        app.set_active(text_layer, false);
    }));
    click(s, pos2(114.0, 110.0), NONE);
    s.push(Step::Events(vec![Event::Text("D".into())]));
    s.push(Step::Do(|app| {
        let active = app.active;
        let text_layer = app.doc.active_layer;
        app.new_document(64, 64, false);
        check(
            "New canvas commits inline edit before swapping",
            app.text_edit.is_none(),
            "",
        );
        app.request_close_doc(app.active);
        app.switch_doc(active);
        app.set_active(text_layer, false);
        check(
            "Returning to canvas retains committed text",
            content(app) == "HDello\n文字",
            content(app),
        );
        app.undo();
    }));
    s.push(Step::Do(|app| {
        app.apply(Command::SetLayer {
            layer: app.doc.active_layer,
            name: None,
            opacity: None,
            visible: None,
            blend: None,
            clipping: None,
            pass_through: None,
            locks: Some(sumi_core::Locks {
                paint: true,
                ..Default::default()
            }),
            selection_source: None,
        });
    }));
    click(s, pos2(114.0, 110.0), NONE);
    s.push(Step::Do(|app| {
        // Like SAI: the painting lock keeps the text tool out of the layer.
        check(
            "Paint-locked text is not opened for editing",
            content(app) == "Hello\n文字" && app.text_edit.is_none() && app.status.contains("锁定"),
            app.status.clone(),
        );
    }));
    keys(s, Key::Escape, NONE);
    s.push(Step::Do(|app| {
        app.undo();
    }));
    click(s, pos2(114.0, 110.0), NONE);
    click(s, pos2(800.0, 500.0), NONE);
    s.push(Step::Do(|app| {
        check(
            "Click outside text commits without starting another session",
            app.text_edit.is_none(),
            "",
        );
        app.undo();
        app.set_brush_tool(ToolKind::Pencil);
    }));
}

/// Preserve per-character styles through real inline input and panel clicks.
pub(super) fn text_run_tools(s: &mut Vec<Step>) {
    use sumi_core::text::TextRun;
    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        command: true,
        ..NONE
    };
    fn original() -> Vec<TextRun> {
        [
            ("AAA", 24.0, Color::BLACK, false, false),
            ("BBB", 36.0, Color([255, 0, 0]), true, false),
            ("CCC", 24.0, Color([0, 0, 255]), false, true),
        ]
        .into_iter()
        .map(|(text, size, color, bold, italic)| TextRun {
            text: text.into(),
            font: "Microsoft YaHei".into(),
            size,
            color,
            bold,
            italic,
        })
        .collect()
    }
    fn runs(app: &App) -> &[TextRun] {
        &app.doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap()
            .runs
    }
    fn position(s: &mut Vec<Step>, index: usize) {
        keys(s, Key::Home, CTRL);
        for _ in 0..index {
            keys(s, Key::ArrowRight, NONE);
        }
    }
    s.push(Step::Do(|app| {
        app.set_canvas_tool(CanvasTool::Text);
        let first = original().remove(0);
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddTextLayer {
            name: Some("多段文字自测".into()),
            above: Some(app.doc.active_layer),
            parent: None,
            x: 100.0,
            y: 100.0,
            text: first.text,
            font: first.font,
            size: first.size,
            color: first.color,
            bold: first.bold,
            italic: first.italic,
            vertical: false,
        }) else {
            panic!("text run selftest layer")
        };
        app.set_active(layer, false);
        app.apply(Command::SetText {
            layer,
            runs: Some(original()),
            text: None,
            font: None,
            size: None,
            color: None,
            bold: None,
            italic: None,
            vertical: None,
            hinted: None,
            x: None,
            y: None,
        });
        stash("text-runs-original", app.doc.editor.state_id() as f32);
    }));
    if sumi_core::text::system_fonts()
        .iter()
        .any(|name| name == "Microsoft YaHei")
    {
        click(s, pos2(100.0, 110.0), NONE);
        keys(s, Key::A, CTRL);
        s.push(Step::Events(vec![Event::Text("「".into())]));
        s.push(Step::TextOptionClick("竖排"));
        s.push(Step::Do(|app| {
            let layer = app
                .doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap();
            let ink = sumi_core::selection::content_bounds(&layer.tiles);
            check(
                "Vertical text option renders the typed corner bracket wider than tall",
                layer
                    .text
                    .as_ref()
                    .is_some_and(|t| t.vertical && t.plain_text() == "「")
                    && ink.is_some_and(|(x0, y0, x1, y1)| x1 - x0 > y1 - y0),
                format!("ink={ink:?}"),
            );
        }));
        keys(s, Key::Escape, NONE);
    } else {
        eprintln!("Skipping vertical bracket check: Microsoft YaHei is not installed");
    }
    click(s, pos2(100.0, 110.0), NONE);
    position(s, 4);
    s.push(Step::Events(vec![Event::Text("X".into())]));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[1].text = "BXBB".into();
        check(
            "Mixed text insertion inherits middle run",
            runs(app) == expected,
            format!("{:?}", runs(app)),
        );
    }));
    position(s, 3);
    keys(s, Key::Backspace, NONE);
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA".into();
        expected[1].text = "BXBB".into();
        check(
            "Mixed text boundary backspace preserves next run",
            runs(app) == expected,
            format!("{:?}", runs(app)),
        );
    }));
    position(s, 5);
    for _ in 0..3 {
        keys(s, Key::ArrowRight, Modifiers::SHIFT);
    }
    s.push(Step::Do(|app| {
        check(
            "Mixed selection panel follows first selected character",
            app.text_defaults.size == 36.0 && app.text_defaults.bold && !app.text_defaults.italic,
            "",
        );
    }));
    s.push(Step::TextOptionClick("粗体"));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA".into();
        expected[1].text = "BXB".into();
        let mut tail = expected[1].clone();
        tail.text = "B".into();
        tail.bold = false;
        expected.insert(2, tail);
        check(
            "Mixed selection bold click splits only selected styles",
            runs(app) == expected,
            format!("{:?}", runs(app)),
        );
    }));
    // Toggle back: the red boundary merges and the blue selection splits.
    s.push(Step::TextOptionClick("粗体"));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA".into();
        expected[1].text = "BXBB".into();
        expected[2].text = "CC".into();
        expected[2].bold = true;
        let mut tail = original().remove(2);
        tail.text = "C".into();
        expected.push(tail);
        check(
            "Mixed selection bold click merges matching neighbors",
            runs(app) == expected,
            format!("{:?}", runs(app)),
        );
        stash("text-runs-styled", app.doc.editor.state_id() as f32);
    }));
    keys(s, Key::End, NONE);
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA".into();
        expected[1].text = "BXBB".into();
        expected[2].text = "CC".into();
        expected[2].bold = true;
        let mut tail = original().remove(2);
        tail.text = "C".into();
        expected.push(tail);
        check(
            "Mixed caret panel follows blue italic style without editing",
            app.text_defaults.size == 24.0
                && app.text_defaults.italic
                && !app.text_defaults.bold
                && runs(app) == expected
                && app.doc.editor.state_id() == stashed("text-runs-styled") as u64
                && app
                    .doc
                    .editor
                    .steps_to(stashed("text-runs-original") as u64)
                    == Some(-1),
            "",
        );
    }));
    keys(s, Key::Enter, CTRL);
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Mixed text session undoes to exact original runs",
            app.text_edit.is_none()
                && runs(app) == original()
                && app.doc.editor.state_id() == stashed("text-runs-original") as u64,
            "",
        );
    }));
    click(s, pos2(100.0, 110.0), NONE);
    keys(s, Key::Enter, CTRL);
    s.push(Step::Do(|app| {
        check(
            "Mixed text unchanged commit preserves history and redo",
            app.text_edit.is_none()
                && runs(app) == original()
                && app.doc.editor.state_id() == stashed("text-runs-original") as u64
                && app.doc.editor.steps_to(stashed("text-runs-styled") as u64) == Some(1),
            "",
        );
    }));
    click(s, pos2(100.0, 110.0), NONE);
    position(s, 0);
    s.push(Step::Events(vec![Event::Text("🙂".into())]));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "🙂AAA".into();
        check(
            "Mixed text start inherits following style and counts scalars",
            runs(app) == expected && app.text_edit.as_ref().is_some_and(|e| e.caret == 1),
            "",
        );
    }));
    keys(s, Key::Backspace, NONE);
    position(s, 5);
    s.push(Step::Do(|app| {
        stash("text-runs-preedit", app.doc.editor.state_id() as f32)
    }));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Preedit {
        text: "中".into(),
        active_range_chars: Some(0..1),
    })]));
    s.push(Step::FrameCheck(|app, ctx| {
        let source = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap();
        let mut preview = (**source).clone();
        preview.origin = sumi_core::text::caret_positions(source)[5][0];
        let mut run = original().remove(1);
        run.text = "中".into();
        preview.runs = vec![run];
        let carets = sumi_core::text::caret_positions(&preview);
        let expected = carets[1].map(|p| {
            app.view
                .to_screen(app.canvas_area, pos2(p[0] as f32, p[1] as f32))
        });
        check(
            "Mixed IME preview uses caret style without editing document",
            ctx.output(|o| {
                o.ime.is_some_and(|i| {
                    i.cursor_rect == egui::Rect::from_two_pos(expected[0], expected[1]).expand(0.5)
                })
            }) && runs(app) == original()
                && app.doc.editor.state_id() == stashed("text-runs-preedit") as u64,
            "",
        );
    }));
    s.push(Step::Events(vec![Event::Ime(egui::ImeEvent::Commit(
        "中".into(),
    ))]));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[1].text = "BB中B".into();
        check(
            "Mixed IME commit inherits red bold style",
            runs(app) == expected,
            "",
        );
    }));
    position(s, 2);
    for _ in 0..3 {
        keys(s, Key::ArrowRight, Modifiers::SHIFT);
    }
    s.push(Step::Events(vec![Event::Paste("🙂Z".into())]));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA🙂Z".into();
        expected[1].text = "中B".into();
        check(
            "Mixed pasted replacement inherits first selected style",
            runs(app) == expected && app.text_edit.as_ref().is_some_and(|e| e.caret == 4),
            "",
        );
    }));
    keys(s, Key::Delete, NONE);
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA🙂Z".into();
        expected[1].text = "B".into();
        check(
            "Mixed forward delete preserves surviving styles",
            runs(app) == expected,
            "",
        );
    }));
    s.push(Step::TextOptionClick("斜体"));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA🙂Z".into();
        expected[1].text = "B".into();
        check(
            "Mixed panel without selection leaves the text alone",
            runs(app) == expected,
            format!("{:?}", runs(app)),
        );
    }));
    s.push(Step::Events(vec![Event::Text("q".into())]));
    s.push(Step::Do(|app| {
        let mut expected = original();
        expected[0].text = "AA🙂Z".into();
        expected[1].text = "B".into();
        let mut typed = expected[0].clone();
        typed.text = "q".into();
        typed.italic = true;
        expected.insert(1, typed);
        check(
            "Mixed panel without selection styles what is typed next",
            runs(app) == expected,
            format!("{:?}", runs(app)),
        );
    }));
    keys(s, Key::Escape, NONE);
    s.push(Step::Do(|app| {
        check(
            "Mixed cancellation restores exact original runs and history",
            runs(app) == original()
                && app.doc.editor.state_id() == stashed("text-runs-original") as u64
                && !app.doc.editor.can_redo(),
            "",
        );
        app.undo();
        app.undo();
        app.set_brush_tool(ToolKind::Pencil);
    }));
}
