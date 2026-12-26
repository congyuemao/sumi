use super::*;

pub(super) fn shrink_selection_border(s: &mut Vec<Step>) {
    use crate::app::{Act, Pending};
    s.push(Step::Context(|app, ctx| {
        stash("shrink-tab", app.active as f32);
        stash(
            "shrink-border",
            u8::from(app.ui_cfg.shrink_canvas_border) as f32,
        );
        app.ui_cfg.shrink_canvas_border = false;
        app.new_document(16, 14, true);
        app.apply(Command::SelectRect {
            x0: 0.,
            y0: 0.,
            x1: 12.,
            y1: 12.,
            combine: sumi_core::selection::Combine::Replace,
        });
        app.run_act(Act::GrowDialog(false), ctx);
    }));
    s.push(Step::Wait);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        check(
            "unchecked erosion preserves the canvas corner",
            app.doc.editor.document().selection_bounds() == Some((0, 0, 8, 8)),
            "",
        );
        app.undo();
        app.run_act(Act::GrowDialog(false), ctx);
    }));
    s.push(Step::UiClick("grow-edge"));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        check(
            "cancelling erosion keeps the original selection",
            app.doc.editor.document().selection_bounds() == Some((0, 0, 12, 12)),
            "",
        );
        app.run_act(Act::GrowDialog(false), ctx);
    }));
    s.push(Step::Wait);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        check(
            "checked erosion includes canvas edges",
            app.doc.editor.document().selection_bounds() == Some((4, 4, 8, 8)),
            "",
        );
        app.undo();
        app.run_act(Act::GrowOne(false), ctx);
        check(
            "one-pixel erosion uses its independent edge rule",
            app.doc.editor.document().selection_bounds() == Some((0, 0, 11, 11)),
            "",
        );
        app.undo();
        check(
            "one undo restores the corner and interior",
            app.doc.editor.document().selection_bounds() == Some((0, 0, 12, 12)),
            "",
        );
        app.ui_cfg.shrink_canvas_border = stashed("shrink-border") != 0.;
        app.run_pending(Pending::CloseDoc);
        app.switch_doc(stashed("shrink-tab") as usize);
    }));
}

/// 选择 → 羽化选区（sumi）: the dialog and the softened selection.
pub(super) fn feather_selection(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        stash("feather-tab", app.active as f32);
        app.new_document(320, 240, true);
        app.apply(Command::SelectRect {
            x0: 100.0,
            y0: 60.0,
            x1: 220.0,
            y1: 180.0,
            combine: sumi_core::selection::Combine::Replace,
        });
        app.run_act(crate::app::Act::FeatherDialog, ctx);
        check(
            "feather menu entry opens the radius dialog",
            app.doc.grow_dlg.as_ref().is_some_and(|d| d.feather),
            "",
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Screenshot("feather-dialog.png"));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let sel = app.doc.editor.document().selection();
        let (a, b) = (sel.get(99, 120), sel.get(100, 120));
        check(
            "feather softens the selection edge and keeps the inside",
            app.doc.grow_dlg.is_none()
                && (a + b - 1.0).abs() < 0.02
                && a > 0.3
                && sel.get(160, 120) > 0.99
                && sel.get(60, 120) == 0.0,
            format!("{a} {b} {}", sel.get(160, 120)),
        );
        app.undo();
        let sel = app.doc.editor.document().selection();
        check(
            "one undo restores the hard selection and names the step",
            sel.get(99, 120) == 0.0 && sel.get(100, 120) == 1.0 && app.status.contains("羽化选区"),
            app.status.clone(),
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("feather-tab") as usize);
    }));
}

pub(super) fn review_transform_filter(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("review-transform-tab", app.active as f32);
        app.new_document(400, 128, true);
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::PasteImage {
            name: None,
            above: None,
            x: 16,
            y: 32,
            width: 64,
            height: 64,
            rgba: [255, 0, 0, 255].repeat(64 * 64),
        }) else {
            panic!("transform fixture")
        };
        app.set_active(layer, false);
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        app.zoom_to(1.);
        app.view.center_on(app.canvas_area, pos2(200., 64.));
    }));
    keys(s, Key::T, Modifiers::COMMAND);
    drag(s, pos2(37., 55.), pos2(309., 55.), Modifiers::NONE, 4);
    s.push(Step::Do(|app| {
        check(
            "moved transform still pending before filter",
            app.doc.transform.is_some(),
            "",
        );
        app.open_filter(crate::app::filters::FilterKind::HueSaturation);
        let raster = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "filter snapshots committed cross-tile move",
            app.doc.transform.is_none()
                && raster.pixel(40, 54)[3] == 0.
                && raster.pixel(312, 54)[0] == 1.,
            &app.status,
        );
        if let Some(d) = app.filter.as_mut() {
            d.vals[0] = 120.;
        }
    }));
    s.push(Step::WaitFilter);
    s.push(Step::Do(|app| {
        let preview = app.filter.as_ref().and_then(|d| d.preview.as_ref());
        let green = preview.is_some_and(|p| {
            sumi_core::selection::pixel(p.as_stroke_preview().tiles, 312, 54)[1] > 0.9
        });
        check("filter preview colors the moved pixels", green, "");
    }));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let raster = app
            .doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap();
        check(
            "confirmed hue matches the moved preview",
            raster.pixel(312, 54)[1] > 0.9 && raster.pixel(40, 54)[3] == 0.,
            "",
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("review-transform-tab") as usize);
    }));
}

pub(super) fn review_fringe_preview(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("review-fringe-tab", app.active as f32);
        app.new_document(280, 16, true);
        let Some(Outcome::LayerAdded { layer }) = app.apply(Command::PasteImage {
            name: None,
            above: None,
            x: 0,
            y: 0,
            width: 256,
            height: 16,
            rgba: [178, 102, 51, 255].repeat(256 * 16),
        }) else {
            panic!("outline fixture")
        };
        app.set_active(layer, false);
        app.apply(Command::SetLayerEffect {
            layer: app.doc.active_layer,
            fringe: Some(sumi_core::layer::Fringe {
                kind: "watr".into(),
                width: 4,
                strength: 100,
            }),
            binary: None,
        });
        app.open_filter(crate::app::filters::FilterKind::Outline);
        if let Some(d) = app.filter.as_mut() {
            d.vals[0] = 8.;
            d.outline_position = crate::app::filters::OutlinePosition::Outside;
        }
    }));
    s.push(Step::WaitFilter);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let updated = app
            .filter
            .as_ref()
            .and_then(|d| d.preview.as_ref())
            .is_some_and(|p| {
                let overlay = p.as_stroke_preview();
                p.touched.contains(&(0, 0))
                    && !overlay.tiles.contains_key(&(0, 0))
                    && doc.render_tile_rgba8((0, 0), Some(&overlay))
                        != doc.render_tile_rgba8((0, 0), None)
            });
        check(
            "outline preview refreshes the unchanged neighboring fringe tile",
            updated,
            "",
        );
    }));
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("review-fringe-tab") as usize);
    }));
}

pub(super) fn check_misc_menu_actions(app: &mut App, ctx: &egui::Context) {
    use crate::app::Act;
    use sumi_core::EffectColor;
    use sumi_core::persgrid::{Axis, RulerPlane};
    for color in [
        EffectColor::Deep,
        EffectColor::Vivid,
        EffectColor::Multiply,
        EffectColor::Ver1,
        EffectColor::Normal,
    ] {
        app.run_act(Act::EffectColor(color), ctx);
        check(
            "effect color menu changes canvas",
            app.doc.editor.document().effect_color == color,
            format!("{color:?}"),
        );
    }
    app.run_act(Act::Undo, ctx);
    check(
        "undo restores previous effect color",
        app.doc.editor.document().effect_color == EffectColor::Ver1,
        "",
    );
    let shown = app.show_cursor_info;
    app.run_act(Act::CursorInfo, ctx);
    check(
        "cursor information toggles",
        app.show_cursor_info != shown,
        "",
    );
    app.run_act(Act::CursorInfo, ctx);
    app.run_act(Act::NewPenLayer, ctx);
    let layer = app.doc.active_layer;
    app.apply(serde_json::from_value(serde_json::json!({"op":"pen_path","layer":layer,"nodes":[{"x":10,"y":20,"sharp":true},{"x":100,"y":20,"sharp":true}]})).unwrap());
    let select = |app: &mut App, x: f64| {
        app.apply(Command::SelectRect {
            x0: x,
            y0: 15.,
            x1: x + 8.,
            y1: 25.,
            combine: sumi_core::selection::Combine::Replace,
        });
    };
    select(app, 8.);
    app.run_act(Act::SelectPen(false), ctx);
    check(
        "mask selects only first anchor",
        app.selected_pen_nodes().len() == 1,
        "",
    );
    app.run_act(Act::ClearPenSelection, ctx);
    select(app, 48.);
    app.run_act(Act::SelectPen(true), ctx);
    check(
        "interior overlap selects whole stroke",
        app.selected_pen_nodes().len() == 2,
        "",
    );
    app.run_act(Act::ClearPenSelection, ctx);
    check(
        "clear anchors preserves pixel selection",
        !app.has_pen_selection() && !app.doc.editor.document().selection().is_empty(),
        "",
    );
    app.run_act(Act::NewPerspectiveRuler(3), ctx);
    let layer = app.doc.active_layer;
    let original = app
        .doc
        .editor
        .document()
        .layer(layer)
        .unwrap()
        .pers
        .as_deref()
        .unwrap()
        .clone();
    app.apply(Command::SetPerspectiveRuler {
        layer,
        ruler: original.translated([45., 30.], false),
    });
    app.run_act(Act::ResetPerspective, ctx);
    check(
        "perspective reset preserves id and restores controls",
        app.doc
            .editor
            .document()
            .layer(layer)
            .unwrap()
            .pers
            .as_deref()
            == Some(&original),
        "",
    );
    app.run_act(Act::RulerKind(sumi_core::ruler::Kind::Straight), ctx);
    for axis in [Axis::Green, Axis::Blue, Axis::Red] {
        app.run_act(Act::AlignPivot(axis), ctx);
        let [x, y, _] = original.vanishing(axis);
        check(
            "straight ruler pivot matches finite VP",
            app.doc.ruler.lock_pivot && app.doc.ruler.pivot == [x as f32, y as f32],
            format!("{axis:?}"),
        );
    }
    app.run_act(Act::NewGrid(3), ctx);
    for plane in [
        RulerPlane::GreenRed,
        RulerPlane::BlueRed,
        RulerPlane::GreenBlue,
    ] {
        let before = app.acting_grid().unwrap().1.clone();
        app.run_act(Act::FitGridPlane(plane), ctx);
        let after = app.acting_grid().unwrap().1;
        check(
            "placed grid has a valid locked footprint",
            after.fixed && after.corners != before.corners && after.edit_valid(),
            format!("{plane:?}"),
        );
    }
    let lower = app.doc.active_layer;
    app.run_act(Act::NewGrid(3), ctx);
    let upper = app.doc.active_layer;
    app.set_active(lower, false);
    let before = app.doc.editor.state_id();
    app.run_act(Act::FitGridPlane(RulerPlane::GreenRed), ctx);
    check(
        "review06 plane placement ignores the selected lower grid",
        lower != upper
            && app.acting_grid().is_some_and(|(id, _)| id == upper)
            && app.doc.editor.state_id() == before,
        "",
    );
    let mut full = Document::new(1, 1, None).unwrap();
    let first = full.layers[0].id;
    for i in 1..8190 {
        full.layers.push(Layer::new(first + i, ""));
    }
    let previous = std::mem::replace(&mut app.doc.editor, sumi_core::Editor::new(full));
    let selected = app.doc.active_layer;
    app.doc.active_layer = first;
    app.run_act(Act::NewLayer, ctx);
    check(
        "new layer at limit reports 8190",
        app.status.contains("8190") && app.doc.editor.document().layers.len() == 8190,
        "",
    );
    app.doc.editor = previous;
    app.doc.active_layer = selected;
    app.run_act(Act::KeysDialog, ctx);
}

pub(super) fn misc_menu_actions(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("misc-menu-tab", app.active as f32);
        stash(
            "misc-extra-blends",
            u8::from(app.ui_cfg.extra_blend_modes) as f32,
        );
        app.new_document(256, 256, true);
        app.ui_cfg.extra_blend_modes = true;
    }));
    s.extend([Step::Wait, Step::Wait]);
    for (row, mode) in [
        (18, sumi_core::BlendMode::TsHardMix),
        (19, sumi_core::BlendMode::TsDifference),
    ] {
        s.push(Step::Context(|_, ctx| {
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::unique("sumi-blend").with("scroll"), f32::MAX)
            });
        }));
        s.extend([
            Step::UiClick("sumi-blend"),
            Step::Wait,
            Step::UiChoice("sumi-blend", row, 20),
            Step::Wait,
        ]);
        match mode {
            sumi_core::BlendMode::TsHardMix => s.push(Step::Do(|app| {
                check(
                    "blend menu selects TS Hard Mix",
                    app.doc
                        .editor
                        .document()
                        .layer(app.doc.active_layer)
                        .unwrap()
                        .props
                        .blend
                        == sumi_core::BlendMode::TsHardMix,
                    "",
                )
            })),
            _ => s.push(Step::Do(|app| {
                check(
                    "blend menu selects TS Difference",
                    app.doc
                        .editor
                        .document()
                        .layer(app.doc.active_layer)
                        .unwrap()
                        .props
                        .blend
                        == sumi_core::BlendMode::TsDifference,
                    "",
                )
            })),
        }
    }
    s.push(Step::Do(|app| {
        app.ui_cfg.extra_blend_modes = stashed("misc-extra-blends") != 0.
    }));
    s.push(Step::Context(check_misc_menu_actions));
    s.push(Step::Wait);
    s.push(Step::UiNamedId(
        "shortcut row",
        egui::Id::unique(("sumi-keys-row", 0usize)),
    ));
    s.push(Step::UiNamedId(
        "shortcut section",
        egui::Id::unique(("keys-section", "窗口")),
    ));
    keys(s, Key::Z, Modifiers::COMMAND);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let chord = crate::keymap::Chord::new(Key::Z, Modifiers::COMMAND);
        check(
            "review13 folding chosen shortcut row preserves Undo binding",
            app.keys_dlg.is_none() && app.keymap.lookup(&chord) == Some("Edit_Undo"),
            "",
        );
        app.open_keys_dialog();
    }));
    s.extend([
        Step::Wait,
        Step::Wait,
        Step::UiClick("keys-collapse-unassigned"),
        Step::Wait,
    ]);
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        check(
            "selecting a chord folds unassigned sections",
            app.keys_dlg
                .as_ref()
                .is_some_and(|d| d.collapsed_sections() > 0),
            "",
        )
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    // Conflict detection: a taken key warns first, moves on a second press.
    s.push(Step::Do(|app| {
        if app.keys_dlg.is_none() {
            app.open_keys_dialog();
        }
    }));
    s.push(Step::Wait);
    let first_row = egui::Id::unique(("sumi-keys-row", 0usize));
    s.push(Step::UiNamedId("first shortcut row", first_row));
    keys(s, Key::Tab, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        let first = crate::keymap::actions()[0].id;
        let tab = crate::keymap::Chord::new(Key::Tab, Modifiers::COMMAND);
        check(
            "shortcut editor refuses the fixed Ctrl+Tab",
            app.keys_dlg
                .as_ref()
                .is_some_and(|d| !d.working().0.get(first).contains(&tab)),
            "",
        );
    }));
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        let undo = crate::keymap::Chord::new(Key::Z, Modifiers::COMMAND);
        check(
            "a taken shortcut only warns on the first press",
            app.keys_dlg.as_ref().is_some_and(|d| {
                let (map, pending) = d.working();
                pending && map.lookup(&undo) == Some("Edit_Undo")
            }),
            "",
        );
    }));
    s.push(Step::Screenshot("keys-conflict.png"));
    s.push(Step::Wait);
    keys(s, Key::Z, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        let first = crate::keymap::actions()[0].id;
        let undo = crate::keymap::Chord::new(Key::Z, Modifiers::COMMAND);
        check(
            "pressing the taken shortcut again moves it",
            app.keys_dlg.as_ref().is_some_and(|d| {
                let (map, pending) = d.working();
                !pending && map.lookup(&undo) == Some(first) && map.get("Edit_Undo").is_empty()
            }),
            "",
        );
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Do(|app| {
        let undo = crate::keymap::Chord::new(Key::Z, Modifiers::COMMAND);
        check(
            "cancelling the shortcut editor keeps Undo on Ctrl+Z",
            app.keys_dlg.is_none() && app.keymap.lookup(&undo) == Some("Edit_Undo"),
            "",
        );
        app.switch_doc(stashed("misc-menu-tab") as usize)
    }));
}

pub(super) fn bitmap_exports_and_layer_ids(s: &mut Vec<Step>) {
    use crate::app::Act;
    use sumi_format::BitmapFormat::{Bmp, Tga};
    s.push(Step::Context(|app, ctx| {
        stash("before-bitmap-tab", app.active as f32);
        app.new_document(3, 3, true);
        app.apply(Command::PasteImage {
            name: Some("像素".into()),
            above: None,
            x: 0,
            y: 0,
            width: 1,
            height: 3,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 128, 0, 255, 0, 255],
        });
        app.run_act(Act::ExportBitmap(Bmp), ctx);
    }));
    s.push(Step::Wait);
    s.push(Step::UiClick("bitmap-alpha"));
    s.push(Step::Wait);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        let bmp = std::fs::read(dir.join("menu-export.bmp")).unwrap_or_default();
        // 3x3 RGB, 12-byte padded rows, bottom-up. Check transparent,
        // partially transparent and opaque samples on different scanlines.
        check(
            "BMP menu exports a matted 24-bit image",
            bmp.get(..2) == Some(b"BM")
                && bmp.get(18..26) == Some(&[3, 0, 0, 0, 3, 0, 0, 0])
                && bmp.get(28..30) == Some(&[24, 0])
                && bmp.get(54..60) == Some(&[0, 255, 0, 255, 255, 255])
                && bmp.get(66..69) == Some(&[255, 127, 127])
                && bmp.get(78..81) == Some(&[0, 0, 255]),
            bmp.len(),
        );
        app.run_act(Act::ExportBitmap(Tga), ctx);
    }));
    s.push(Step::Wait);
    keys(s, Key::Enter, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        let tga = std::fs::read(dir.join("menu-export.tga")).unwrap_or_default();
        let exported = [dir.join("menu-export.bmp"), dir.join("menu-export.tga")];
        check(
            "bitmap exports enter recent files",
            exported.iter().all(|p| app.ui_cfg.recent.contains(p)),
            "",
        );
        let mut old = app.ui_cfg.clone();
        old.recent.extend(exported.clone());
        let path = dir.join("legacy-recent.json");
        let reloaded = old
            .save(&path)
            .map(|()| crate::ui::config::UiConfig::load(&path));
        check(
            "bitmap recent entries survive config reload",
            reloaded.is_ok_and(|c| exported.iter().all(|p| c.recent.contains(p))),
            "",
        );
        check(
            "TGA menu exports 32-bit straight alpha",
            tga.get(2) == Some(&2)
                && tga.get(12..18) == Some(&[3, 0, 3, 0, 32, 8])
                && tga.get(18..26) == Some(&[0, 255, 0, 255, 0, 0, 0, 0])
                && tga.get(30..34) == Some(&[255, 0, 0, 128])
                && tga.get(42..46) == Some(&[0, 0, 255, 255]),
            tga.len(),
        );
        let doc = app.doc.editor.document();
        stash("bitmap-layer", doc.layers[1].id as f32);
        stash("bitmap-export-tab", app.active as f32);
        app.doc.file = Some(dir.join("menu-ids.sai2"));
        app.run_act(Act::Save, ctx);
        app.run_act(Act::Recent(0), ctx);
        check(
            "reopen asks for confirmation",
            matches!(app.unsaved, Some(crate::app::Pending::Reopen(..))),
            "",
        );
    }));
    s.push(Step::Wait);
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        check(
            "reopen cancellation keeps editor",
            app.unsaved.is_none() && app.active == stashed("bitmap-export-tab") as usize,
            "",
        );
        let id = stashed("bitmap-layer") as LayerId;
        app.apply(
            serde_json::from_value(serde_json::json!({
                "op": "set_layer", "layer": id, "name": "未保存"
            }))
            .unwrap(),
        );
        app.run_act(Act::Recent(0), ctx);
    }));
    s.push(Step::Wait);
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Context(|app, ctx| {
        let id = stashed("bitmap-layer") as LayerId;
        check(
            "cancel keeps unsaved layer edits",
            app.modified()
                && app
                    .doc
                    .editor
                    .document()
                    .layer(id)
                    .is_ok_and(|l| l.props.name == "未保存"),
            "",
        );
        app.run_act(Act::Recent(0), ctx);
    }));
    s.push(Step::Wait);
    s.push(Step::DialogButton("sumi-unsaved", 1));
    s.push(Step::Wait);
    s.push(Step::Context(|app, ctx| {
        let id = stashed("bitmap-layer") as LayerId;
        check(
            "confirmed reopen discards unsaved edits and keeps the saved layer handle",
            app.doc.editor
                .document()
                .layer(id)
                .is_ok_and(|l| l.props.name == "像素" && l.pixel(0, 0)[0] == 1.0)
                && app
                    .doc
                    .file
                    .as_ref()
                    .is_some_and(|p| p.ends_with("menu-ids.sai2"))
                && app.active == stashed("bitmap-export-tab") as usize,
            id,
        );
        let dir = PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap());
        for ext in ["bmp", "tga"] {
            let path = dir.join(format!("menu-export.{ext}"));
            if let Some(index) = app.ui_cfg.recent.iter().position(|p| p == &path) {
                app.run_act(Act::Recent(index), ctx);
            }
            check(
                "reopen exported bitmap as canvas",
                app.doc.editor.document().width == 3
                    && app.doc.editor.document().layers.len() == 1
                    && app.ui_cfg.recent.first() == Some(&path),
                ext,
            );
        }
        // Both exports are open now: picking them together asks about the
        // first, and the second waits for that answer.
        app.open_paths(["bmp", "tga"].map(|ext| dir.join(format!("menu-export.{ext}"))));
        check(
            "opening several already open files asks about the first only",
            matches!(&app.unsaved, Some(crate::app::Pending::Reopen(_, p)) if p.ends_with("menu-export.bmp"))
                && app.open_queue.len() == 1,
            app.open_queue.len(),
        );
    }));
    s.push(Step::Wait);
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "the next already open file asks after the first answer",
            matches!(&app.unsaved, Some(crate::app::Pending::Reopen(_, p)) if p.ends_with("menu-export.tga"))
                && app.open_queue.is_empty(),
            format!("{:?}", app.unsaved.is_some()),
        );
    }));
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check("both reopen questions answered", app.unsaved.is_none(), "");
        app.switch_doc(stashed("before-bitmap-tab") as usize);
    }));
}

pub(super) fn canvas_commands_with_text_and_grid(s: &mut Vec<Step>) {
    fn placement(app: &App) -> ([f64; 2], [f64; 4], sumi_core::persgrid::PerspectiveGrid) {
        let doc = app.doc.editor.document();
        let layers = doc.walk();
        let text = layers.iter().find_map(|l| l.text.clone()).unwrap();
        let grid = layers.iter().find_map(|l| l.grid.clone()).unwrap();
        (text.origin, text.matrix, (*grid).clone())
    }
    s.push(Step::Do(|app| {
        stash("canvas-ops-tab", app.active as f32);
        app.new_document(320, 240, true);
        let add = |app: &mut App, v: serde_json::Value| {
            app.apply(serde_json::from_value(v).unwrap()).is_some()
        };
        check(
            "canvas ops fixture has text and a grid",
            add(
                app,
                serde_json::json!({"op":"add_text_layer","x":40,"y":60,"text":"签名","size":24}),
            ) && add(app, serde_json::json!({"op":"add_grid_layer","points":2})),
            "",
        );
    }));
    s.push(Step::Context(|app, ctx| {
        let before = placement(app);
        app.run_act(crate::app::Act::FlipCanvas(true), ctx);
        let after = placement(app);
        check(
            "flip canvas mirrors text and grid instead of refusing",
            after.0 == [280.0, 60.0]
                && after.1 == [-1.0, 0.0, 0.0, 1.0]
                && after.2 != before.2
                && after.2.is_valid(),
            format!("origin {:?} matrix {:?}", after.0, after.1),
        );
        app.run_act(crate::app::Act::RotateCanvas(true), ctx);
        let doc = app.doc.editor.document();
        check(
            "rotate canvas works with text and grid",
            (doc.width, doc.height) == (240, 320) && placement(app).0 == [180.0, 280.0],
            format!("{}x{} origin {:?}", doc.width, doc.height, placement(app).0),
        );
        app.undo();
        app.undo();
        let back = placement(app);
        check(
            "undo restores text and grid placement exactly",
            back.0 == before.0 && back.1 == before.1 && back.2 == before.2,
            format!("origin {:?} matrix {:?}", back.0, back.1),
        );
    }));
    s.push(Step::Do(|app| {
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("canvas-ops-tab") as usize);
    }));
}

/// Selection shape and blur sampling through real controls and canvas input.
pub(super) fn selection_and_blur_options(s: &mut Vec<Step>) {
    const NONE: Modifiers = Modifiers::NONE;
    const CTRL: Modifiers = Modifiers::COMMAND;
    fn shape(s: &mut Vec<Step>, index: usize) {
        s.push(Step::UiClick("selection-shape"));
        s.push(Step::Wait);
        s.push(Step::UiChoice("selection-shape", index, 2));
        s.push(Step::Wait);
    }
    fn blur(s: &mut Vec<Step>) {
        s.push(Step::OpenMenu(Key::T));
        s.push(Step::Hold(NONE));
        keys(s, Key::ArrowUp, NONE);
        keys(s, Key::ArrowRight, NONE);
        keys(s, Key::Enter, NONE);
        s.extend((0..3).map(|_| Step::Wait));
        s.push(Step::WaitFilter);
    }
    fn area(app: &App) -> f64 {
        app.doc
            .editor
            .document()
            .selection()
            .tiles
            .values()
            .flat_map(|tile| tile.iter())
            .map(|&v| f64::from(v))
            .sum()
    }
    fn pixel(app: &App, x: i32, y: i32, preview: bool) -> [f32; 4] {
        if preview && let Some(p) = app.filter.as_ref().and_then(|d| d.preview.as_ref()) {
            let tiles = p.as_stroke_preview().tiles;
            if tiles.contains_key(&sumi_core::tile::tile_key(x, y)) {
                return sumi_core::selection::pixel(tiles, x, y);
            }
        }
        app.doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .unwrap()
            .pixel(x, y)
    }
    fn blur_pixels(app: &App, outside: bool, preview: bool) {
        let p = pixel(app, 158, 120, preview);
        check(
            if outside {
                "blur includes blue across selection edge"
            } else {
                "blur keeps selected red pure"
            },
            if outside {
                p[2] > 0.1 && p[0] < 0.9
            } else {
                p == [1.0, 0.0, 0.0, 1.0]
            },
            format!("preview={preview}, pixel={p:?}"),
        );
        check(
            "blur leaves every unselected pixel unchanged",
            (0..240).all(|y| (160..320).all(|x| pixel(app, x, y, preview) == [0.0, 0.0, 1.0, 1.0])),
            format!("sample_outside={outside}, preview={preview}"),
        );
    }
    s.push(Step::Do(|app| {
        stash("ui-gaps-tab", app.active as f32);
        app.new_document(320, 240, true);
        check(
            "selection defaults to rectangle",
            !app.selection_ellipse,
            "fresh settings",
        );
        check(
            "old tools file defaults to rectangle",
            serde_json::from_str::<crate::app::tools_store::ToolsFile>("{}")
                .is_ok_and(|f| !f.selection_ellipse),
            "missing field",
        );
    }));
    keys(s, Key::M, NONE);
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::FrameCheck(|_, ctx| {
        check(
            "non-brush tools disable all three settings buttons",
            ["sumi-tool-options", "sumi-tool-recall", "sumi-tool-record"]
                .iter()
                .all(|id| {
                    ctx.read_response(egui::Id::unique(*id))
                        .is_some_and(|r| r.sense == egui::Sense::hover())
                }),
            "rectangle selection",
        );
    }));
    shape(s, 1);
    s.push(Step::Do(|app| {
        check(
            "shape combo selects ellipse",
            app.selection_ellipse,
            "pointer input",
        );
        check(
            "ellipse shape persists in tools.json",
            crate::app::tools_store::ToolsFile::load(&crate::app::tools_store::ToolsFile::path())
                .is_some_and(|f| f.selection_ellipse),
            "automatic tool settings save",
        );
        app.view.zoom = 1.25;
        app.view.angle = 0.35;
        app.view.mirror = true;
        app.view.center_on(app.canvas_area, pos2(160.0, 120.0));
    }));
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(40.0, 50.0))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(280.0, 190.0))]));
    s.push(Step::Do(|app| {
        check(
            "ellipse drag retains canvas bounds in transformed view",
            app.doc.sel_drag.as_ref().is_some_and(|d| {
                d.shape == crate::selecting::SelShape::Ellipse
                    && d.rect() == Some([40.0, 50.0, 280.0, 190.0])
            }),
            "zoom, rotation and mirror",
        );
    }));
    s.push(Step::Screenshot("ellipse-drag.png"));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(280.0, 190.0))]));
    // The outline is requested when the next frames paint the new selection.
    s.extend((0..6).map(|_| Step::Wait));
    s.push(Step::WaitAnts);
    s.push(Step::Do(|app| {
        let ratio = area(app) / (240.0 * 140.0);
        check(
            "ellipse selection coverage is pi/4 of drag rectangle",
            app.has_selection() && (0.75..=0.82).contains(&ratio),
            ratio,
        );
        let mask = app.doc.editor.document().selection();
        check(
            "ellipse excludes all four corners and includes center",
            [(40, 50), (279, 50), (40, 189), (279, 189)]
                .into_iter()
                .all(|(x, y)| mask.get(x, y) == 0.0)
                && mask.get(160, 120) == 1.0,
            "coverage mask",
        );
        check(
            "ellipse marching ants are ready",
            !app.doc.ants.is_empty(),
            app.doc.ants.segment_count(),
        );
    }));
    s.push(Step::Screenshot("ellipse-select.png"));
    s.push(Step::Do(|app| app.new_reference_view()));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        let reference = &mut app.reference_views[0];
        reference.needs_fit = false;
        reference.view.zoom = 1.1;
        reference.view.angle = -0.3;
        reference.view.mirror = false;
        reference.view.center_on(reference.area, pos2(160.0, 120.0));
    }));
    s.push(Step::ViewMouse(vec![MouseEvent::Down(pos2(280.0, 190.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Move(pos2(40.0, 50.0))]));
    s.push(Step::ViewMouse(vec![MouseEvent::Up(pos2(40.0, 50.0))]));
    s.push(Step::Context(|app, ctx| {
        check(
            "floating view draws the same ellipse with independent geometry",
            (0.75..=0.82).contains(&(area(app) / (240.0 * 140.0)))
                && selected(app, 160, 120)
                && !selected(app, 40, 50),
            "reverse drag, zoom and rotation",
        );
        ctx.send_viewport_cmd_to(
            app.reference_views[0].viewport_id(),
            egui::ViewportCommand::Close,
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
    drag(s, pos2(10.0, 10.0), pos2(30.0, 30.0), Modifiers::SHIFT, 3);
    s.push(Step::Do(|app| {
        check(
            "Shift adds ellipse",
            selected(app, 20, 20) && selected(app, 160, 120),
            "",
        )
    }));
    drag(s, pos2(140.0, 100.0), pos2(180.0, 140.0), Modifiers::ALT, 3);
    s.push(Step::Do(|app| {
        check(
            "Alt subtracts ellipse",
            !selected(app, 160, 120) && selected(app, 20, 20),
            "",
        )
    }));
    drag(
        s,
        pos2(5.0, 5.0),
        pos2(35.0, 35.0),
        Modifiers::SHIFT | Modifiers::ALT,
        3,
    );
    s.push(Step::Do(|app| {
        check(
            "Shift Alt intersects ellipse",
            selected(app, 20, 20) && !selected(app, 100, 120),
            "",
        )
    }));
    shape(s, 0);
    drag(s, pos2(280.0, 190.0), pos2(40.0, 50.0), NONE, 4);
    s.push(Step::Do(|app| {
        check(
            "rectangle still fills the entire drag rectangle",
            !app.selection_ellipse && area(app) == 240.0 * 140.0,
            area(app),
        );
        app.deselect();
        app.view.angle = 0.0;
        app.view.mirror = false;
        app.view.fit(app.canvas_area, 320, 240);
        app.color = Color([255, 0, 0]);
        app.fill_layer();
    }));
    drag(s, pos2(160.0, 0.0), pos2(320.0, 240.0), NONE, 4);
    s.push(Step::Do(|app| {
        app.color = Color([0, 0, 255]);
        app.fill_layer();
    }));
    drag(s, pos2(0.0, 0.0), pos2(160.0, 240.0), NONE, 4);
    blur(s);
    s.push(Step::Do(|app| {
        check(
            "blur sampling defaults off",
            !app.blur_sample_outside,
            "runtime preference",
        );
        check(
            "menu opens gaussian blur",
            app.filter.as_ref().is_some_and(|d| {
                matches!(
                    d.shown,
                    Some(Command::GaussianBlur {
                        sample_outside: false,
                        ..
                    })
                )
            }),
            "",
        );
    }));
    s.push(Step::UiDrag("flt-radius", 0.2, Some(true)));
    s.push(Step::UiDrag("flt-radius", 0.2, Some(false)));
    s.extend((0..8).map(|_| Step::Wait));
    s.push(Step::WaitFilter);
    s.push(Step::Do(|app| {
        stash(
            "ui-gaps-radius",
            app.filter.as_ref().map_or(0.0, |d| d.vals[0]),
        );
        check(
            "blur radius changed through slider",
            stashed("ui-gaps-radius") > 5.0,
            stashed("ui-gaps-radius"),
        );
        blur_pixels(app, false, true);
    }));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| blur_pixels(app, false, false)));
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check(
            "undo restores red blue fixture",
            pixel(app, 158, 120, false) == [1.0, 0.0, 0.0, 1.0]
                && pixel(app, 160, 120, false) == [0.0, 0.0, 1.0, 1.0],
            "",
        )
    }));
    blur(s);
    s.push(Step::UiDrag("flt-radius", 0.2, Some(true)));
    s.push(Step::UiDrag("flt-radius", 0.2, Some(false)));
    s.push(Step::UiClick("flt-sample-outside"));
    s.extend((0..8).map(|_| Step::Wait));
    s.push(Step::WaitFilter);
    s.push(Step::Do(|app| {
        check(
            "sampling checkbox refreshes preview command",
            app.filter.as_ref().is_some_and(|d| {
                matches!(
                    d.shown,
                    Some(Command::GaussianBlur {
                        sample_outside: true,
                        ..
                    })
                ) && d.vals[0] == stashed("ui-gaps-radius")
            }),
            "same radius",
        );
        blur_pixels(app, true, true);
        check(
            "blur preview leaves document untouched",
            pixel(app, 158, 120, false) == [1.0, 0.0, 0.0, 1.0],
            "",
        );
    }));
    s.push(Step::Screenshot("blur-sample-outside.png"));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| blur_pixels(app, true, false)));
    blur(s);
    s.push(Step::Do(|app| {
        check(
            "blur sampling survives reopening after OK",
            app.filter.as_ref().is_some_and(|d| {
                matches!(
                    d.shown,
                    Some(Command::GaussianBlur {
                        sample_outside: true,
                        ..
                    })
                )
            }),
            "",
        )
    }));
    s.push(Step::UiClick("flt-sample-outside"));
    keys(s, Key::Escape, NONE);
    blur(s);
    s.push(Step::Do(|app| {
        check(
            "blur sampling survives reopening after Cancel",
            app.filter.as_ref().is_some_and(|d| {
                matches!(
                    d.shown,
                    Some(Command::GaussianBlur {
                        sample_outside: false,
                        ..
                    })
                )
            }),
            "",
        )
    }));
    keys(s, Key::Escape, NONE);
    keys(s, Key::D, CTRL);
    blur(s);
    s.push(Step::FrameCheck(|_, ctx| {
        check(
            "blur sampling disabled without selection",
            ctx.read_response(egui::Id::unique("flt-sample-outside"))
                .is_some_and(|r| r.sense == egui::Sense::hover()),
            "",
        );
    }));
    s.push(Step::UiClick("flt-sample-outside"));
    s.push(Step::Do(|app| {
        check(
            "disabled sampling checkbox cannot change preference",
            !app.blur_sample_outside,
            "",
        )
    }));
    s.push(Step::UiClick("flt-scale"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("flt-scale", 1, 3));
    s.push(Step::Wait);
    s.push(Step::UiDrag("flt-radius", 0.65, Some(true)));
    s.push(Step::UiDrag("flt-radius", 0.65, Some(false)));
    s.push(Step::Do(|app| {
        stash("large-blur-edge", pixel(app, 160, 120, false)[0]);
    }));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        check(
            "second blur scale applies a large radius",
            app.blur_scale == 1
                && app.blur_radius > 100.0
                && pixel(app, 160, 120, false)[0] > stashed("large-blur-edge") + 0.1,
            app.blur_radius,
        );
    }));
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check(
            "undo restores large blur edge",
            pixel(app, 160, 120, false)[0] == stashed("large-blur-edge"),
            "",
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        app.new_document(1280, 960, true);
        app.apply(Command::SelectRect {
            x0: 0.0,
            y0: 0.0,
            x1: 640.0,
            y1: 960.0,
            combine: Default::default(),
        });
        app.color = Color([200, 50, 110]);
        app.fill_layer();
        app.deselect();
        // Leave a redo step as well, so a leaked commit cannot pass this check.
        app.apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        });
        app.undo();
        *FILTER_BEFORE.lock().unwrap() = Some(FilterBaseline::capture(app));
    }));
    blur(s);
    s.push(Step::UiClick("flt-scale"));
    s.push(Step::Wait);
    s.push(Step::UiChoice("flt-scale", 2, 3));
    s.push(Step::WaitFilter);
    s.push(Step::MeasureFilterDrag(true));
    s.push(Step::UiDrag("flt-radius", 0.2, Some(true)));
    for f in [0.4, 0.7, 0.55, 0.85, 0.92, 0.98] {
        s.push(Step::UiDrag("flt-radius", f, None));
    }
    s.push(Step::UiDrag("flt-radius", 0.98, Some(false)));
    s.push(Step::MeasureFilterDrag(false));
    s.push(Step::WaitFilter);
    s.push(Step::Do(|app| {
        let doc = app.doc.editor.document();
        let mut exact = false;
        if let Some(d) = &app.filter
            && let Some(p) = &d.preview
            && let Some(cmd) = &d.shown
            && let Ok(expected) = sumi_core::preview_tiles(doc, cmd)
        {
            let mut actual = doc.raster(app.doc.active_layer).unwrap().tiles.clone();
            for (&k, tile) in p.as_stroke_preview().tiles {
                if tile.is_empty() {
                    actual.remove(&k);
                } else {
                    actual.insert(k, tile.clone());
                }
            }
            exact = expected == actual && !p.touched.is_empty();
        }
        check(
            "third blur scale shows the final drag exactly",
            app.blur_scale == 2 && app.blur_radius >= 950.0 && exact,
            app.blur_radius,
        );
        check(
            "preview preserves document and both history stacks",
            FILTER_BEFORE.lock().unwrap().as_ref() == Some(&FilterBaseline::capture(app)),
            "",
        );
    }));
    s.push(Step::UiDrag("flt-radius", 0.7, Some(true)));
    s.push(Step::CancelFilterInFlight);
    s.push(Step::Events(vec![Event::PointerButton {
        pos: pos2(0.0, 0.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: NONE,
    }]));
    s.push(Step::WaitFilterWorker);
    s.push(Step::Do(|app| {
        check(
            "cancelled blur leaves no late edit or history change",
            app.filter.is_none()
                && FILTER_BEFORE.lock().unwrap().take() == Some(FilterBaseline::capture(app)),
            "",
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("ui-gaps-tab") as usize);
    }));
}

/// Inspect the actual CPU textures, including the cache shared with a
/// parked document's reference view. The fixture has two horizontal tiles.
fn gradient_preview_lifecycle(s: &mut Vec<Step>) {
    use crate::ui::config::Rendering;
    const ORIGIN: Pos2 = pos2(0., 0.);
    const END: Pos2 = pos2(256., 0.);
    /// Selects the left tile only.
    const LEFT: Command = Command::SelectRect {
        x0: 0.,
        y0: 0.,
        x1: 256.,
        y1: 8.,
        combine: sumi_core::selection::Combine::Replace,
    };
    fn alpha(tiles: &crate::canvas::TileTextures, x: i32) -> Option<u8> {
        tiles.pixels.get(&(x, 0))?.get(3).copied()
    }
    s.push(Step::Context(|app, ctx| {
        stash("gradient-return-tab", app.active as f32);
        let mode = std::mem::replace(&mut app.ui_cfg.rendering, Rendering::Cpu);
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("gradient-rendering"), mode));
        app.new_document(272, 8, true);
        app.begin_gradient(ORIGIN);
        app.drag_gradient(END);
    }));
    s.push(Step::Do(|app| {
        check(
            "gradient visible before zero-length release",
            alpha(app.canvas_tiles(), 1) == Some(255),
            "",
        );
        app.drag_gradient(ORIGIN);
        app.release_gradient();
    }));
    s.push(Step::Context(|app, ctx| {
        check(
            "zero-length release clears displayed gradient",
            app.doc.grad.is_none()
                && alpha(app.canvas_tiles(), 0) == Some(0)
                && alpha(app.canvas_tiles(), 1) == Some(0)
                && app.doc.editor.undo_label().is_none(),
            "",
        );
        app.apply(LEFT);
        app.begin_gradient(ORIGIN);
        app.drag_gradient(END);
        app.release_gradient();
        app.update_gradient_preview(ctx);
        // Park before the CPU can consume the newly invalidated tiles.
        app.new_reference_view();
        stash("gradient-parked-tab", app.active as f32);
        app.new_document(8, 8, true);
    }));
    s.push(Step::Do(|app| {
        let (doc, tiles) = app.document_render_source(stashed("gradient-parked-tab") as usize);
        check(
            "parked reference shows the pending gradient",
            alpha(tiles, 0) == Some(255)
                && alpha(tiles, 1) == Some(0)
                && doc.layers[0].pixel(0, 0)[3] == 0.,
            "",
        );
        app.run_pending(crate::app::Pending::CloseDoc);
        check(
            "reactivated canvas retains gradient pixels",
            alpha(app.canvas_tiles(), 0) == Some(255),
            "",
        );
        // The selection changes under the waiting gradient. (Undo cannot do
        // this: it takes the gradient away first, checked at the end.)
        app.apply(Command::Deselect);
    }));
    // The preview is computed after this frame's canvas was brought up to
    // date, so the new extent shows in the frame after it.
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "deselecting extends pending gradient",
            alpha(app.canvas_tiles(), 1) == Some(255),
            format!(
                "alpha {:?} / {:?}, pending {}, selected {}, undo {:?}, status {}",
                alpha(app.canvas_tiles(), 0),
                alpha(app.canvas_tiles(), 1),
                app.doc.grad.is_some(),
                app.doc.editor.document().selection_bounds().is_some(),
                app.doc.editor.undo_label(),
                app.status,
            ),
        );
        app.apply(LEFT);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "selecting again removes old gradient extent",
            alpha(app.canvas_tiles(), 0) == Some(255) && alpha(app.canvas_tiles(), 1) == Some(0),
            "",
        );
        app.finish_gradient(true);
        let layer = &app.doc.editor.document().layers[0];
        check(
            "confirmed gradient matches the selection",
            layer.pixel(0, 0)[3] == 1. && layer.pixel(256, 0)[3] == 0.,
            "",
        );
        // Undo while a gradient waits takes only the gradient away.
        let steps = app.doc.editor.state_id();
        app.begin_gradient(END);
        app.drag_gradient(ORIGIN);
        app.release_gradient();
        let waiting = app.doc.grad.is_some();
        app.undo();
        check(
            "undo drops a pending gradient and keeps the steps before it",
            waiting
                && app.doc.grad.is_none()
                && app.doc.editor.state_id() == steps
                && app.doc.editor.document().selection_bounds().is_some(),
            format!("waiting {waiting}, undo {:?}", app.doc.editor.undo_label()),
        );
    }));
    s.push(Step::Context(|app, ctx| {
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("gradient-return-tab") as usize);
        app.ui_cfg.rendering = ctx.data_mut(|d| {
            d.remove_temp(egui::Id::unique("gradient-rendering"))
                .unwrap()
        });
    }));
}

/// Gradient (preview, then Enter), Shift+click straight line, the filter
/// dialogs with their preview, and the settings dialog. Everything is
/// undone at the end.
pub(super) fn illustration_tools(s: &mut Vec<Step>) {
    use crate::app::filters::FilterKind;
    const NONE: Modifiers = Modifiers::NONE;
    fn add_layer(app: &mut App, name: &str) {
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some(name.into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
        }
    }
    fn px_of(app: &App, x: i32, y: i32) -> [f32; 4] {
        app.doc
            .editor
            .document()
            .layer(app.doc.active_layer)
            .map_or([0.0; 4], |l| l.pixel(x, y))
    }
    s.push(Step::Do(|app| {
        add_layer(app, "gradient");
        app.color = Color([255, 0, 0]);
        app.bg_color = Color([0, 0, 255]);
        app.gradient = Default::default();
        app.set_canvas_tool(CanvasTool::Gradient);
    }));
    gradient_preview_lifecycle(s);
    drag(s, pos2(100.0, 100.0), pos2(1100.0, 100.0), NONE, 6);
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        let pending = app.doc.grad.as_ref().is_some_and(|g| !g.dragging);
        let p = px_of(app, 600, 400);
        check(
            "gradient waits for 确定 (preview only)",
            pending && p[3] == 0.0,
            format!("pending={pending} alpha={}", p[3]),
        );
    }));
    s.push(Step::Screenshot("gradient.png"));
    s.push(Step::Wait);
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let (a, b) = (px_of(app, 50, 400), px_of(app, 1150, 400));
        check(
            "Enter paints the gradient (red to blue)",
            app.doc.grad.is_none() && a[0] > 0.95 && a[2] < 0.05 && b[2] > 0.95 && b[0] < 0.05,
            format!("{a:?} {b:?}"),
        );
    }));
    // Shift+click: a straight line from the end of the last stroke
    s.push(Step::Do(|app| {
        add_layer(app, "line");
        app.color = Color::BLACK;
        app.set_brush_tool(ToolKind::Pencil);
    }));
    pen_line(s, pos2(100.0, 600.0), pos2(120.0, 600.0), 0.8, 4);
    click(s, pos2(700.0, 600.0), Modifiers::SHIFT);
    s.push(Step::Do(|app| {
        let mid = px_of(app, 400, 600)[3];
        check(
            "Shift+click draws a straight line",
            mid > 0.5,
            format!("alpha {mid}"),
        );
    }));
    // 色相/饱和度 on the gradient layer: preview, then Enter
    s.push(Step::Do(|app| {
        let below = layer_named(app.doc.editor.document(), "gradient").map(|l| l.id);
        if let Some(id) = below {
            app.set_active(id, false);
        }
        app.open_filter(FilterKind::HueSaturation);
        if let Some(f) = app.filter.as_mut() {
            f.vals = [180.0, 0.0, 0.0];
        }
    }));
    s.extend((0..4).map(|_| Step::Wait));
    s.push(Step::Do(|app| {
        let p = px_of(app, 50, 400);
        check(
            "hue/saturation previews without changing the layer",
            app.filter.is_some() && p[0] > 0.95,
            format!("{p:?}"),
        );
    }));
    s.push(Step::Screenshot("filter.png"));
    s.push(Step::Wait);
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let p = px_of(app, 50, 400);
        check(
            "hue +180 turns red into cyan",
            app.filter.is_none() && p[0] < 0.05 && p[1] > 0.95 && p[2] > 0.95,
            format!("{p:?}"),
        );
        app.open_filter(FilterKind::GaussianBlur);
        if let Some(f) = app.filter.as_mut() {
            f.vals[0] = 12.0;
        }
    }));
    s.extend((0..3).map(|_| Step::Wait));
    keys(s, Key::Enter, NONE);
    s.push(Step::Do(|app| {
        let edge = px_of(app, 0, 400)[3];
        check(
            "gaussian blur applied, the opaque layer stays opaque at the canvas edge",
            app.doc.editor.undo_label() == Some("gaussian blur") && edge > 0.99,
            format!("{:?} edge alpha {edge}", app.doc.editor.undo_label()),
        );
        // 选区笔 next
        app.select_selection_pen(false);
    }));
    pen_line(s, pos2(300.0, 700.0), pos2(500.0, 700.0), 1.0, 6);
    s.push(Step::Do(|app| {
        check(
            "the selection pen paints the selection",
            selected(app, 400, 700) && !selected(app, 400, 300),
            format!("target {:?}", app.edit_target()),
        );
        app.undo();
        app.set_brush_tool(app.tool.brush());
        app.open_settings();
    }));
    s.extend((0..3).map(|_| Step::Wait));
    s.push(Step::Screenshot("settings.png"));
    s.push(Step::Wait);
    keys(s, Key::Escape, NONE);
    s.push(Step::Do(|app| {
        check("Esc closes the settings dialog", app.settings.is_none(), "");
        // two layers, gradient, stroke, line, hue, blur
        for _ in 0..7 {
            app.undo();
        }
        let gone = layer_named(app.doc.editor.document(), "gradient").is_none()
            && layer_named(app.doc.editor.document(), "line").is_none();
        check("the illustration-tool steps undo cleanly", gone, "");
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
}

/// Replay the running session's journal from disk and compare it with the
/// document in the window.
pub(super) fn journal_check(app: &mut App, what: &str) {
    let name = format!("the journal replays to the same document ({what})");
    let Some(dir) = app.session_dir() else {
        check(&name, false, "no session");
        return;
    };
    let lines = std::fs::read_to_string(dir.join("journal.jsonl")).map_or(0, |t| t.lines().count());
    let replayed = sumi_format::history::replay(&dir, sumi_format::history::Replay::Full);
    let detail = match &replayed {
        Ok(ed) => format!(
            "{lines} lines; undo {:?} vs {:?}",
            ed.undo_label(),
            app.doc.editor.undo_label()
        ),
        Err(e) => e.to_string(),
    };
    check(
        &name,
        replayed.is_ok_and(|ed| {
            ed.document().render_rgba8() == app.doc.editor.document().render_rgba8()
                && ed.undo_label() == app.doc.editor.undo_label()
                && ed.redo_label() == app.doc.editor.redo_label()
                && ed.document().layer_infos() == app.doc.editor.document().layer_infos()
                && ed.document().selection_bounds() == app.doc.editor.document().selection_bounds()
        }),
        detail,
    );
}

/// Bucket, color picker, color swap, view rotation and mirror, merge down,
/// layer locks and unsaved-change tracking, through the window. Leaves the
/// picture as it was (everything is undone). The clipboard is not touched:
/// the test must not overwrite the user's clipboard.
pub(super) fn daily_features(s: &mut Vec<Step>) {
    const NONE: Modifiers = Modifiers::NONE;
    const ALT: Modifiers = Modifiers::ALT;
    const SHIFT: Modifiers = Modifiers::SHIFT;
    const CTRL: Modifiers = Modifiers::COMMAND;
    s.push(Step::Do(|app| {
        check("just opened: nothing unsaved", !app.modified(), "");
        if let Some(Outcome::LayerAdded { layer }) = app.apply(Command::AddLayer {
            name: Some("bucket".into()),
            above: Some(app.doc.active_layer),
            parent: None,
        }) {
            app.set_active(layer, false);
            stash("bucket", layer as f32);
        }
        app.color = Color([200, 20, 30]);
        app.set_canvas_tool(CanvasTool::Bucket);
        app.bucket.merged = false;
    }));
    // an empty layer is one connected area: the bucket fills all of it
    click(s, pos2(40.0, 40.0), NONE);
    s.push(Step::Do(|app| {
        let id = stashed("bucket") as LayerId;
        let p = app
            .doc
            .editor
            .document()
            .layer(id)
            .map_or([0.0; 4], |l| l.pixel(1100, 700));
        check(
            "bucket fills the empty layer",
            p[3] > 0.99 && p[0] > 0.7,
            format!("{p:?}"),
        );
        check("an edit marks the document unsaved", app.modified(), "");
        app.color = Color::BLACK;
        app.set_brush_tool(sumi_core::ToolKind::Pencil);
    }));
    // Alt+click with a brush picks the color under the pointer
    click(s, pos2(40.0, 40.0), ALT);
    s.push(Step::Do(|app| {
        check(
            "Alt+click picks the color",
            app.color == Color([200, 20, 30]),
            format!("{}", app.color),
        );
        app.bg_color = Color([1, 2, 3]);
    }));
    keys(s, Key::X, NONE);
    s.push(Step::Do(|app| {
        check(
            "X swaps foreground and background",
            app.color == Color([1, 2, 3]) && app.bg_color == Color([200, 20, 30]),
            format!("{} / {}", app.color, app.bg_color),
        );
    }));
    // the view turns and mirrors; painting still lands under the pointer
    keys(s, Key::PageDown, SHIFT);
    keys(s, Key::H, NONE);
    s.push(Step::Do(|app| {
        let v = app.view;
        check(
            "Shift+PageDown turns the view, H mirrors it",
            (v.angle.to_degrees() - 15.0).abs() < 0.1 && v.mirror,
            format!("{:.1}° mirror={}", v.angle.to_degrees(), v.mirror),
        );
        let area = app.canvas_area;
        let p = pos2(300.0, 200.0);
        let back = v.to_canvas(area, v.to_screen(area, p));
        check(
            "turned view maps screen and canvas both ways",
            (back - p).length() < 0.01,
            format!("{back:?}"),
        );
    }));
    keys(s, Key::Home, SHIFT);
    keys(s, Key::H, NONE);
    s.push(Step::Do(|app| {
        check(
            "Shift+Home and H put the view back",
            app.view.angle == 0.0 && !app.view.mirror,
            format!("{}", app.view.angle),
        );
    }));
    // Ctrl+E merges the bucket layer down; undo brings it back
    keys(s, Key::E, CTRL);
    s.push(Step::Do(|app| {
        let gone = app
            .doc
            .editor
            .document()
            .layer(stashed("bucket") as LayerId)
            .is_err();
        check("Ctrl+E merges down", gone, "");
    }));
    keys(s, Key::Z, CTRL);
    // a paint lock stops the pencil
    s.push(Step::Do(|app| {
        let id = stashed("bucket") as LayerId;
        app.set_active(id, false);
        app.apply(Command::SetLayer {
            layer: id,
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
    pen_line(s, pos2(100.0, 100.0), pos2(300.0, 120.0), 1.0, 6);
    s.push(Step::Do(|app| {
        check(
            "a locked layer refuses the pencil",
            app.status.contains("锁定") && app.doc.editor.undo_label() == Some("layer properties"),
            format!(
                "status={:?} undo={:?}",
                app.status,
                app.doc.editor.undo_label()
            ),
        );
    }));
    // undo the lock, the fill and the new layer
    keys(s, Key::Z, CTRL);
    keys(s, Key::Z, CTRL);
    keys(s, Key::Z, CTRL);
    s.push(Step::Do(|app| {
        check(
            "undone back to the saved state",
            !app.modified() && layer_named(app.doc.editor.document(), "bucket").is_none(),
            format!("undo={:?}", app.doc.editor.undo_label()),
        );
        app.color = Color::BLACK;
        app.bg_color = Color::WHITE;
    }));
}
