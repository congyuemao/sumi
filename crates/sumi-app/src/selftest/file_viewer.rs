use super::*;
use crate::app::{Act, Pending};
use crate::ui::config::UiConfig;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const FOLDER: &str = "画稿";
const SOURCE: &str = "viewer-source.sai2";
const COPY: &str = "viewer-copy.sai2";
const ROW: &str = "file viewer fixture row";

/// Exercise both picker preferences. The original format-option tests drive
/// the native-picker branch, whose fixture destination is already supplied.
pub(super) fn native_picker(app: &mut App) {
    stash(
        "viewer-before-native-test",
        u8::from(app.ui_cfg.use_file_viewer) as f32,
    );
    app.ui_cfg.use_file_viewer = false;
}

pub(super) fn restore_picker(app: &mut App) {
    app.ui_cfg.use_file_viewer = stashed("viewer-before-native-test") != 0.;
}

/// Reserve a fresh directory so rerunning against the same SUMI_SELFTEST never
/// overwrites an earlier result or opens an unexpected overwrite prompt.
fn fixture() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let root = std::path::absolute(std::env::var_os("SUMI_SELFTEST").unwrap()).unwrap();
        for i in 1.. {
            let path = root.join(format!("file-viewer-{i}"));
            match std::fs::create_dir(&path) {
                Ok(()) => return path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create file viewer fixture {}: {e}", path.display()),
            }
        }
        unreachable!()
    })
}

fn row(name: &'static str) -> Step {
    Step::UiNamedId(ROW, egui::Id::unique(("viewer-entry", name)))
}

/// The file list arrives on a worker. Defer this fixture's real click until
/// the matching row exists. After the deadline the regular click check fails.
pub(super) fn wait_for_row(step: &Step, present: bool, ctx: &egui::Context) -> bool {
    let Step::UiNamedId(ROW, id) = step else {
        return false;
    };
    let timer = id.with("selftest-row-deadline");
    ctx.data_mut(|d| {
        if present {
            d.remove::<Instant>(timer);
            return false;
        }
        let start = *d.get_temp_mut_or_insert_with(timer, Instant::now);
        if start.elapsed() < Duration::from_secs(10) {
            return true;
        }
        d.remove::<Instant>(timer);
        false
    })
}

fn confirm_is_visible(ctx: &egui::Context) -> bool {
    ctx.read_response(egui::Id::unique(("viewer-confirm", "close")))
        .is_some()
}

fn file_menu(s: &mut Vec<Step>, mnemonic: &str) {
    s.extend([
        Step::OpenMenu(Key::F),
        Step::Hold(Modifiers::NONE),
        Step::Events(vec![Event::Text(mnemonic.to_owned())]),
        Step::Wait,
    ]);
}

fn check_menu_mark(app: &App, expected: bool) {
    use crate::ui::menu::{Entry, Mark};
    let menus = app.menus();
    let checked = menus[0].entries.iter().any(|e| {
        matches!(
            e,
            Entry::Item {
                enabled: true,
                action: Act::ToggleFileViewer,
                mark: Mark::Check(on),
                ..
            } if *on == expected
        )
    });
    check(
        "file menu check matches viewer preference",
        checked && app.ui_cfg.use_file_viewer == expected,
        expected,
    );
}

fn check_picker(ctx: &egui::Context, name: &str, save: bool) {
    let visible = |id| ctx.read_response(egui::Id::unique(id)).is_some();
    check(
        name,
        visible("viewer-accept") && visible("viewer-format") == save,
        "file viewer",
    );
}

fn save_as_name(s: &mut Vec<Step>, stem: &str) {
    s.push(row(SOURCE)); // Wait until this session's directory listing is ready.
    s.push(Step::UiClick("viewer-name"));
    keys(s, Key::A, Modifiers::COMMAND);
    s.push(Step::Events(vec![Event::Text(stem.to_owned())]));
    s.push(Step::UiClick("viewer-accept"));
}

fn choose_save_in_prompt(s: &mut Vec<Step>) {
    // The viewer first draws on the frame after the prompt handles the click.
    s.extend([
        Step::Wait,
        Step::DialogButton("sumi-unsaved", 0),
        Step::Wait,
        Step::Wait,
    ]);
}

fn menu_and_shortcuts(s: &mut Vec<Step>) {
    file_menu(s, "V");
    s.push(Step::Do(|app| {
        check_menu_mark(app, false);
        app.ui_cfg.use_file_viewer = false;
    }));
    file_menu(s, "F");
    s.push(Step::FrameCheck(|_, ctx| {
        check_picker(ctx, "forced Open with viewer preference off", false)
    }));
    s.push(Step::UiClick("viewer-cancel"));
    file_menu(s, "L");
    s.push(Step::FrameCheck(|_, ctx| {
        check_picker(
            ctx,
            "forced Save As on a named canvas with preference off",
            true,
        )
    }));
    s.push(Step::UiClick("viewer-cancel"));
    file_menu(s, "V");
    s.push(Step::Do(|app| {
        check_menu_mark(app, true);
        // Exercise the shortcut cases independently of the menu assertion.
        app.ui_cfg.use_file_viewer = true;
    }));
    keys(s, Key::O, Modifiers::COMMAND);
    s.push(Step::FrameCheck(|_, ctx| {
        check_picker(ctx, "Ctrl+O opens the viewer", false)
    }));
    s.push(Step::UiClick("viewer-cancel"));
    keys(s, Key::S, Modifiers::COMMAND | Modifiers::SHIFT);
    s.push(Step::FrameCheck(|_, ctx| {
        check_picker(ctx, "Ctrl+Shift+S chooses a new path", true)
    }));
    s.push(Step::UiClick("viewer-cancel"));
}

fn save_before_closing(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("close-file-return", app.active as f32);
        stash("close-file-tabs", app.doc_count() as f32);
        stash("close-file-floats", app.reference_views.len() as f32);
        app.new_document(22, 10, true);
        let first = app.active;
        app.new_document(20, 12, true);
        app.new_reference_view();
        app.switch_doc(first);
        app.new_reference_view();
        app.new_view();
    }));
    // The floating views just opened may have taken the keyboard focus, or the
    // whole program may be in the background: egui then ignores held modifiers,
    // and Alt+F would open no menu.
    s.push(Step::Context(|_, ctx| {
        ctx.with_plugin(|p: &mut ViewInput| p.focused = Some(egui::ViewportId::ROOT));
    }));
    file_menu(s, "C");
    s.push(Step::Context(|app, ctx| {
        ctx.with_plugin(|p: &mut ViewInput| p.focused = None);
        check(
            "File menu closes only the chosen document's docked and floating views",
            app.unsaved.is_none()
                && app.doc.editor.document().width == 20
                && app.doc_count() == stashed("close-file-tabs") as usize + 1
                && app.reference_views.len() == stashed("close-file-floats") as usize + 1
                && app
                    .reference_views
                    .last()
                    .is_some_and(|v| v.document == app.active_doc()),
            format!(
                "unsaved {}, width {}, {} views (had {}), {} floating (had {}), menu open {}, modal {}, busy {}, viewer open {}, view hidden {}, status {}",
                app.unsaved.is_some(),
                app.doc.editor.document().width,
                app.doc_count(),
                stashed("close-file-tabs"),
                app.reference_views.len(),
                stashed("close-file-floats"),
                app.menu.is_open(),
                app.modal_open(),
                app.busy(),
                app.file_viewer_open(),
                app.active_view_hidden(),
                app.status,
            ),
        );
        app.run_act(Act::CloseFile, ctx);
        app.switch_doc(stashed("close-file-return") as usize);
    }));
    s.push(Step::Do(|app| {
        stash("viewer-prior-tabs", app.doc_count() as f32);
        app.new_document(23, 11, false);
        app.new_layer();
        app.ui_cfg.last_open_folder = Some(fixture().join(FOLDER));
        app.ui_cfg.viewer_details = true;
    }));
    keys(s, Key::S, Modifiers::COMMAND);
    s.push(Step::FrameCheck(|_, ctx| {
        check_picker(ctx, "Ctrl+S on a pathless canvas asks for a name", true)
    }));
    s.push(Step::UiClick("viewer-cancel"));
    s.push(Step::Do(|app| {
        check(
            "cancelling Ctrl+S keeps the same unsaved canvas",
            app.settings.is_none()
                && app.doc.file.is_none()
                && app.modified()
                && app.doc.editor.document().width == 23
                && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1,
            app.doc_name(),
        );
    }));
    for cancel in [true, false] {
        s.push(Step::Context(|app, ctx| {
            let original = app.active;
            app.new_view();
            app.new_reference_view();
            app.run_act(Act::CloseFile, ctx);
            check(
                "File Close leaves only the original view at the save prompt",
                app.active == original
                    && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1
                    && app
                        .reference_views
                        .iter()
                        .all(|v| v.document != app.active_doc())
                    && matches!(app.unsaved, Some(Pending::CloseDoc)),
                app.doc_name(),
            );
        }));
        choose_save_in_prompt(s);
        s.push(Step::FrameCheck(|app, ctx| {
            check_picker(ctx, "save before closing chooses a location", true);
            check(
                "close waits for the write",
                app.doc.file.is_none()
                    && app.modified()
                    && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1,
                app.doc_name(),
            );
        }));
        if cancel {
            s.push(Step::UiClick("viewer-cancel"));
            s.push(Step::Do(|app| {
                check(
                    "cancelled save cancels the close",
                    app.doc_count() == stashed("viewer-prior-tabs") as usize + 1
                        && app.modified()
                        && app.doc.file.is_none()
                        && app.unsaved.is_none()
                        && app.settings.is_none()
                        && !fixture().join(FOLDER).join("close-save.sai2").exists(),
                    app.doc_name(),
                )
            }));
        } else {
            save_as_name(s, "close-save");
            s.push(Step::Do(|app| {
                let path = fixture().join(FOLDER).join("close-save.sai2");
                check(
                    "saved canvas can be reopened after its tab closes",
                    app.doc_count() == stashed("viewer-prior-tabs") as usize
                        && app.doc.file == Some(fixture().join(FOLDER).join(COPY))
                        && sumi_format::load(&path).is_ok_and(|f| {
                            (f.doc.width, f.doc.height, f.doc.layers.len()) == (23, 11, 2)
                        }),
                    path.display(),
                );
            }));
        }
    }
}

fn batch_close_and_quit(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        app.new_document(17, 8, false);
        app.new_layer();
        app.new_document(19, 9, false);
        app.new_layer();
        app.run_act(Act::CloseAllViews, ctx);
    }));
    choose_save_in_prompt(s);
    save_as_name(s, "batch-save");
    s.push(Step::Do(|app| {
        let path = fixture().join(FOLDER).join("batch-save.sai2");
        check(
            "batch close saves one tab and asks about the next dirty tab",
            sumi_format::load(&path).is_ok_and(|f| (f.doc.width, f.doc.height) == (19, 9))
                && matches!(app.unsaved, Some(Pending::CloseAllViews))
                && app.doc.editor.document().width == 17
                && app.modified()
                && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1,
            path.display(),
        );
    }));
    choose_save_in_prompt(s);
    s.push(Step::UiClick("viewer-cancel"));
    s.push(Step::Context(|app, ctx| {
        check(
            "cancel stops the batch at the second tab",
            app.unsaved.is_none()
                && app.settings.is_none()
                && app.doc.file.is_none()
                && app.modified()
                && app.doc.editor.document().width == 17
                && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1,
            app.doc_name(),
        );
        app.run_act(Act::Exit, ctx);
        check(
            "quit asks about the remaining dirty canvas",
            matches!(app.unsaved, Some(Pending::Close)) && app.doc.editor.document().width == 17,
            app.doc_name(),
        );
    }));
    choose_save_in_prompt(s);
    s.push(Step::UiClick("viewer-cancel"));
    s.push(Step::Do(|app| {
        check(
            "cancel in the save viewer abandons quit",
            app.unsaved.is_none()
                && app.settings.is_none()
                && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1
                && app.modified()
                && app.doc.editor.document().width == 17,
            app.doc_name(),
        );
        app.run_pending(Pending::CloseDoc);
    }));
}

fn save_before_reopening(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        let original_tab = app.active;
        let image = fixture().join(FOLDER).join("export.jpg");
        app.open_path(&image);
        stash(
            "viewer-import-layers",
            app.doc.editor.document().layers.len() as f32,
        );
        app.new_layer();
        app.switch_doc(original_tab);
        // Request the already-open image from a different, named document.
        app.open_path(&image);
    }));
    choose_save_in_prompt(s);
    save_as_name(s, "before-reopen");
    s.push(Step::Do(|app| {
        let path = fixture().join(FOLDER).join("before-reopen.sai2");
        let original_layers = stashed("viewer-import-layers") as usize;
        check(
            "reopen saves edits from the target tab then reloads the original image",
            sumi_format::load(&path).is_ok_and(|f| f.doc.layers.len() == original_layers + 1)
                && app.doc.file.is_none()
                && !app.modified()
                && app.doc_name() == "export"
                && app.doc.editor.document().layers.len() == original_layers
                && app.doc_count() == stashed("viewer-prior-tabs") as usize + 1,
            path.display(),
        );
        app.run_pending(Pending::CloseDoc);
    }));
}

/// Files that another start of sumi handed over open on the next frame; a
/// start without files changes nothing.
fn handed_over_files_open(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("handed-over-tabs", app.doc_count() as f32);
        crate::single_instance::deliver(Vec::new());
        crate::single_instance::deliver(vec![fixture().join(FOLDER).join("parked-gradient.sai2")]);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let path = fixture().join(FOLDER).join("parked-gradient.sai2");
        check(
            "a file handed over by another start of sumi opens",
            app.doc_count() == stashed("handed-over-tabs") as usize + 1
                && app.doc.file.as_deref() == Some(path.as_path())
                && app.unsaved.is_none(),
            format!("tabs={} file={:?}", app.doc_count(), app.doc.file),
        );
        app.run_pending(Pending::CloseDoc);
    }));
}

/// Reopening a file whose document waits in another view with a gradient
/// still open paints the gradient into that document without switching to it.
fn reopen_paints_a_parked_gradient(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        stash("parked-gradient-return", app.active as f32);
        app.new_document(64, 8, true);
        app.doc.file = Some(fixture().join(FOLDER).join("parked-gradient.sai2"));
        app.run_act(Act::Save, ctx);
        app.begin_gradient(pos2(0., 0.));
        app.drag_gradient(pos2(64., 0.));
        app.release_gradient();
        stash("parked-gradient-tab", app.active as f32);
        app.switch_doc(stashed("parked-gradient-return") as usize);
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| {
        let tab = stashed("parked-gradient-tab") as usize;
        let back = stashed("parked-gradient-return") as usize;
        let pending = app
            .parked_doc(app.tab_document(tab))
            .is_some_and(|d| d.grad.is_some() && d.editor.undo_label().is_none());
        app.open_path(&fixture().join(FOLDER).join("parked-gradient.sai2"));
        let painted = app
            .parked_doc(app.tab_document(tab))
            .is_some_and(|d| d.grad.is_none() && d.editor.undo_label().is_some());
        check(
            "reopening paints a parked document's gradient and stays in the current view",
            pending
                && painted
                && app.active == back
                && matches!(app.unsaved, Some(Pending::Reopen(i, _)) if i == tab),
            format!("pending={pending} painted={painted} active={}", app.active),
        );
    }));
    s.push(Step::Wait);
    keys(s, Key::Escape, Modifiers::NONE);
    s.push(Step::Do(|app| {
        app.switch_doc(stashed("parked-gradient-tab") as usize);
        app.run_pending(Pending::CloseDoc);
        check(
            "closing the gradient document returns to the view before it",
            app.unsaved.is_none() && app.active == stashed("parked-gradient-return") as usize,
            app.active,
        );
    }));
}

pub(super) fn file_viewer(s: &mut Vec<Step>) {
    s.push(Step::Context(|app, ctx| {
        let child = fixture().join(FOLDER);
        std::fs::create_dir(&child).unwrap();
        let doc = Document::new(13, 7, None).unwrap();
        sumi_format::save(&doc, &child.join(SOURCE)).unwrap();
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::unique("viewer-test-config"), app.ui_cfg.clone());
        });
        app.ui_cfg.use_file_viewer = true;
        app.ui_cfg.file_bookmarks.clear();
        app.ui_cfg.remember_open_folder = true;
        app.ui_cfg.last_open_folder = Some(fixture().to_owned());
        app.run_act(Act::Open, ctx);
    }));
    s.extend([row(FOLDER), Step::UiClick("viewer-accept"), row(SOURCE)]);
    s.push(Step::UiClick("viewer-accept"));
    s.push(Step::Context(|app, ctx| {
        let path = fixture().join(FOLDER).join(SOURCE);
        let doc = app.doc.editor.document();
        let opened = app.doc.file.as_ref() == Some(&path) && (doc.width, doc.height) == (13, 7);
        check(
            "file viewer opens selected canvas in subdirectory",
            opened,
            path.display(),
        );
        if opened {
            app.run_act(Act::SaveAs, ctx);
        }
    }));
    // This local directory was loaded once already. Wait for its listing
    // before writing the name. Selecting SOURCE also checks its visibility.
    s.push(row(SOURCE));
    s.push(Step::UiClick("viewer-name"));
    keys(s, Key::A, Modifiers::COMMAND);
    s.push(Step::Events(vec![Event::Text("viewer-copy".into())]));
    s.push(Step::UiClick("viewer-accept"));
    s.push(Step::Context(|app, ctx| {
        let path = fixture().join(FOLDER).join(COPY);
        let valid = sumi_format::load(&path)
            .is_ok_and(|loaded| (loaded.doc.width, loaded.doc.height) == (13, 7));
        check(
            "file viewer Save As writes a readable canvas with the chosen name",
            valid && app.doc.file.as_ref() == Some(&path),
            path.display(),
        );
        if valid && app.doc.file.as_ref() == Some(&path) {
            app.ui_cfg.remember_export_folder = true;
            app.ui_cfg.last_export_folder = path.parent().map(Path::to_owned);
            app.run_act(Act::ExportJpeg, ctx);
        }
    }));
    s.push(row(SOURCE));
    s.push(Step::UiClick("viewer-jpeg-preview-open"));
    s.push(Step::Wait);
    s.push(Step::DialogButton("viewer-jpeg-preview", 0));
    s.push(Step::Wait);
    s.push(Step::UiClick("viewer-name"));
    keys(s, Key::A, Modifiers::COMMAND);
    s.push(Step::Events(vec![Event::Text("export".into())]));
    s.push(Step::UiClick("viewer-accept"));
    s.push(Step::Context(|app, ctx| {
        let parent = fixture().join(FOLDER);
        let bytes = std::fs::read(parent.join("export.jpg")).unwrap_or_default();
        check(
            "file viewer JPEG export preserves the editable file",
            app.doc.file == Some(parent.join(COPY))
                && io::decode_image(&bytes).is_ok_and(|(w, h, _)| (w, h) == (13, 7)),
            bytes.len(),
        );
        app.run_act(Act::Open, ctx);
    }));
    s.push(row(COPY));
    s.push(Step::UiClick("viewer-delete"));
    s.push(Step::Wait);
    s.push(Step::FrameCheck(|_, ctx| {
        let path = fixture().join(FOLDER).join(COPY);
        check(
            "file viewer asks before moving a file to the recycle bin",
            confirm_is_visible(ctx) && path.is_file(),
            path.display(),
        );
    }));
    s.push(Step::DialogButton("viewer-confirm", 1));
    s.push(Step::Wait);
    s.push(Step::FrameCheck(|_, ctx| {
        let path = fixture().join(FOLDER).join(COPY);
        check(
            "cancelling file viewer deletion keeps the selected file",
            !confirm_is_visible(ctx) && path.is_file(),
            path.display(),
        );
    }));
    s.push(Step::UiClick("viewer-rename"));
    s.push(Step::Wait);
    s.push(Step::FrameCheck(|_, ctx| {
        check(
            "file viewer asks for the new name before renaming",
            confirm_is_visible(ctx)
                && ctx
                    .read_response(egui::Id::unique("viewer-confirm-name"))
                    .is_some(),
            COPY,
        );
    }));
    s.push(Step::UiClick("viewer-confirm-name"));
    keys(s, Key::A, Modifiers::COMMAND);
    s.push(Step::Events(vec![Event::Text("renamed.sai2".into())]));
    s.push(Step::DialogButton("viewer-confirm", 1));
    s.push(Step::Wait);
    s.push(Step::UiClick("viewer-new"));
    s.push(Step::Wait);
    s.push(Step::DialogButton("viewer-confirm", 0));
    s.push(row("新建文件夹"));
    s.push(Step::UiNamedId(
        "收藏夹",
        egui::Id::unique(("viewer-tab", 1usize)),
    ));
    s.push(Step::UiClick("viewer-new-group"));
    s.push(Step::Wait);
    s.push(Step::DialogButton("viewer-confirm", 0));
    s.push(Step::Wait);
    s.push(Step::UiClick("viewer-add"));
    s.push(Step::Wait);
    s.push(Step::DialogButton("viewer-confirm", 0));
    s.push(Step::Do(|app| {
        use crate::ui::config::FileBookmark;
        let parent = fixture().join(FOLDER);
        let path = parent.join("新建文件夹");
        check(
            "new folder and grouped bookmark have separate storage",
            path.is_dir()
                && !parent.join("新建收藏夹目录").exists()
                && matches!(app.ui_cfg.file_bookmarks.as_slice(),
                [FileBookmark::Folder { children, .. }] if matches!(children.as_slice(),
                    [FileBookmark::Link { target, .. }] if target == &path)),
            path.display(),
        );
    }));
    s.push(Step::UiClick("viewer-cancel"));
    menu_and_shortcuts(s);
    save_before_closing(s);
    batch_close_and_quit(s);
    save_before_reopening(s);
    reopen_paints_a_parked_gradient(s);
    handed_over_files_open(s);
    s.push(Step::Context(|app, ctx| {
        let child = fixture().join(FOLDER);
        let copy = child.join(COPY);
        check(
            "cancelling file viewer rename leaves the original name",
            copy.is_file() && !child.join("renamed.sai2").exists(),
            copy.display(),
        );
        if app
            .doc
            .file
            .as_ref()
            .is_some_and(|p| p.starts_with(fixture()))
        {
            app.run_pending(Pending::CloseDoc);
        }
        if let Some(original) =
            ctx.data(|d| d.get_temp::<UiConfig>(egui::Id::unique("viewer-test-config")))
        {
            app.ui_cfg = original;
        }
    }));
}
