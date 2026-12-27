//! Small things that happen while painting with several pictures open:
//! saving over another tab's file, saving while typing, a menu or a ruler in
//! the way of a drag, a pinch, a file dropped at the wrong moment.

use super::*;

const NONE: Modifiers = Modifiers::NONE;

fn file(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SUMI_SELFTEST").unwrap()).join(name)
}

pub(super) fn everyday(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("everyday-first", app.active as f32);
        // two tabs with a file each, then the second saved over the first's
        app.new_document(200, 160, false);
        let first = app.active;
        app.new_layer();
        let saved = app.save_to(file("everyday-a.sai2"));
        app.new_document(200, 160, false);
        let own = app.save_to(file("everyday-b.sai2")) && app.save_to(file("everyday-a.sai2"));
        check(
            "saving over another tab's file leaves that tab unsaved",
            saved && own && !app.modified() && app.view_info(first).1,
            &app.status,
        );
        app.switch_doc(first);
        check(
            "and without a file of its own",
            app.doc.file.is_none() && app.doc_name() == "everyday-a",
            format!("{:?}", app.doc.file),
        );
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
    s.extend([Step::Wait, Step::Wait]);
    save_while_typing(s);
    menu_during_a_drag(s);
    click_that_closes_a_ruler_menu(s);
    cancelled_stroke(s);
    undo_of_unfinished_things(s);
    dropped_files_wait(s);
    s.push(Step::Do(|app| {
        app.set_brush_tool(ToolKind::Pencil);
        app.run_pending(crate::app::Pending::CloseDoc);
        app.switch_doc(stashed("everyday-first") as usize);
    }));
}

fn save_while_typing(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| app.set_canvas_tool(CanvasTool::Text)));
    click(s, pos2(40., 60.), NONE);
    s.push(Step::Events(vec![Event::Text("ab".into())]));
    s.push(Step::Wait);
    keys(s, Key::S, Modifiers::COMMAND);
    s.push(Step::Do(|app| {
        let layers = sumi_format::load(&file("everyday-a.sai2")).map(|l| l.doc.layers.len());
        check(
            "Ctrl+S while typing finishes the text and saves it",
            app.text_edit.is_none()
                && !app.modified()
                && layers
                    .as_ref()
                    .is_ok_and(|&n| n == app.doc.editor.document().layers.len()),
            format!("{layers:?}, {}", app.status),
        );
        app.undo();
        app.set_brush_tool(ToolKind::Pencil);
    }));
    s.push(Step::Wait);
}

fn menu_during_a_drag(s: &mut Vec<Step>) {
    let at = pos2(60., 60.);
    s.push(Step::Mouse(vec![MouseEvent::DownMod(at, Modifiers::ALT)]));
    // keeps Alt held, as the hand does
    s.push(Step::OpenMenu(Key::E));
    s.push(Step::Do(|app| {
        check(
            "Alt+letter opens no menu while a color is being picked",
            !app.menu.is_open() && app.busy(),
            format!("menu {}, busy {}", app.menu.is_open(), app.busy()),
        );
    }));
    s.push(Step::Mouse(vec![MouseEvent::Up(at)]));
    s.push(Step::Hold(NONE));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        check(
            "letting go ends the picking",
            !app.busy(),
            "nothing follows the pointer",
        );
    }));
}

fn click_that_closes_a_ruler_menu(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        app.toggle_ruler();
        stash("everyday-state", app.doc.editor.state_id() as f32);
    }));
    s.push(Step::Wait);
    s.push(Step::Mouse(vec![MouseEvent::Right(pos2(20., 20.))]));
    s.push(Step::Wait);
    // away from the menu, which opens down and to the right of the pointer
    click(s, pos2(8., 8.), NONE);
    s.push(Step::Do(|app| {
        check(
            "a click that closes the ruler's menu does not paint",
            app.doc.editor.state_id() == stashed("everyday-state") as u64 && !app.busy(),
            app.doc.editor.undo_label().unwrap_or("nothing"),
        );
    }));
    click(s, pos2(8., 8.), NONE);
    s.push(Step::Do(|app| {
        check(
            "the next click paints again",
            app.doc.editor.state_id() != stashed("everyday-state") as u64,
            app.doc.editor.undo_label().unwrap_or("nothing"),
        );
        app.undo();
        app.toggle_ruler();
    }));
    s.push(Step::Wait);
}

/// What a second finger does to the first one's stroke.
fn cancelled_stroke(s: &mut Vec<Step>) {
    s.push(Step::Mouse(vec![MouseEvent::Down(pos2(30., 90.))]));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(150., 90.))]));
    s.push(Step::Do(|app| {
        check("a stroke is being drawn", app.busy(), "before the cancel");
        stash("everyday-state", app.doc.editor.state_id() as f32);
        app.cancel_stroke();
    }));
    s.push(Step::Mouse(vec![MouseEvent::Move(pos2(150., 120.))]));
    s.push(Step::Mouse(vec![MouseEvent::Up(pos2(150., 120.))]));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::Do(|app| {
        check(
            "a cancelled stroke leaves no step",
            app.doc.editor.state_id() == stashed("everyday-state") as u64 && !app.busy(),
            app.doc.editor.undo_label().unwrap_or("nothing"),
        );
        app.selftest_shown_pixels_match("after a cancelled stroke");
    }));
}

fn undo_of_unfinished_things(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        app.new_document(120, 90, false);
        app.set_canvas_tool(CanvasTool::Gradient);
        check("a new canvas has nothing to undo", !app.can_undo(), "");
    }));
    s.extend([Step::Wait, Step::Wait]);
    drag(s, pos2(20., 20.), pos2(90., 60.), NONE, 3);
    s.push(Step::Do(|app| {
        let offered = app.can_undo();
        app.undo();
        check(
            "undo is offered for a gradient that is not applied yet",
            offered && !app.can_undo(),
            format!("offered {offered}"),
        );
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
}

fn dropped_files_wait(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        stash("everyday-tabs", app.doc_count() as f32);
        app.run_act(crate::app::Act::GrowDialog(true), ctx);
        app.dropped.push(file("everyday-b.sai2"));
    }));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::Do(|app| {
        check(
            "a file dropped during a dialog waits",
            app.doc_count() == stashed("everyday-tabs") as usize && app.dropped.len() == 1,
            app.doc_count(),
        );
        app.doc.grow_dlg = None;
    }));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::Do(|app| {
        check(
            "and opens when the dialog is closed",
            app.doc_count() == stashed("everyday-tabs") as usize + 1
                && app.doc.file.as_deref() == Some(file("everyday-b.sai2").as_path()),
            format!("{:?}", app.doc.file),
        );
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
}
