//! Document creation, file I/O and window title updates.

use super::settings::file_viewer::Destination;
use super::*;
use crate::i18n::{tr, trf};
use std::path::PathBuf;

/// Only a successful write releases the action that was waiting for a filename.
fn write_before_resuming(
    path: Option<PathBuf>,
    after_save: Option<Pending>,
    write: impl FnOnce(PathBuf) -> bool,
) -> Result<Option<Pending>, ()> {
    if path.is_some_and(write) {
        Ok(after_save)
    } else {
        Err(())
    }
}

/// Whether sumi only imports from and exports to files named like `path`.
/// Such a file is never a document's own file (`DocState::file`): 保存 writes
/// `.sai2` bytes to that path without asking, so it would replace someone's
/// PSD with something no other program opens.
pub(super) fn exchange_format(path: &std::path::Path) -> bool {
    has_extension(
        path,
        &["psd", "psb", "sai", "bmp", "tga", "png", "jpg", "jpeg"],
    )
}

/// Whether `path` ends in one of `extensions` (any case).
fn has_extension(path: &std::path::Path, extensions: &[&str]) -> bool {
    path.extension()
        .is_some_and(|ext| extensions.iter().any(|x| ext.eq_ignore_ascii_case(x)))
}

impl super::docs::DocState {
    /// An AI client opened `path` into this document. As in [`App::read_path`],
    /// an imported file only lends its name; 保存 then asks where to. So does
    /// a file that another tab has open (`taken`): the user may have changes
    /// there, and two tabs saving to one file would overwrite each other.
    pub(super) fn opened_by_client(&mut self, path: PathBuf, taken: bool) {
        if taken || exchange_format(&path) {
            self.doc_title = path.file_stem().map(|n| n.to_string_lossy().into_owned());
            self.imported_from = Some(path);
        } else {
            self.file = Some(path);
        }
        self.saved_state = self.editor.state_id();
    }

    /// An AI client saved this document to `path`. True when that was a real
    /// save: a Photoshop file does not hold everything sumi edits, so the
    /// document stays as unsaved as it was and keeps its own file.
    pub(super) fn saved_by_client(&mut self, path: PathBuf) -> bool {
        if exchange_format(&path) {
            return false;
        }
        self.saved_state = self.editor.state_id();
        self.file = Some(path);
        true
    }
}

impl App {
    pub fn new_document(&mut self, width: u32, height: u32, transparent: bool) {
        if self.mcp_running() {
            return;
        }
        let bg = if transparent {
            None
        } else {
            Some(Color::WHITE)
        };
        match Document::new(width, height, bg) {
            Ok(doc) => {
                self.install(Editor::new(doc), None, None);
                self.mark_saved();
                self.opened(trf(
                    "新画布 {width}×{height}",
                    &[("width", &width), ("height", &height)],
                ));
            }
            Err(e) => self.status = format!("⚠ {}", crate::i18n::error_text(&e)),
        }
    }

    /// Open a document in a new view.
    pub(super) fn replace_document(&mut self, doc: Document) {
        self.install(Editor::new(doc), None, None);
    }

    pub(super) fn file_dialog(&self, export: bool) -> rfd::FileDialog {
        let c = &self.ui_cfg;
        let remembered = if export {
            c.remember_export_folder
                .then_some(c.last_export_folder.as_deref())
                .flatten()
        } else {
            c.remember_open_folder
                .then_some(c.last_open_folder.as_deref())
                .flatten()
        };
        let folder =
            remembered.or_else(|| self.doc.file.as_deref().and_then(std::path::Path::parent));
        let dialog = crate::ui::file_dialog::new();
        match folder {
            Some(p) => dialog.set_directory(p),
            None => dialog,
        }
    }

    pub(super) fn remember_folder(&mut self, path: &std::path::Path, export: bool) {
        let folder = path.parent().map(std::path::Path::to_path_buf);
        if export {
            self.ui_cfg.last_export_folder = folder;
        } else {
            self.ui_cfg.last_open_folder = folder;
        }
    }

    pub fn open_dialog(&mut self) {
        self.finish_text(true);
        if let Some(paths) = self
            .file_dialog(false)
            .add_filter("SAI / Photoshop", &["sai2", "sai", "psd", "psb"])
            .add_filter("SAI 2", &["sai2"])
            .add_filter("SAI Ver.1", &["sai"])
            .add_filter("Photoshop", &["psd", "psb"])
            .add_filter(
                tr("图像 (PNG / JPEG / BMP / TGA)"),
                &["png", "jpg", "jpeg", "bmp", "tga"],
            )
            .pick_files()
        {
            if let Some(last) = paths.last() {
                self.remember_folder(last, false);
            }
            self.open_paths(paths);
        }
    }

    /// Another start of sumi handed over its files (a double-click in
    /// Explorer while sumi runs): come to the front and open them like
    /// picked files. A start without files only brings sumi to the front.
    pub(super) fn open_handed_over(&mut self, frame: &eframe::Frame, files: Vec<PathBuf>) {
        crate::single_instance::bring_to_front(frame);
        self.open_paths(files);
    }

    /// SAI opens several picked files one after another. A file that is
    /// already open asks "reopen?" first; the files after it wait for
    /// that answer instead of replacing the question.
    pub fn open_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.open_queue.extend(paths);
        self.open_queued();
    }

    /// Opens waiting files until one of them asks a question.
    pub(super) fn open_queued(&mut self) {
        while self.unsaved.is_none() && !self.modal_open() && !self.busy() {
            let Some(path) = self.open_queue.pop_front() else {
                break;
            };
            self.open_path(&path);
        }
    }

    pub fn open_path(&mut self, path: &std::path::Path) {
        self.finish_text(true);
        if let Some(index) = self.tab_for_path(path) {
            // Commit the target's previews before the prompt checks its saved state.
            self.finish_reopen_edits(index);
            self.unsaved = Some(Pending::Reopen(index, path.to_owned()));
        } else {
            self.read_path(path, false);
        }
    }

    pub(super) fn read_path(&mut self, path: &std::path::Path, reopening: bool) {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        if matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg")) {
            let loaded = (|| -> sumi_core::Result<Editor> {
                let bytes = std::fs::read(path)?;
                let (width, height, rgba) = io::decode_image(&bytes)?;
                let doc = Document::new(width, height, None)?;
                let mut editor = Editor::new(doc);
                editor.apply(Command::PasteImage {
                    name: path.file_stem().map(|s| s.to_string_lossy().into_owned()),
                    above: None,
                    x: 0,
                    y: 0,
                    width,
                    height,
                    rgba,
                })?;
                // The picture is how this document starts, not an edit in
                // it: undoing must not empty the canvas.
                Ok(Editor::new(editor.document().clone()))
            })();
            match loaded {
                Ok(editor) => {
                    self.install(editor, None, None);
                    self.mark_saved();
                    self.doc.imported_from = Some(path.to_owned());
                    self.doc.doc_title = path.file_stem().map(|n| n.to_string_lossy().into_owned());
                    self.ui_cfg.add_recent(path);
                    self.opened(trf("已打开 {path}", &[("path", &path.display())]));
                }
                Err(e) => {
                    self.status = trf(
                        "⚠ 打开失败：{error}",
                        &[("error", &crate::i18n::error_text(&e))],
                    )
                }
            }
            return;
        }
        let imported = match ext.as_deref() {
            Some("sai") => Some(sumi_format::load_sai1(path)),
            Some("psd" | "psb") => Some(sumi_format::load_psd(path)),
            _ => sumi_format::BitmapFormat::from_path(path).map(|format| format.load(path)),
        };
        if let Some(result) = imported {
            match result {
                Ok(loaded) => {
                    // not a .sai2 file: 保存 asks for a name
                    self.install(Editor::new(loaded.doc), None, None);
                    if ext.as_deref() == Some("sai") {
                        // Imported SAI1 layers need a first save to a new .sai2.
                        self.doc.saved_state = super::docs::NEVER_SAVED;
                        let current = self.doc.editor.document().file_extra.current_layer;
                        self.set_active(current, false);
                    } else {
                        self.mark_saved();
                    }
                    self.doc.imported_from = Some(path.to_owned());
                    self.doc.doc_title = path.file_stem().map(|n| n.to_string_lossy().into_owned());
                    self.opened(trf("已打开 {path}", &[("path", &path.display())]));
                    self.doc.open_warnings = loaded.warnings;
                    self.ui_cfg.add_recent(path);
                }
                Err(e) => {
                    self.status = trf(
                        "⚠ 打开失败：{error}",
                        &[("error", &crate::i18n::error_text(&e))],
                    )
                }
            }
            return;
        }
        match sumi_format::load(path) {
            Ok(loaded) => {
                let restored = if reopening {
                    self.install(Editor::new(loaded.doc), Some(path.to_owned()), None);
                    None
                } else {
                    self.open_with_history(path, loaded.doc)
                };
                self.mark_saved();
                self.opened(match restored {
                    Some(n) if n > 0 => trf(
                        "已打开 {path}（已恢复编辑历史，可撤销）",
                        &[("path", &path.display())],
                    ),
                    _ => trf("已打开 {path}", &[("path", &path.display())]),
                });
                self.doc.open_warnings = loaded.warnings;
                self.ui_cfg.add_recent(path);
            }
            Err(e) => {
                self.status = trf(
                    "⚠ 打开失败：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                )
            }
        }
    }

    fn sai1_source(&self) -> Option<&std::path::Path> {
        self.doc.imported_from.as_deref().filter(|source| {
            source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sai"))
        })
    }

    pub(super) fn choose_save_path(
        &mut self,
        ctx: &egui::Context,
        act: &Act,
        after_save: Option<Pending>,
    ) {
        let as_new = *act != Act::Save;
        if (as_new || self.doc.file.is_none())
            && (self.ui_cfg.use_file_viewer || *act == Act::SaveInViewer)
        {
            self.show_file_viewer(ctx, Destination::Save { as_new }, after_save);
        } else {
            let path = self.native_save_path(as_new);
            self.save_chosen_path(path, after_save);
        }
    }

    /// Synchronous save for the native save-changes dialog.
    pub fn save(&mut self, save_as: bool) {
        let path = self.native_save_path(save_as);
        self.save_chosen_path(path, None);
    }

    fn native_save_path(&mut self, save_as: bool) -> Option<PathBuf> {
        self.finish_document_edits();
        Some(match (&self.doc.file, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let name = self
                    .doc
                    .file
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{}.sai2", self.doc_name()));
                let p = crate::ui::file_dialog::new()
                    .add_filter("SAI 2", &["sai2"])
                    .set_file_name(name)
                    .save_file()?;
                if p.extension().is_none() {
                    p.with_extension("sai2")
                } else {
                    p
                }
            }
        })
    }

    pub(super) fn save_chosen_path(&mut self, path: Option<PathBuf>, after_save: Option<Pending>) {
        self.save_chosen_path_as(path, after_save, false);
    }

    /// `new`: the name did not exist when it was chosen, so a file that
    /// appeared there since is not replaced.
    pub(super) fn save_chosen_path_as(
        &mut self,
        path: Option<PathBuf>,
        after_save: Option<Pending>,
        new: bool,
    ) {
        match write_before_resuming(path, after_save, |p| self.save_to_as(p, new)) {
            Ok(Some(action)) => self.run_pending(action),
            Ok(None) => {}
            Err(()) => self.cancel_pending(),
        }
    }

    /// Commit a save after the destination has been chosen.
    pub(crate) fn save_to(&mut self, path: PathBuf) -> bool {
        self.save_to_as(path, false)
    }

    pub(crate) fn save_to_as(&mut self, path: PathBuf, new: bool) -> bool {
        let ext = path.extension().unwrap_or_default();
        if ext.eq_ignore_ascii_case("sai")
            || (self.sai1_source().is_some() && !ext.eq_ignore_ascii_case("sai2"))
        {
            self.status = tr("⚠ SAI Ver.1 工程为只读，请另存为 .sai2").into();
            return false;
        }
        // A name typed into the system's dialog can have any extension.
        if exchange_format(&path) {
            self.status = format!(
                "⚠ {}",
                trf("当前格式要求 .{ext} 扩展名", &[("ext", &"sai2")])
            );
            return false;
        }
        let saved = if new {
            sumi_format::save_new(self.doc.editor.document(), &path)
        } else {
            sumi_format::save(self.doc.editor.document(), &path)
        };
        match saved {
            Ok(()) => {
                // Before the journal: it decides by the file whether this
                // document is recorded.
                self.doc.file = Some(path.clone());
                self.journal_saved(&path);
                self.claim_file(&path);
                self.opened(trf("已保存 {path}", &[("path", &path.display())]));
                self.ui_cfg.add_recent(&path);
                self.mark_saved();
                true
            }
            Err(sumi_format::Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.status = trf(
                    "⚠ 保存期间 {path} 已被其他程序创建，未将其覆盖。请重新保存。",
                    &[("path", &path.display())],
                );
                false
            }
            Err(e) => {
                self.status = trf(
                    "⚠ 保存失败：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                );
                false
            }
        }
    }

    /// Keep the window title in sync with the open file.
    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let star = if self.modified() { "*" } else { "" };
        let title = format!("{star}{} — sumi", self.doc_name());
        if title != self.title_shown {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title_shown = title;
        }
    }

    pub(super) fn export_jpeg(&mut self, quality: u8, sampling: sumi_format::Subsampling) {
        self.export_flat("JPEG", &["jpg", "jpeg"], |doc, path| {
            sumi_format::export_jpeg(doc, path, quality, sampling)
        });
    }

    pub(super) fn export_bitmap(&mut self, format: sumi_format::BitmapFormat, alpha: bool) {
        let ext = format.extension();
        self.export_flat(&ext.to_uppercase(), &[ext], |doc, path| {
            format.export(doc, path, Some(alpha))
        });
    }

    fn export_flat<E: std::error::Error + 'static>(
        &mut self,
        label: &str,
        extensions: &[&str],
        write: impl FnOnce(&Document, &std::path::Path) -> Result<(), E>,
    ) {
        self.finish_document_edits();
        let ext = extensions[0];
        let path = if let Some(dir) = std::env::var_os("SUMI_SELFTEST") {
            std::path::PathBuf::from(dir).join(format!("menu-export.{ext}"))
        } else {
            let Some(path) = self
                .file_dialog(true)
                .add_filter(label, extensions)
                .set_file_name(format!("{}.{ext}", self.doc_name()))
                .save_file()
            else {
                return;
            };
            if path.extension().is_none() {
                path.with_extension(ext)
            } else {
                path
            }
        };
        if !self.export_name_fits(&path, extensions) {
            return;
        }
        self.remember_folder(&path, true);
        self.status = match write(self.doc.editor.document(), &path) {
            Ok(()) => {
                self.ui_cfg.add_recent(&path);
                trf("已导出 {path}", &[("path", &path.display())])
            }
            Err(e) => trf(
                "⚠ 导出失败：{error}",
                &[("error", &crate::i18n::error_text(&e))],
            ),
        };
    }

    pub fn export_png(&mut self) {
        self.export_flat("PNG", &["png"], io::write_png);
    }

    /// Whether an export may be written to `path`; says why not in the
    /// status line. The system's dialog lets a name keep any extension that
    /// Windows knows, so typing the drawing's own `.sai2` name into 导出
    /// PNG would replace the layered original with a flat picture.
    pub(super) fn export_name_fits(&mut self, path: &std::path::Path, extensions: &[&str]) -> bool {
        let fits = has_extension(path, extensions);
        if !fits {
            self.status = format!(
                "⚠ {}",
                trf("当前格式要求 .{ext} 扩展名", &[("ext", &extensions[0])])
            );
        }
        fits
    }
}

/// The topmost raster layer of a document in the order the layer panel
/// shows it (a folder's contents above the layers below the folder), so a
/// freshly opened file starts on a layer that can be painted.
pub fn top_raster(doc: &Document) -> LayerId {
    doc.walk()
        .iter()
        .rev()
        .find(|l| l.is_raster())
        .map(|l| l.id)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_take_only_names_of_their_own_format() {
        let fits = |name: &str, ext: &[&str]| has_extension(std::path::Path::new(name), ext);
        assert!(fits("a.PNG", &["png"]));
        assert!(fits("a.jpeg", &["jpg", "jpeg"]));
        assert!(!fits("drawing.sai2", &["png"]));
        assert!(!fits("drawing", &["png"]));
        assert!(!fits("a.psd", &["psb"]));
    }

    #[test]
    fn choosing_a_path_writes_before_releasing_close() {
        let chosen = PathBuf::from("drawing.sai2");
        let mut written = None;
        let next = write_before_resuming(Some(chosen.clone()), Some(Pending::CloseDoc), |path| {
            written = Some(path);
            true
        });
        assert_eq!(written, Some(chosen));
        assert!(matches!(next, Ok(Some(Pending::CloseDoc))));
    }

    #[test]
    fn cancelling_the_picker_neither_writes_nor_releases_close() {
        let next = write_before_resuming(None, Some(Pending::CloseDoc), |_| {
            panic!("cancelled save wrote")
        });
        assert!(next.is_err());
    }

    #[test]
    fn failed_write_stops_quit_document_close_batch_close_and_reopen() {
        let path = PathBuf::from("drawing.sai2");
        for action in [
            Pending::Close,
            Pending::CloseDoc,
            Pending::CloseAllViews,
            Pending::Reopen(1, path.clone()),
        ] {
            let next = write_before_resuming(Some(path.clone()), Some(action), |_| false);
            assert!(next.is_err());
        }
    }

    fn painted() -> super::super::docs::DocState {
        let mut doc =
            super::super::docs::DocState::new(Editor::new(Document::new(4, 4, None).unwrap()));
        let layer = doc.active_layer;
        doc.editor
            .apply(Command::Fill {
                layer,
                color: Color::BLACK,
                opacity: 1.0,
                target: Target::Pixels,
            })
            .unwrap();
        doc
    }

    /// A-07: 保存 writes native bytes to `file`, so an imported or exported
    /// file must never get there, and an export must not end "unsaved".
    #[test]
    fn a_client_file_in_another_format_is_not_the_documents_own() {
        for name in ["a.psd", "a.PSB", "a.bmp", "a.tga"] {
            let mut doc = painted();
            doc.opened_by_client(PathBuf::from(name), false);
            assert_eq!(doc.file, None, "{name}");
            assert_eq!(doc.imported_from, Some(PathBuf::from(name)));
            assert_eq!(doc.doc_title.as_deref(), Some("a"));
            assert_eq!(doc.saved_state, doc.editor.state_id());

            let mut doc = painted();
            doc.file = Some(PathBuf::from("own.sai2"));
            let before = doc.saved_state;
            assert!(!doc.saved_by_client(PathBuf::from(name)), "{name}");
            assert_eq!(doc.file, Some(PathBuf::from("own.sai2")));
            assert_eq!(doc.saved_state, before);
            assert_ne!(doc.saved_state, doc.editor.state_id(), "still unsaved");
        }
        let mut doc = painted();
        assert!(doc.saved_by_client(PathBuf::from("b.sai2")));
        assert_eq!(doc.file, Some(PathBuf::from("b.sai2")));
        assert_eq!(doc.saved_state, doc.editor.state_id());
        doc.opened_by_client(PathBuf::from("c.sai2"), false);
        assert_eq!(doc.file, Some(PathBuf::from("c.sai2")));
        let mut doc = painted();
        doc.opened_by_client(PathBuf::from("c.sai2"), true);
        assert_eq!(doc.file, None, "another tab owns it");
        assert_eq!(doc.doc_title.as_deref(), Some("c"));
        assert_eq!(doc.saved_state, doc.editor.state_id());
    }
}
