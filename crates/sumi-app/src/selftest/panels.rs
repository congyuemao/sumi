use super::*;

pub(super) fn brush_size_list(s: &mut Vec<Step>) {
    use crate::app::Act;
    s.push(Step::Do(|app| {
        app.new_document(48, 48, false);
        app.set_brush_tool(ToolKind::Pencil);
        app.ui_cfg.show_color = false;
        app.ui_cfg.show_tools = true;
        app.ui_cfg.show_all_panels = true;
        app.ui_cfg.size_numbers_only = false;
        app.ui_cfg.size_list_on_top = false;
    }));
    s.push(Step::FrameCheck(|_, ctx| {
        let first = ctx.read_response(egui::Id::unique(("sumi-size-cell", 0usize)));
        let size = ctx.read_response(egui::Id::unique("sumi-size"));
        check(
            "size list starts below brush parameters",
            first
                .as_ref()
                .zip(size.as_ref())
                .is_some_and(|(a, b)| a.rect.top() > b.rect.bottom()),
            "first size / size slider",
        );
        if let Some(first) = first {
            stash("size-dot-height", first.rect.height());
        }
    }));
    s.push(Step::Context(|app, ctx| {
        app.run_act(Act::SizeListOnTop, ctx);
        app.run_act(Act::SizeNumbersOnly, ctx);
    }));
    s.push(Step::FrameCheck(|_, ctx| {
        let first = ctx.read_response(egui::Id::unique(("sumi-size-cell", 0usize)));
        let size = ctx.read_response(egui::Id::unique("sumi-size"));
        check(
            "upper size list precedes brush parameters",
            first
                .as_ref()
                .zip(size.as_ref())
                .is_some_and(|(a, b)| a.rect.bottom() < b.rect.top()),
            "first size / size slider",
        );
        check(
            "numeric sizes use compact rows",
            first.is_some_and(|r| r.rect.height() < stashed("size-dot-height")),
            "row height",
        );
    }));
    s.push(Step::UiNamedId(
        "upper numeric brush size",
        egui::Id::unique(("sumi-size-cell", 4usize)),
    ));
    s.push(Step::Context(|app, ctx| {
        check(
            "upper numeric size cell selects 2 px",
            app.brush().size == 2.0,
            app.brush().size,
        );
        app.run_act(Act::SizeListOnTop, ctx);
        app.run_act(Act::SizeNumbersOnly, ctx);
    }));
}

pub(super) fn close_all_views(s: &mut Vec<Step>) {
    use crate::app::{Act, Pending};
    s.push(Step::Context(|app, ctx| {
        // The preceding tests have finished using their documents.
        for index in 0..app.doc_count() {
            app.switch_doc(index);
            app.mark_saved();
        }
        app.new_document(19, 23, false);
        app.new_layer();
        app.run_act(Act::NewView, ctx);
        app.new_document(32, 24, false);
        app.run_act(Act::NewView, ctx);
        let count = app.doc_count();
        app.run_act(Act::CloseAllViews, ctx);
        check(
            "batch close advances to the last view of a dirty canvas",
            app.doc_count() + 1 == count
                && app.doc.editor.document().width == 19
                && matches!(app.unsaved, Some(Pending::CloseAllViews)),
            app.doc_count(),
        );
    }));
    s.push(Step::Wait);
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        check(
            "cancel stops batch close at the unsaved canvas",
            app.modified() && app.doc.editor.document().width == 19 && app.unsaved.is_none(),
            app.doc_count(),
        );
        app.run_act(Act::CloseAllViews, ctx);
    }));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-unsaved", 1));
    s.push(Step::Do(|app| {
        check(
            "batch close removes all old tabs and floating canvas views",
            app.doc_count() == 1
                && app.reference_views.is_empty()
                && !app.modified()
                && app.doc.editor.document().width == 1600
                && app.unsaved.is_none(),
            app.doc_count(),
        );
    }));
}

pub(super) fn recovery_fixture_file(app: &App) -> PathBuf {
    app.session_dir()
        .expect("active test session")
        .join("恢复测试.sai2")
}

pub(super) fn color_panel(s: &mut Vec<Step>) {
    use crate::app::Act;
    use crate::ui::config::{HsvMode, SwatchSize, UiConfig};
    const INK: Color = Color([0xc8, 0x62, 0x30]);

    s.push(Step::UiClick("sumi-fg-color"));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-color-hex"));
    s.push(Step::Keys(vec![(Key::A, Modifiers::COMMAND)]));
    s.push(Step::Events(vec![Event::Text("#c86230".into())]));
    s.push(Step::Do(|app| {
        check("hex preview leaves ink alone", app.color != INK, app.color)
    }));
    s.push(Step::Keys(vec![(Key::Enter, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        check(
            "hex applied to foreground",
            app.color == INK && !app.transparent_paint,
            app.color,
        )
    }));
    s.push(Step::ColorToggle(4));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.0"));
    s.push(Step::UiRightClick("swatch.0"));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.rename"));
    s.push(Step::Wait);
    s.push(Step::Events(vec![Event::Text("朱砂".into())]));
    s.push(Step::Keys(vec![(Key::Enter, Modifiers::NONE)]));
    s.push(Step::Context(|app, ctx| {
        let path = UiConfig::path();
        let legacy_path = path.with_file_name("legacy-color-ui.json");
        let legacy_saved = std::fs::write(
            &legacy_path,
            r#"{"swatches":[null,[18,52,86]],"swatch_size":"Small"}"#,
        );
        let legacy = UiConfig::load(&legacy_path);
        check(
            "old ui.json migrates sparse colours and size",
            legacy_saved.is_ok()
                && legacy.swatch_sets.len() == 1
                && legacy.swatch_sets[0].cells == [None, Some([18, 52, 86])]
                && legacy.swatch_sets[0].size == SwatchSize::Small
                && legacy.scratch_books.len() == 1,
            "legacy palette",
        );
        let saved = app.ui_cfg.save(&path);
        let loaded = UiConfig::load(&path);
        let picked = loaded
            .swatch_sets
            .get(loaded.active_swatch_set)
            .and_then(|set| set.cells.first())
            .copied()
            .flatten();
        check(
            "stored swatch survives ui.json reload",
            saved.is_ok() && loaded.show_swatches && picked == Some(INK.0),
            format!("{picked:?}"),
        );
        check(
            "swatch name survives reload",
            loaded.swatch_sets[loaded.active_swatch_set]
                .names
                .get(&0)
                .is_some_and(|n| n == "朱砂"),
            "朱砂",
        );
        app.ui_cfg = loaded;
        app.run_act(Act::SwatchSize(SwatchSize::Large), ctx);
        app.color = Color::WHITE;
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.0"));
    s.push(Step::Context(|app, ctx| {
        check("click recalls swatch", app.color == INK, app.color);
        if let Some(cell) = ctx.read_response(egui::Id::unique("swatch.0")) {
            stash("large-swatch-width", cell.rect.width());
        }
        app.run_act(Act::SwatchSize(SwatchSize::Small), ctx);
    }));
    s.push(Step::FrameCheck(|_, ctx| {
        let width = ctx
            .read_response(egui::Id::unique("swatch.0"))
            .map(|r| r.rect.width());
        check(
            "small swatch changes actual geometry",
            width.is_some_and(|w| w < stashed("large-swatch-width")),
            format!("{width:?}"),
        );
    }));
    s.push(Step::Context(|app, ctx| {
        if let Some(cell) = ctx.read_response(egui::Id::unique("swatch.0")) {
            stash("small-swatch-width", cell.rect.width());
        }
        app.run_act(Act::SwatchSize(SwatchSize::Medium), ctx);
    }));
    s.push(Step::FrameCheck(|_, ctx| {
        let width = ctx
            .read_response(egui::Id::unique("swatch.0"))
            .map(|r| r.rect.width());
        check(
            "medium swatch geometry lies between size presets",
            width.is_some_and(|w| {
                w > stashed("small-swatch-width") && w < stashed("large-swatch-width")
            }),
            format!("{width:?}"),
        );
    }));
    s.push(Step::Context(|app, ctx| {
        app.run_act(Act::SwatchSize(SwatchSize::Large), ctx)
    }));
    s.push(Step::ColorToggle(1));
    s.push(Step::ColorToggle(2));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-fg-color"));
    s.push(Step::Wait);
    s.push(Step::Screenshot("color-panel.png"));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Context(|app, ctx| {
        app.run_act(Act::AssetManager, ctx)
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-swatch-set-create"));
    s.push(Step::Do(|app| {
        check(
            "manager creates an independent palette",
            app.ui_cfg.active_swatch_set == 1
                && app.ui_cfg.swatch_sets.len() == 2
                && app.ui_cfg.swatch_sets[1].cells.iter().all(Option::is_none),
            app.ui_cfg.active_swatch_set,
        );
    }));
    s.push(Step::UiClick("color-asset-delete"));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        check(
            "palette deletion awaits confirmation",
            ctx.read_response(egui::Id::unique("color-asset-confirm"))
                .is_some(),
            "",
        );
        app.ui_cfg.select_swatch_set(0);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        check(
            "changing palette cancels the pending delete",
            ctx.read_response(egui::Id::unique("color-asset-confirm"))
                .is_none()
                && app.ui_cfg.swatch_sets.len() == 2,
            "",
        );
        app.ui_cfg.select_swatch_set(1);
    }));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.selector"));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.set.0"));
    s.push(Step::Do(|app| {
        check(
            "panel switches back to named palette",
            app.ui_cfg.active_swatch_set == 0
                && app.ui_cfg.swatch_sets[0].cells.first() == Some(&Some(INK.0)),
            app.ui_cfg.active_swatch_set,
        );
        app.color = Color([33, 75, 96]);
    }));
    s.push(Step::UiRightClick("swatch.0"));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.store"));
    s.push(Step::Do(|app| {
        let set = &app.ui_cfg.swatch_sets[app.ui_cfg.active_swatch_set];
        check(
            "swatch context menu replaces the colour",
            set.cells.first() == Some(&Some([33, 75, 96])),
            "swatch 0",
        );
    }));
    s.push(Step::UiRightClick("swatch.0"));
    s.push(Step::Wait);
    s.push(Step::UiClick("swatch.delete"));
    s.push(Step::Context(|app, ctx| {
        let set = &app.ui_cfg.swatch_sets[app.ui_cfg.active_swatch_set];
        check(
            "delete clears stored colour",
            set.cells.first().copied().flatten().is_none(),
            "swatch 0",
        );
        app.color = Color([128, 64, 64]);
        app.run_act(Act::HsvMode(HsvMode::VHsv), ctx);
    }));
    s.push(Step::Wait);
    s.push(Step::UiDrag("sumi-hsv-s", 0.5, Some(true)));
    s.push(Step::UiDrag("sumi-hsv-s", 0.5, Some(false)));
    s.push(Step::Context(|app, ctx| {
        let [r, g, b] = app.color.0;
        check(
            "V-HSV saturation uses quadratic chroma",
            r == 128 && (12..=21).contains(&g) && g == b,
            app.color,
        );
        app.run_act(Act::SwatchSize(SwatchSize::default()), ctx);
        app.run_act(Act::HsvMode(HsvMode::Hsv), ctx);
        app.color = Color([128; 3]);
    }));
    for pressed in [true, false] {
        s.push(Step::UiDrag("sumi-hsv-h", 2.0 / 3.0, Some(pressed)));
    }
    s.push(Step::UiClick("sumi-fg-color"));
    s.push(Step::Wait);
    for pressed in [true, false] {
        s.push(Step::UiDrag("dialog-saturation", 1.0, Some(pressed)));
    }
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let [r, g, b] = app.color.0;
        check(
            "opening gray in the dialog retains blue hue",
            b >= 120 && r < 15 && g < 15,
            app.color,
        );
        app.color = Color([128; 3]);
    }));
    s.push(Step::UiClick("sumi-fg-color"));
    s.push(Step::Wait);
    for pressed in [true, false] {
        s.push(Step::UiDrag("dialog-hue", 1.0 / 3.0, Some(pressed)));
    }
    keys(s, Key::Enter, Modifiers::NONE);
    for pressed in [true, false] {
        s.push(Step::UiDrag("sumi-hsv-s", 1.0, Some(pressed)));
    }
    s.push(Step::Context(|app, ctx| {
        let [r, g, b] = app.color.0;
        check(
            "confirming a hue on gray retains green",
            g >= 120 && r < 15 && b < 15,
            app.color,
        );
        app.run_act(Act::HsvMode(HsvMode::VHsv), ctx);
    }));
    s.push(Step::ColorToggle(1));
    s.push(Step::ColorToggle(2));
    s.push(Step::ColorToggle(4));
    s.push(Step::UiClick("sumi-bg-color"));
    s.push(Step::Wait);
    s.push(Step::Keys(vec![(Key::A, Modifiers::COMMAND)]));
    s.push(Step::Events(vec![Event::Text("001BAD".into())]));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        check(
            "cancel preserves background",
            app.bg_color != Color([0, 0x1b, 0xad]),
            app.bg_color,
        );
        app.color = Color::BLACK;
    }));
}

pub(super) fn canvas_background_color(s: &mut Vec<Step>) {
    use crate::app::Act;
    const PAPER: Color = Color([0x19, 0x2a, 0x3b]);
    // Exercise the same dialog via the canvas menu. Editing the display
    // colour of transparent paper must leave exported pixels transparent.
    s.push(Step::Context(|app, ctx| {
        app.run_act(Act::CanvasBackground(0x40), ctx);
        app.run_act(Act::EditCanvasColor, ctx);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-color-hex"));
    s.push(Step::Keys(vec![(Key::A, Modifiers::COMMAND)]));
    s.push(Step::Events(vec![Event::Text("192A3B".into())]));
    s.push(Step::Keys(vec![(Key::Enter, Modifiers::NONE)]));
    s.push(Step::Context(|app, ctx| {
        let doc = app.doc.editor.document();
        let bg = doc.canvas_background();
        check(
            "custom canvas colour preserves transparent mode",
            bg.mode == 0x40 && bg.color == PAPER && doc.background.is_none(),
            format!("{bg:?}"),
        );
        app.run_act(Act::CanvasBackground(0x21), ctx);
    }));
    s.push(Step::Do(|app| {
        check(
            "opaque custom paper uses the saved colour",
            app.doc.editor.document().background == Some(PAPER),
            "custom paper",
        );
        app.undo();
        check(
            "undo restores transparent paper and its RGB",
            app.doc.editor.document().canvas_background().mode == 0x40
                && app.doc.editor.document().background.is_none()
                && app.doc.editor.document().canvas_background().color == PAPER,
            "document undo",
        );
        app.undo();
        app.undo();
    }));
}

pub(super) fn scratch_books(s: &mut Vec<Step>) {
    #[cfg(windows)]
    s.push(Step::Do(|_| {
        use crate::app::scratchpad::ScratchPad;
        use std::os::windows::fs::OpenOptionsExt;
        let path = crate::ui::config::UiConfig::path().with_file_name("locked-scratch.png");
        let original = io::encode_png(&[37, 23, 99, 255], 1, 1).unwrap();
        std::fs::write(&path, &original).unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let mut pad = ScratchPad::load(&path, false);
        drop(lock);
        pad.grow(23, 15);
        pad.save(&path).unwrap();
        check(
            "locked scratch book survives autosave and can be reopened",
            std::fs::read(&path).unwrap() == original
                && ScratchPad::read(&path, false).unwrap().pick(pos2(0., 0.))
                    == Some(Color([37, 23, 99])),
            "",
        );
    }));

    let mark = pos2(24.0, 24.0);
    s.push(Step::ColorToggle(0));
    s.push(Step::ColorToggle(5));
    s.push(Step::Wait);
    s.push(Step::PadPen(vec![PenEvent::Down(mark, 1.0)]));
    s.push(Step::PadPen(vec![PenEvent::Up(mark)]));
    s.push(Step::UiClick("sumi-pad-books"));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-pad-book-new"));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-pad-book-create"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "new scratch book starts with a blank raster",
            app.ui_cfg.active_scratch_book == 1
                && app.scratch_pad.pick(pos2(24.0, 24.0)) == Some(Color::WHITE)
                && !app.scratch_pad.can_undo(),
            app.ui_cfg.active_scratch_book,
        );
    }));
    s.push(Step::UiClick("color-asset-delete"));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        check(
            "book deletion awaits confirmation",
            ctx.read_response(egui::Id::unique("color-asset-confirm"))
                .is_some(),
            "",
        );
        app.select_scratch_book(0).unwrap();
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        check(
            "changing books cancels the pending delete",
            ctx.read_response(egui::Id::unique("color-asset-confirm"))
                .is_none()
                && app.ui_cfg.scratch_books.len() == 2,
            "",
        );
        app.select_scratch_book(1).unwrap();
    }));
    s.push(Step::Keys(vec![(Key::Escape, Modifiers::NONE)]));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-pad-books"));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-pad-book-0"));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "switching scratch books restores pixels and undo",
            app.ui_cfg.active_scratch_book == 0
                && app
                    .scratch_pad
                    .pick(pos2(24.0, 24.0))
                    .is_some_and(|c| c != Color::WHITE)
                && app.scratch_pad.can_undo(),
            app.ui_cfg.active_scratch_book,
        );
    }));
    s.push(Step::ColorToggle(0));
    s.push(Step::ColorToggle(5));
}

pub(super) fn scratchpad(s: &mut Vec<Step>) {
    use sumi_core::StrokePoint;
    use sumi_core::stabilizer::{Level, StabilizerMode};
    static SAVED_MODE: Mutex<Option<StabilizerMode>> = Mutex::new(None);

    s.push(Step::Do(|app| {
        app.ui_cfg.show_wheel = false;
        app.ui_cfg.show_scratchpad = true;
        app.ui_cfg.scratchpad_size = 16.0;
        app.stabilizer = Level::Plain(0);
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color([220, 35, 65]);
        stash("pad_canvas_size", app.brush().size);
        app.apply(Command::Stroke {
            layer: app.doc.active_layer,
            brush: ToolKind::Pencil.preset(),
            points: vec![StrokePoint {
                x: 20.0,
                y: 20.0,
                pressure: 1.0,
                tip_angle: None,
            }],
            target: Target::Pixels,
            symmetry: None,
        });
        stash("pad_doc_state", app.doc.editor.state_id() as f32);
        stash("pad_doc_history", app.doc.editor.history_memory() as f32);
        app.scratch_pad.clear();
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-pad-size"));
    s.push(Step::Do(|app| {
        check(
            "scratch pad size bar is independent",
            app.ui_cfg.scratchpad_size > 40.0 && app.brush().size == stashed("pad_canvas_size"),
            app.ui_cfg.scratchpad_size,
        );
        app.ui_cfg.scratchpad_size = 16.0;
    }));
    s.push(Step::PadPen(vec![PenEvent::Down(pos2(20.0, 30.0), 0.2)]));
    s.push(Step::PadPen(vec![
        PenEvent::Move(pos2(40.0, 30.0), 0.6),
        PenEvent::Move(pos2(60.0, 30.0), 1.0),
    ]));
    s.push(Step::PadPen(vec![PenEvent::Up(pos2(60.0, 30.0))]));
    s.push(Step::Do(|app| {
        let color = app.scratch_pad.pick(pos2(55.0, 30.0));
        check(
            "scratch pad pen changes pixels",
            color.is_some_and(|c| c != Color::WHITE),
            format!("{color:?}"),
        );
        check(
            "scratch pad leaves document history alone",
            app.doc.editor.state_id() as f32 == stashed("pad_doc_state")
                && app.doc.editor.history_memory() as f32 == stashed("pad_doc_history")
                && app.doc.editor.can_undo()
                && !app.doc.editor.can_redo(),
            "state and history unchanged",
        );
        let narrow = (15..46)
            .filter(|&y| app.scratch_pad.pick(pos2(22.0, y as f32)) != Some(Color::WHITE))
            .count();
        let wide = (15..46)
            .filter(|&y| app.scratch_pad.pick(pos2(55.0, y as f32)) != Some(Color::WHITE))
            .count();
        check(
            "scratch pad uses tablet pressure",
            wide > narrow,
            format!("low={narrow}, high={wide}"),
        );
        app.color = Color::BLACK;
        app.transparent_paint = true;
    }));
    s.push(Step::Screenshot("scratchpad-window.png"));
    s.push(Step::PadMouse(
        vec![
            MouseEvent::DownMod(pos2(55.0, 30.0), Modifiers::ALT),
            MouseEvent::Up(pos2(55.0, 30.0)),
        ],
        PointerButton::Primary,
    ));
    s.push(Step::Do(|app| {
        check(
            "scratch pad Alt picks main colour",
            Some(app.color) == app.scratch_pad.pick(pos2(55.0, 30.0)) && !app.transparent_paint,
            app.color,
        );
        app.color = Color::BLACK;
    }));
    s.push(Step::PadMouse(
        vec![
            MouseEvent::Down(pos2(55.0, 30.0)),
            MouseEvent::Up(pos2(55.0, 30.0)),
        ],
        PointerButton::Secondary,
    ));
    s.push(Step::Do(|app| {
        check(
            "scratch pad right button picks",
            Some(app.color) == app.scratch_pad.pick(pos2(55.0, 30.0)),
            app.color,
        );
        app.set_canvas_tool(CanvasTool::Picker);
        app.color = Color::BLACK;
    }));
    s.push(Step::PadMouse(
        vec![
            MouseEvent::Down(pos2(55.0, 30.0)),
            MouseEvent::Up(pos2(55.0, 30.0)),
        ],
        PointerButton::Primary,
    ));
    s.push(Step::Do(|app| {
        check(
            "scratch pad eyedropper picks",
            Some(app.color) == app.scratch_pad.pick(pos2(55.0, 30.0)),
            app.color,
        );
        app.set_canvas_tool(CanvasTool::Bucket);
        check(
            "scratch pad unsupported tool uses pencil",
            app.pad_brush().tool == ToolKind::Pencil,
            "bucket falls back",
        );
        let before = app.scratch_pad.pick(pos2(55.0, 30.0));
        let [w, h] = app.scratch_pad.size();
        app.scratch_pad.grow(w + 20, h + 10);
        app.scratch_pad.grow(w - 10, h - 10);
        check(
            "scratch pad grows without resampling",
            app.scratch_pad.size() == [w + 20, h + 10]
                && app.scratch_pad.pick(pos2(55.0, 30.0)) == before,
            "shrink crops the view",
        );
        let path = crate::ui::config::UiConfig::path().with_file_name("scratchpad.png");
        let saved = app.scratch_pad.save(&path).is_ok();
        let loaded = crate::app::scratchpad::ScratchPad::read(&path, false).unwrap();
        check(
            "scratch pad PNG round trip",
            saved
                && loaded.size() == app.scratch_pad.size()
                && loaded.pick(pos2(55.0, 30.0)) == before,
            path.display(),
        );
    }));
    s.push(Step::UiClick("sumi-pad-undo"));
    s.push(Step::Do(|app| {
        check(
            "scratch pad Undo button",
            app.scratch_pad.pick(pos2(55.0, 30.0)) == Some(Color::WHITE),
            "stroke removed",
        )
    }));
    s.push(Step::UiClick("sumi-pad-redo"));
    s.push(Step::Do(|app| {
        check(
            "scratch pad Redo button",
            app.scratch_pad.pick(pos2(55.0, 30.0)) != Some(Color::WHITE),
            "stroke restored",
        )
    }));
    s.push(Step::Keys(vec![(Key::Z, Modifiers::COMMAND)]));
    s.push(Step::Do(|app| {
        check(
            "Ctrl+Z still undoes document",
            !app.doc.editor.can_undo()
                && app.doc.editor.can_redo()
                && app.scratch_pad.pick(pos2(55.0, 30.0)) != Some(Color::WHITE),
            "pad unchanged",
        );
    }));
    s.push(Step::UiClick("sumi-pad-clear"));
    s.push(Step::Do(|app| {
        check(
            "scratch pad Clear button",
            app.scratch_pad.pick(pos2(55.0, 30.0)) == Some(Color::WHITE),
            "white",
        );
        app.scratch_pad.undo();
        check(
            "scratch pad clear is undoable",
            app.scratch_pad.pick(pos2(55.0, 30.0)) != Some(Color::WHITE),
            "paint restored",
        );
        app.scratch_pad.clear();
        let path = crate::ui::config::UiConfig::path().with_file_name("scratchpad.png");
        let saved = app.scratch_pad.save(&path).is_ok();
        let loaded = crate::app::scratchpad::ScratchPad::read(&path, false).unwrap();
        check(
            "scratch pad clear persists",
            saved && loaded.pick(pos2(55.0, 30.0)) == Some(Color::WHITE),
            "PNG is white",
        );
        app.set_brush_tool(ToolKind::Pencil);
        *SAVED_MODE.lock().unwrap() = Some(app.brush().details.stabilizer_mode);
        app.brush_mut().details.stabilizer_mode = StabilizerMode::Ver1;
        app.stabilizer = Level::Plain(2);
        app.color = Color::BLACK;
    }));
    // egui Touch has contact pressure but no native hover stream after lift.
    s.push(Step::PadPen(vec![PenEvent::Down(pos2(24.0, 30.0), 0.8)]));
    s.push(Step::PadPen(vec![PenEvent::Move(pos2(36.0, 30.0), 1.0)]));
    s.push(Step::PadPen(vec![PenEvent::Up(pos2(36.0, 30.0))]));
    s.push(Step::Do(|app| {
        check(
            "Ver.1 scratch pad commits a pressure-only touch on release",
            app.scratch_pad.can_undo()
                && app
                    .scratch_pad
                    .pick(pos2(24.0, 30.0))
                    .is_some_and(|color| color != Color::WHITE),
            "",
        );
    }));
    s.push(Step::PadMouse(
        vec![
            MouseEvent::Down(pos2(60.0, 30.0)),
            MouseEvent::Up(pos2(60.0, 30.0)),
        ],
        PointerButton::Primary,
    ));
    s.push(Step::Do(|app| {
        check(
            "mouse paints immediately after scratch pad touch release",
            app.scratch_pad.can_undo()
                && app
                    .scratch_pad
                    .pick(pos2(60.0, 30.0))
                    .is_some_and(|color| color != Color::WHITE),
            "",
        );
        app.brush_mut().details.stabilizer_mode = SAVED_MODE.lock().unwrap().take().unwrap();
        app.scratch_pad.clear();
        app.ui_cfg.show_wheel = true;
        app.ui_cfg.show_scratchpad = false;
        app.stabilizer = Level::default();
        app.set_brush_tool(ToolKind::Pencil);
        app.color = Color::BLACK;
    }));
}

pub(super) struct ReferenceSnapshot {
    pixels: Vec<u8>,
    state: u64,
    undo: Option<String>,
    redo: Option<String>,
    color: Color,
    transparent: bool,
    documents: usize,
}

pub(super) static REFERENCE_SNAPSHOT: Mutex<Option<ReferenceSnapshot>> = Mutex::new(None);

pub(super) fn reference_images(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        *REFERENCE_SNAPSHOT.lock().unwrap() = Some(ReferenceSnapshot {
            pixels: app.doc.editor.document().render_rgba8(),
            state: app.doc.editor.state_id(),
            undo: app.doc.editor.undo_label().map(str::to_owned),
            redo: app.doc.editor.redo_label().map(str::to_owned),
            color: app.color,
            transparent: app.transparent_paint,
            documents: app.doc_count(),
        });
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        check(
            "reference settings stay in self-test folder",
            crate::ui::config::UiConfig::path() == dir.join("ui.json"),
            "",
        );
        let path = dir.join("reference.png");
        let pixels: Vec<u8> = (0..320)
            .flat_map(|y| {
                (0..640).flat_map(move |x| match (x < 320, y < 160) {
                    (true, true) => [220, 35, 65, 255],
                    (false, true) => [20, 150, 225, 255],
                    (true, false) => [60, 190, 90, 255],
                    (false, false) => [240, 180, 40, 255],
                })
            })
            .collect();
        let written = io::encode_png(&pixels, 640, 320)
            .ok()
            .is_some_and(|bytes| std::fs::write(&path, bytes).is_ok());
        check("reference fixture PNG written", written, path.display());
        let opened =
            app.open_reference_image(&path).is_ok() && app.open_reference_image(&path).is_ok();
        check(
            "multiple reference images opened",
            opened && app.reference_images.len() == 2,
            "",
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        check(
            "reference image native windows exist",
            app.reference_images.len() == 2
                && app.reference_images.iter().all(|r| {
                    r.area.is_positive()
                        && ctx.input(|i| i.raw.viewports.contains_key(&r.viewport_id()))
                }),
            "",
        );
        let Some(reference) = app.reference_images.first_mut() else {
            return;
        };
        let at = reference.view.to_screen(reference.area, pos2(100.5, 80.5));
        let picked = reference.pick(at);
        if let Some(pixel) = picked {
            app.transparent_paint = true;
            app.pick_reference_color(pixel);
        }
        check(
            "reference picks original color into foreground",
            app.color == Color([220, 35, 65]) && !app.transparent_paint,
            "",
        );
        let reference = &mut app.reference_images[0];
        reference.view.toggle_mirror(reference.area);
        let at = reference.view.to_screen(reference.area, pos2(100.5, 80.5));
        check(
            "reference mirrored picking uses source coordinates",
            reference.pick(at) == Some([220, 35, 65, 255]),
            "",
        );
        reference.config.grayscale = true;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let Some(reference) = app.reference_images.first_mut() else {
            return;
        };
        let at = reference.view.to_screen(reference.area, pos2(100.5, 80.5));
        check(
            "reference gray display preserves original picking",
            reference.config.grayscale && reference.pick(at) == Some([220, 35, 65, 255]),
            "",
        );
        reference.config.fit = false;
        reference.view.set_zoom(reference.area, 1.5);
        reference.config.on_top = true;
        app.remember_reference_images();
        let expected = app.ui_cfg.reference_images.clone();
        let path = crate::ui::config::UiConfig::path();
        let saved = app.ui_cfg.save(&path).is_ok();
        let loaded = crate::ui::config::UiConfig::load(&path);
        check(
            "reference paths geometry zoom and flags persist",
            saved
                && loaded.reference_images == expected
                && expected[0].position.is_some()
                && expected[0].zoom == 1.5
                && expected[0].mirror
                && expected[0].grayscale,
            "",
        );
        app.reference_images.clear();
        app.ui_cfg.reference_images = loaded.reference_images;
        app.ui_cfg
            .reference_images
            .push(crate::ui::config::ReferenceImageConfig {
                path: path.with_file_name("missing-reference.png"),
                ..Default::default()
            });
        let status = app.status.clone();
        app.restore_reference_images();
        check(
            "reference startup restores windows and silently skips missing files",
            app.reference_images.len() == 2
                && app.ui_cfg.reference_images == expected
                && app.status == status,
            "",
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        for reference in &app.reference_images {
            ctx.send_viewport_cmd_to(reference.viewport_id(), egui::ViewportCommand::Close);
        }
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        check(
            "reference images close and leave remembered list",
            app.reference_images.is_empty() && app.ui_cfg.reference_images.is_empty(),
            "",
        );
        let snapshot = REFERENCE_SNAPSHOT.lock().unwrap().take().unwrap();
        check(
            "reference images never change the document or its history",
            app.doc.editor.document().render_rgba8() == snapshot.pixels
                && app.doc.editor.state_id() == snapshot.state
                && app.doc.editor.undo_label() == snapshot.undo.as_deref()
                && app.doc.editor.redo_label() == snapshot.redo.as_deref()
                && app.doc_count() == snapshot.documents,
            "",
        );
        app.color = snapshot.color;
        app.transparent_paint = snapshot.transparent;
    }));
}

pub(super) fn floating_views(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        app.new_document(256, 192, false);
        app.stabilizer = sumi_core::stabilizer::Level::Plain(0);
        app.set_brush_tool(ToolKind::Pencil);
        app.brush_mut().size = 16.0;
        app.color = Color([220, 35, 65]);
        app.new_reference_view();
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Context(|app, ctx| {
        let reference = &mut app.reference_views[0];
        check(
            "floating canvas native window exists",
            reference.area.is_positive()
                && ctx.input(|i| i.raw.viewports.contains_key(&reference.viewport_id())),
            "",
        );
        app.view.zoom = 0.6;
        app.view.offset = egui::vec2(73.0, 47.0);
        reference.needs_fit = false;
        reference.view.zoom = 2.0;
        reference.view.offset = egui::vec2(24.0, 18.0);
        stash("floating_doc_state", app.doc.editor.state_id() as f32);
    }));
    s.push(Step::ViewPen(vec![PenEvent::Down(pos2(35.0, 40.0), 0.2)]));
    s.push(Step::ViewPen(vec![PenEvent::Move(pos2(55.0, 40.0), 0.2)]));
    // A different window's release and position must not finish or bend it.
    s.push(Step::Mouse(vec![
        MouseEvent::Move(pos2(200.0, 150.0)),
        MouseEvent::Up(pos2(200.0, 150.0)),
    ]));
    s.push(Step::Do(|app| {
        check(
            "main pointer cannot finish floating stroke",
            app.busy() && app.doc.editor.state_id() as f32 == stashed("floating_doc_state"),
            "stroke still uncommitted",
        );
        app.selftest_reference_preview();
    }));
    s.push(Step::ViewPen(vec![
        PenEvent::Move(pos2(100.0, 40.0), 1.0),
        PenEvent::Move(pos2(135.0, 40.0), 1.0),
    ]));
    s.push(Step::ViewPen(vec![PenEvent::Up(pos2(135.0, 40.0))]));
    s.push(Step::Do(|app| {
        let layer = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "floating pen paints at its own canvas coordinates",
            layer.pixel(40, 40)[3] > 0.0 && layer.pixel(125, 40)[3] > 0.0,
            "independent zoom and pan",
        );
        let misplaced = (0..192).any(|y| {
            (0..256).any(|x| {
                (!(25..146).contains(&x) || !(29..52).contains(&y)) && layer.pixel(x, y)[3] > 0.0
            })
        });
        check("floating pen has no misplaced pixels", !misplaced, "");
        let narrow = (25..56).filter(|&y| layer.pixel(40, y)[3] > 0.0).count();
        let wide = (25..56).filter(|&y| layer.pixel(125, y)[3] > 0.0).count();
        check(
            "floating pen uses pressure",
            wide > narrow && narrow > 0,
            format!("{narrow} / {wide}"),
        );
        check(
            "floating input preserves main view geometry",
            app.view.zoom == 0.6 && app.view.offset == egui::vec2(73.0, 47.0),
            "",
        );
    }));
    s.push(Step::ViewKeys(vec![(Key::Z, Modifiers::COMMAND)]));
    s.push(Step::Do(|app| {
        check(
            "floating shortcut undoes shared stroke",
            app.doc.editor.state_id() as f32 == stashed("floating_doc_state")
                && app
                    .doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .unwrap()
                    .pixel(125, 40)[3]
                    == 0.0,
            "",
        );
        app.redo();
        app.color = Color::BLACK;
    }));
    s.push(Step::ViewMouse(vec![MouseEvent::DownMod(
        pos2(125.0, 40.0),
        Modifiers::ALT,
    )]));
    s.push(Step::ViewMouse(vec![MouseEvent::Up(pos2(125.0, 40.0))]));
    s.push(Step::Do(|app| {
        check(
            "floating Alt picks shared pixels",
            app.color == Color([220, 35, 65]),
            format!("{:?}", app.color),
        );
        stash(
            "floating_eraser_before",
            app.doc
                .editor
                .document()
                .layer(app.doc.active_layer)
                .unwrap()
                .pixel(125, 40)[3],
        );
        app.set_brush_tool(ToolKind::Eraser);
        app.brush_mut().size = 24.0;
    }));
    s.push(Step::ViewPen(vec![PenEvent::Down(pos2(125.0, 40.0), 1.0)]));
    s.push(Step::ViewPen(vec![PenEvent::Up(pos2(125.0, 40.0))]));
    s.push(Step::Do(|app| {
        let alpha = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .pixel(125, 40)[3];
        check(
            "floating eraser changes shared pixels",
            alpha < stashed("floating_eraser_before"),
            alpha,
        );
        stash("floating_eraser_alpha", alpha);
        app.undo();
    }));
    s.push(Step::Pen(vec![PenEvent::Down(pos2(125.0, 40.0), 1.0)]));
    s.push(Step::Pen(vec![PenEvent::Up(pos2(125.0, 40.0))]));
    s.push(Step::Do(|app| {
        let alpha = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .pixel(125, 40)[3];
        check(
            "floating eraser matches main canvas",
            (alpha - stashed("floating_eraser_alpha")).abs() < 1e-6,
            alpha,
        );
        app.undo();
        app.set_canvas_tool(CanvasTool::Rect);
    }));
    s.push(Step::ViewMouse(vec![MouseEvent::Down(pos2(30.0, 30.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Move(pos2(60.0, 50.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Up(pos2(60.0, 50.0))]));
    s.push(Step::Do(|app| {
        check(
            "floating rectangle changes shared selection",
            app.doc.editor.document().selection().get(40, 40) > 0.0
                && app.doc.editor.document().selection().get(125, 40) == 0.0,
            "",
        );
        app.undo();
        app.undo();
        check(
            "main undo restores floating document",
            app.doc.editor.state_id() as f32 == stashed("floating_doc_state"),
            "",
        );
        app.set_canvas_tool(CanvasTool::Lasso);
    }));
    s.push(Step::ViewMouse(vec![MouseEvent::Down(pos2(35.0, 70.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Up(pos2(35.0, 70.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(80.0, 70.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(80.0, 70.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Down(pos2(80.0, 100.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Up(pos2(80.0, 100.0))]));
    s.push(Step::ViewKeys(vec![(Key::Enter, Modifiers::NONE)]));
    s.push(Step::Do(|app| {
        check(
            "idle polygon continues across canvas views",
            app.doc.editor.document().selection().get(65, 80) > 0.0
                && app.doc.editor.document().selection().get(35, 100) == 0.0,
            "corners use each view's geometry",
        );
        app.undo();
        app.set_brush_tool(ToolKind::Pencil);
        app.new_document(256, 192, false);
        stash("floating_inactive_state", app.doc.editor.state_id() as f32);
    }));
    s.push(Step::ViewPen(vec![PenEvent::Down(pos2(70.0, 60.0), 1.0)]));
    s.push(Step::ViewPen(vec![PenEvent::Move(pos2(110.0, 60.0), 1.0)]));
    s.push(Step::ViewPen(vec![PenEvent::Up(pos2(110.0, 60.0))]));
    s.push(Step::Do(|app| {
        check(
            "inactive floating view cannot paint either document",
            app.doc.editor.state_id() as f32 == stashed("floating_inactive_state")
                && app
                    .document_render_source(app.reference_views[0].document)
                    .0
                    .render_rgba8()
                    .iter()
                    .all(|&byte| byte == 255),
            "",
        );
        app.switch_doc(app.reference_views[0].document);
    }));
    for grid in [false, true] {
        s.push(Step::Do(if grid {
            |app| {
                let raster = app.doc.editor.document().layers[0].id;
                app.apply(Command::AddGridLayer {
                    name: None,
                    above: Some(raster),
                    parent: None,
                    points: 2,
                    grid: Some(Box::new(sumi_core::persgrid::PerspectiveGrid::square(
                        2,
                        [70., 60.],
                        30.,
                    ))),
                });
                app.set_active(raster, false);
            }
        } else {
            |app| {
                let raster = app.doc.editor.document().layers[0].id;
                let mut ruler = sumi_core::persruler::PerspectiveRuler::new(1, [70., 60.], 30.);
                ruler.detect = [2, 0];
                app.apply(Command::AddPerspectiveRulerLayer {
                    name: None,
                    above: Some(raster),
                    parent: None,
                    points: 1,
                    ruler: Some(Box::new(ruler)),
                });
                app.set_active(raster, false);
            }
        }));
        s.push(Step::ViewPen(vec![PenEvent::Down(pos2(45., 60.), 1.)]));
        s.push(Step::ViewPen(vec![PenEvent::Move(pos2(75., 60.), 1.)]));
        s.push(Step::ViewPen(vec![PenEvent::Move(pos2(110., 100.), 1.)]));
        s.push(Step::ViewPen(vec![PenEvent::Up(pos2(110., 100.))]));
        s.push(Step::Do(|app| {
            let doc = app.doc.editor.document();
            let layer = &doc.layers[0];
            check(
                if doc.walk().iter().any(|l| l.grid.is_some()) {
                    "floating pencil follows active grid"
                } else {
                    "floating pencil follows active perspective ruler"
                },
                layer.pixel(108, 60)[3] > 0. && layer.pixel(108, 98)[3] == 0.,
                "",
            );
            app.undo();
            app.undo();
            app.set_active(app.doc.editor.document().layers[0].id, false);
        }));
    }
    s.push(Step::ViewPen(vec![PenEvent::Down(pos2(70.0, 60.0), 1.0)]));
    s.push(Step::ViewPen(vec![PenEvent::Move(pos2(110.0, 60.0), 1.0)]));
    s.push(Step::Context(|app, ctx| {
        ctx.send_viewport_cmd_to(
            app.reference_views[0].viewport_id(),
            egui::ViewportCommand::Close,
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        check("floating canvas closes", app.reference_views.is_empty(), "");
        check(
            "closing floating canvas releases its stroke",
            !app.busy()
                && app
                    .doc
                    .editor
                    .document()
                    .layer(app.doc.active_layer)
                    .unwrap()
                    .pixel(90, 60)[3]
                    > 0.0,
            "",
        );
        app.undo();
        app.run_pending(crate::app::Pending::CloseDoc);
        app.run_pending(crate::app::Pending::CloseDoc);
        app.request_fit();
        app.color = Color::BLACK;
    }));
}
