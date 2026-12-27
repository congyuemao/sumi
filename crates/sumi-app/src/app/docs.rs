//! Documents and their views. Every entry of the view selector (the tab bar)
//! is a view of one document. Each view has its own zoom, rotation, flip
//! and position. SAI 2 keeps its views in a per-document list. Closing a
//! view skips the save prompt while another view of that document remains.
//! All views of a document share its editor, history, selection, previews
//! and tile textures.
//!
//! Inactive documents are parked in `App::docs`; the slot of the active one
//! is None, because it is moved to `App::doc` whole. Exactly one slot is
//! None, and it is the active view's document. The active view's navigation
//! (zoom, position...) lives in fields of App; the other views keep theirs
//! in [`ViewTab`]. Pen-layer drags are the one exception: they live in
//! `App::pen` while their document is active, and `activate_doc` swaps them.
//!
//! View-to-canvas mapping and batch closing adapted from GrazySAI,
//! main.rs::{TabView, request_close_view, drop_views_of, close_all_step}
//! (MIT, 0dece6ff075471c662c1aaf62d67ff750df37fc9; see THIRD-PARTY-NOTICES.md).

use super::*;
use crate::i18n::{tr, trf};

/// `DocState::saved_state` of a document that is saved nowhere in the form
/// it has (recovered, imported from SAI Ver.1, or left over from a lost AI
/// call): no editor ever has this state number.
pub(super) const NEVER_SAVED: u64 = u64::MAX;

/// One view: which document it shows and, while it is not the active view,
/// its parked navigation.
pub(super) struct ViewTab {
    pub(super) id: u64,
    pub(super) document: usize,
    pub(super) view: View,
    pub(super) needs_fit: bool,
    auto_fit: bool,
    last_area_size: egui::Vec2,
    last_doc_size: (u32, u32),
    pending_zoom: Option<f32>,
    /// When this view was last activated. Larger values are more recent,
    /// matching the order SAI 2 uses for its windows.
    pub(super) used: u64,
    /// Minimizing a view in SAI 2 hides it from the view area. Its tab
    /// stays in the selector so a click can show the view again.
    pub(super) hidden: bool,
    /// Restored (not maximized) views are windows in the view area: where
    /// this one is, relative to the area's corner (made on first show).
    pub(super) frame: Option<egui::Rect>,
    /// The window's place in the cascade. As in SAI 2, the nth view starts
    /// (n mod 10) × 26 px in from the corner.
    pub(super) cascade: u32,
}

impl ViewTab {
    /// A new view fits the canvas to the window, up to 100% zoom. It
    /// starts at zero rotation with no flip, as in SAI 2.
    pub(super) fn new(document: usize) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            document,
            view: View::default(),
            needs_fit: true,
            auto_fit: true,
            last_area_size: egui::Vec2::ZERO,
            last_doc_size: (0, 0),
            pending_zoom: None,
            used: 0,
            hidden: false,
            frame: None,
            cascade: 0,
        }
    }
}

/// The view selector's entries, in tab order.
pub(super) struct Tabs(pub(super) Vec<ViewTab>);

/// What closing one view does.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CloseStep {
    /// Other views still show the document: only this view goes, no prompt.
    View,
    /// The document's last view, with unsaved changes: ask first.
    AskToSave,
    /// The document's last view, saved: the document closes.
    Document,
}

impl Tabs {
    pub(super) fn with_first(document: usize) -> Self {
        Self(vec![ViewTab::new(document)])
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn index_of(&self, id: u64) -> Option<usize> {
        self.0.iter().position(|tab| tab.id == id)
    }

    pub(super) fn document(&self, index: usize) -> usize {
        self.0[index].document
    }

    /// Append a new view to the end of the selector, as in SAI 2, and
    /// return its index.
    pub(super) fn push(&mut self, document: usize) -> usize {
        let cascade = self.0.iter().map(|t| t.cascade + 1).max().unwrap_or(0);
        self.0.push(ViewTab {
            cascade,
            ..ViewTab::new(document)
        });
        let index = self.0.len() - 1;
        self.touch(index);
        index
    }

    /// View `index` was made active: it is now the most recently used.
    pub(super) fn touch(&mut self, index: usize) {
        let newest = self.0.iter().map(|t| t.used).max().unwrap_or(0);
        self.0[index].used = newest + 1;
    }

    /// Another view of the same document.
    pub(super) fn sibling(&self, index: usize) -> Option<usize> {
        let document = self.document(index);
        (0..self.len()).find(|&i| i != index && self.document(i) == document)
    }

    /// The view to show for `document`: the active one if it shows it.
    pub(super) fn view_of(&self, document: usize, active: usize) -> usize {
        if self.document(active) == document {
            active
        } else {
            (0..self.len())
                .find(|&i| self.document(i) == document)
                .expect("each document has a view")
        }
    }

    /// When view `index` closes, pick the most recently used remaining
    /// view, giving visible views priority as in SAI 2.
    pub(super) fn after_close(&self, index: usize) -> usize {
        // shown views first (the walk skips hidden ones); with none shown
        // the most recent hidden one, which stays hidden
        (0..self.len())
            .filter(|&i| i != index)
            .max_by_key(|&i| (!self.0[i].hidden, self.0[i].used))
            .expect("another view")
    }

    pub(super) fn hidden(&self, index: usize) -> bool {
        self.0[index].hidden
    }

    pub(super) fn close_step(&self, index: usize, modified: impl Fn(usize) -> bool) -> CloseStep {
        if self.sibling(index).is_some() {
            CloseStep::View
        } else if modified(self.document(index)) {
            CloseStep::AskToSave
        } else {
            CloseStep::Document
        }
    }

    /// Remove view `index`, keeping `active` on the same view (the caller
    /// moves away from a closing active view first).
    pub(super) fn remove(&mut self, index: usize, active: &mut usize) {
        self.0.remove(index);
        if *active > index {
            *active -= 1;
        }
    }

    /// The document slot `document` was removed (its views already were):
    /// the slots above it shift down.
    pub(super) fn document_removed(&mut self, document: usize) {
        debug_assert!(self.0.iter().all(|t| t.document != document));
        for tab in &mut self.0 {
            if tab.document > document {
                tab.document -= 1;
            }
        }
    }
}

/// Everything that belongs to one document rather than to the window. The
/// active document is `App::doc`; switching documents swaps the whole
/// struct, so a field added here can never leak into another document.
pub(crate) struct DocState {
    pub(crate) editor: Editor,
    pub(super) mcp_tools: sumi_mcp::SumiServer,
    pub(super) tiles: TileTextures,
    /// Tiles a finished preview left on screen; redrawn next frame.
    pub(super) stale_tiles: HashSet<TileKey>,
    /// The press-to-release drag on the canvas, if any.
    pub(super) drag: Option<drag::Drag>,
    /// `Editor::state_id` when the document was last saved or opened.
    pub(super) saved_state: u64,
    /// The journal of the current document (crash recovery, disk history).
    pub(super) session: Option<Session>,
    pub(super) session_record: bool,
    /// Why this document is not being recorded for recovery, for the status
    /// bar. Kept (unlike the status text itself, which the next message
    /// replaces) until a recording starts.
    pub(super) record_problem: Option<String>,
    /// The 尺子 menu's ruler (not saved with the document, as in SAI).
    pub(crate) ruler: Ruler,
    /// Perspective grid editing state.
    pub(super) grids: persgrid::GridState,
    pub(super) pers_rulers: persruler::RulerState,
    pub(crate) active_layer: LayerId,
    /// Paint on the active layer's mask instead of its pixels (SAI: the
    /// mask thumbnail is clicked).
    pub(crate) edit_mask: bool,
    /// Folders shown closed in the layer panel.
    pub(crate) collapsed: HashSet<LayerId>,
    /// Layers picked with Shift+click besides the active one (for 组合).
    pub(crate) multi: HashSet<LayerId>,
    /// A layer being dragged in the layer panel.
    pub(crate) layer_drag: Option<LayerId>,
    // 单独显示 / marked folders belong to each canvas
    pub(crate) visibility: crate::layers::visibility::Visibility,
    pub(crate) sel_drag: Option<SelDrag>,
    pub(crate) transform: Option<Transform>,
    pub(crate) ants: Ants,
    /// Latest pressure from the active backend (None = mouse, use 1.0).
    pub(super) pen_force: Option<f32>,
    /// Only the viewport that began a gesture may feed it pointer samples.
    pub(super) canvas_gesture: Option<egui::ViewportId>,
    /// The finger that began the current touch on this canvas.
    pub(super) finger: Option<egui::TouchId>,
    pub(super) cursor_canvas: Option<Pos2>,
    pub(crate) grad: Option<gradient::GradDrag>,
    pub(super) shape_seq: u64,
    pub(super) text_seq: u64,
    pub(crate) grow_dlg: Option<GrowDialog>,
    pub(crate) canvas_dlg: Option<CanvasSizeDialog>,
    pub(crate) image_dlg: Option<ImageSizeDialog>,
    /// Text being edited in the layer-name field.
    pub(crate) rename_buf: Option<(LayerId, String)>,
    /// The .sai2 file the document was opened from or last saved to.
    pub(super) imported_from: Option<std::path::PathBuf>,
    pub(crate) file: Option<std::path::PathBuf>,
    /// Notes from the last open (approximated or skipped parts), shown in a window.
    /// Kept as notices so they follow a language change while shown.
    pub(crate) open_warnings: Vec<sumi_core::Notice>,
    /// The layer panel's own state.
    pub(crate) layer_ui: crate::layers::LayerPanel,
    /// Where the last brush stroke ended (layer and point): Shift+click
    /// draws a straight line from there, as in SAI.
    pub(super) last_stroke_end: Option<(LayerId, StrokePoint)>,
    /// The name of a new, never saved document (新建画布N) and how many
    /// were made.
    pub(crate) doc_title: Option<String>,
    /// The pen-layer drags of this document while it is parked (the active
    /// document's are in `App::pen`).
    pen_gestures: pen::PenGestures,
}

impl DocState {
    pub(super) fn new(ed: Editor) -> Self {
        // Evaluate the metadata before moving the editor.
        let active_layer = top_raster(ed.document());
        Self {
            editor: ed,
            mcp_tools: sumi_mcp::SumiServer::default()
                .with_preset_file(UiConfig::path().with_file_name("mcp-brush-presets.json")),
            tiles: TileTextures::default(),
            stale_tiles: HashSet::new(),
            drag: None,
            saved_state: 0,
            session: None,
            session_record: true,
            record_problem: None,
            ruler: Ruler::default(),
            grids: persgrid::GridState::default(),
            pers_rulers: Default::default(),
            active_layer,
            edit_mask: false,
            collapsed: HashSet::new(),
            multi: HashSet::new(),
            layer_drag: None,
            visibility: Default::default(),
            sel_drag: None,
            transform: None,
            ants: Ants::default(),
            pen_force: None,
            canvas_gesture: None,
            finger: None,
            cursor_canvas: None,
            grad: None,
            shape_seq: 0,
            text_seq: 0,
            grow_dlg: None,
            canvas_dlg: None,
            image_dlg: None,
            rename_buf: None,
            imported_from: None,
            file: None,
            open_warnings: Vec::new(),
            layer_ui: crate::layers::LayerPanel::default(),
            last_stroke_end: None,
            doc_title: None,
            pen_gestures: Default::default(),
        }
    }
}

/// A test for paths that name the same file as `path`, also when they are
/// written differently (relative, another case, through a link).
fn same_file(path: &std::path::Path) -> impl Fn(&std::path::Path) -> bool {
    let canonical = path.canonicalize().ok();
    move |p| {
        if p == path {
            return true;
        }
        canonical
            .as_ref()
            .zip(p.canonicalize().ok())
            .is_some_and(|(a, b)| {
                a == &b
                    || (cfg!(windows)
                        && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
            })
    }
}

struct ViewerPathChange<'a> {
    old: &'a std::path::Path,
    new: Option<&'a std::path::Path>,
}

impl ViewerPathChange<'_> {
    /// Retarget a matching path. Return false if its target was recycled.
    fn keep_path(&self, path: &mut std::path::PathBuf) -> bool {
        let absolute;
        let source = if path.is_relative() {
            absolute = std::path::absolute(&*path).ok();
            absolute.as_deref().unwrap_or(path)
        } else {
            path.as_path()
        };
        let Some(suffix) = crate::environment::strip_base(source, self.old) else {
            return true;
        };
        let Some(new) = self.new else { return false };
        *path = if suffix.as_os_str().is_empty() {
            new.to_owned()
        } else {
            new.join(suffix)
        };
        true
    }

    fn open_queue(&self, paths: &mut std::collections::VecDeque<std::path::PathBuf>) {
        paths.retain_mut(|path| self.keep_path(path));
    }

    fn document(
        &self,
        file: &mut Option<std::path::PathBuf>,
        source: &mut Option<std::path::PathBuf>,
        title: &mut Option<String>,
    ) {
        if let Some(recycled) = file.take_if(|p| !self.keep_path(p)) {
            *title = recycled
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned());
        }
        if let Some(p) = source {
            let old_name = p.file_stem().map(|s| s.to_owned());
            if !self.keep_path(p) {
                *source = None;
            } else if file.is_none() && p.file_stem() != old_name.as_deref() {
                *title = p.file_stem().map(|s| s.to_string_lossy().into_owned());
            }
        }
    }
}

impl DocState {
    /// This document comes back with `tool` in hand. A click-by-click lasso
    /// left open here belongs to the lasso tool; with another one its next
    /// corner would take the first brush stroke.
    fn drop_unfinished_lasso(&mut self, tool: Option<CanvasTool>) {
        if tool != Some(CanvasTool::Lasso) && self.sel_drag.as_ref().is_some_and(|d| d.polygon) {
            self.sel_drag = None;
        }
    }

    /// Another picture was written over this document's file. What this one
    /// shows is on disk nowhere now, so it counts as unsaved, and saving it
    /// asks for a name instead of silently writing over the other picture.
    pub(super) fn file_replaced(&mut self) {
        if let Some(path) = self.file.take() {
            self.doc_title = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            self.saved_state = NEVER_SAVED;
        }
    }

    /// The file viewer renamed or recycled something. A document whose file
    /// went to the recycle bin counts as unsaved: closing its tab would
    /// otherwise throw away the last copy at hand without asking.
    fn source_moved(&mut self, change: &ViewerPathChange) {
        let had_source = self.file.is_some() || self.imported_from.is_some();
        change.document(&mut self.file, &mut self.imported_from, &mut self.doc_title);
        if had_source && self.file.is_none() && self.imported_from.is_none() {
            self.saved_state = NEVER_SAVED;
        }
    }

    /// Refresh the visible restored tabs of a parked document together.
    pub(super) fn sync_parked_regions(
        &mut self,
        ctx: &egui::Context,
        regions: &[crate::canvas::ViewRegion],
    ) {
        let Some((&region, extra)) = regions.split_first() else {
            return;
        };
        self.tiles
            .invalidate_document(&mut self.editor, &mut self.stale_tiles);
        let preview = super::navigator::display_preview(
            self.drag.stroke(),
            None,
            super::canvas_view::layer_preview(self.drag.move_drag(), &self.transform, &self.grad),
        );
        self.tiles.ensure_views(
            ctx,
            self.editor.document(),
            self.editor.state_id(),
            preview.as_ref(),
            region,
            extra,
        );
    }

    /// A menu/shortcut may park a document before its last dirty tiles were
    /// uploaded. Flush those into the same cache used by its main canvas.
    pub(super) fn sync_parked_view(&mut self, ctx: &egui::Context, area: Rect, view: &View) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.tiles.forget_view(ctx.viewport_id());
            return;
        }
        self.tiles
            .invalidate_document(&mut self.editor, &mut self.stale_tiles);
        let preview = super::navigator::display_preview(
            self.drag.stroke(),
            None,
            super::canvas_view::layer_preview(self.drag.move_drag(), &self.transform, &self.grad),
        );
        let doc = self.editor.document();
        let region = crate::canvas::ViewRegion::new(doc, area, view, ctx.pixels_per_point());
        self.tiles.ensure(
            ctx,
            self.editor.document(),
            self.editor.state_id(),
            preview.as_ref(),
            region,
        );
    }
}

impl App {
    /// A parked document (for the self-test); `None` for the active one.
    pub(crate) fn parked_doc(&self, document: usize) -> Option<&DocState> {
        self.docs.get(document)?.as_ref()
    }

    /// The document slot of the active view.
    pub(crate) fn active_doc(&self) -> usize {
        self.tabs.document(self.active)
    }

    /// The document slot that view `index` shows.
    pub(crate) fn tab_document(&self, index: usize) -> usize {
        self.tabs.document(index)
    }

    /// The picture of view `index` (shared by every view of its document).
    pub(crate) fn document_render_source(
        &self,
        index: usize,
    ) -> (&sumi_core::Document, &TileTextures) {
        self.doc_render_source(self.tabs.document(index))
    }

    /// The picture of document slot `document`.
    pub(crate) fn doc_render_source(
        &self,
        document: usize,
    ) -> (&sumi_core::Document, &TileTextures) {
        match &self.docs[document] {
            Some(d) => (d.editor.document(), &d.tiles),
            None => (self.doc.editor.document(), &self.doc.tiles),
        }
    }

    pub(super) fn clear_document_tiles(&mut self) {
        self.gpu_display.reset_document();
        self.doc.tiles.clear();
        for doc in self.docs.iter_mut().flatten() {
            doc.tiles.clear();
        }
    }

    pub(super) fn set_document_history_limits(&mut self) {
        let limit = self.ui_cfg.history_steps.clamp(1, 100000);
        self.doc.editor.set_history_limit(limit);
        for doc in self.docs.iter_mut().flatten() {
            doc.editor.set_history_limit(limit);
        }
    }

    /// The number of views in the selector (several may show one document).
    pub(crate) fn doc_count(&self) -> usize {
        self.tabs.len()
    }

    /// Name and unsaved state of document slot `document`: saving is per
    /// document, so every view of it shows the same.
    pub(super) fn doc_status(&self, document: usize) -> (String, bool) {
        if let Some(d) = &self.docs[document] {
            let name = d
                .file
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|n| n.to_string_lossy().into_owned())
                .or_else(|| d.doc_title.clone())
                .unwrap_or_else(|| trf("新建画布{n}", &[("n", &1)]));
            (name, d.editor.state_id() != d.saved_state)
        } else {
            (self.doc_name(), self.modified())
        }
    }

    /// The selector shows the document's name and unsaved state alongside
    /// each view's own zoom, displayed as a whole percentage in SAI 2.
    pub(crate) fn view_info(&self, index: usize) -> (String, bool, f32) {
        let zoom = if index == self.active {
            self.view.zoom
        } else {
            self.tabs.0[index].view.zoom
        };
        let (name, modified) = self.doc_status(self.tabs.document(index));
        (name, modified, zoom)
    }

    pub(crate) fn viewer_path_changed(
        &mut self,
        old: &std::path::Path,
        new: Option<&std::path::Path>,
        after_save: &mut Option<Pending>,
    ) {
        let old = std::path::absolute(old).unwrap_or_else(|_| old.to_owned());
        if let Some(new) = new {
            // keep crash-recovery history linked to the renamed file: the
            // open documents' sessions and the ended ones on disk
            let sessions = std::iter::once(&mut self.doc.session)
                .chain(self.docs.iter_mut().flatten().map(|d| &mut d.session));
            for session in sessions.flatten() {
                let _ = session.moved(&old, new);
            }
            sumi_format::history::moved(&self.history_root, &old, new);
        }
        let change = ViewerPathChange { old: &old, new };
        self.doc.source_moved(&change);
        for doc in self.docs.iter_mut().flatten() {
            doc.source_moved(&change);
        }
        change.open_queue(&mut self.open_queue);
        self.ui_cfg.recent.retain_mut(|p| change.keep_path(p));
        self.ui_cfg
            .last_open_folder
            .take_if(|p| !change.keep_path(p));
        self.ui_cfg
            .last_export_folder
            .take_if(|p| !change.keep_path(p));
        after_save.take_if(|pending| match pending {
            Pending::Reopen(_, path) | Pending::OpenPath(path) => !change.keep_path(path),
            _ => false,
        });
    }

    /// The active document was just written to `path`. Any other document
    /// that called this file its own has lost it: see
    /// [`DocState::file_replaced`].
    pub(super) fn claim_file(&mut self, path: &std::path::Path) {
        let matches = same_file(path);
        for doc in self.docs.iter_mut().flatten() {
            if doc.file.as_deref().is_some_and(&matches) {
                doc.file_replaced();
            }
        }
    }

    pub(super) fn tab_for_path(&self, path: &std::path::Path) -> Option<usize> {
        let matches = same_file(path);
        let document = self.docs.iter().position(|d| {
            let file = match d {
                Some(d) => d.file.as_deref().or(d.imported_from.as_deref()),
                None => self
                    .doc
                    .file
                    .as_deref()
                    .or(self.doc.imported_from.as_deref()),
            };
            file.is_some_and(&matches)
        })?;
        Some(self.tabs.view_of(document, self.active))
    }

    /// Adopt a successfully opened replacement in the original view's place.
    /// The reopened file is a new document: the old one's other views and
    /// floating views close, and the view at `index` shows the new one,
    /// fitted afresh.
    pub(super) fn adopt_reopened(&mut self, index: usize) {
        let loaded = self.active;
        let original = self.tabs.document(index);
        debug_assert_eq!(loaded + 1, self.tabs.len());
        debug_assert_eq!(self.tabs.document(loaded) + 1, self.docs.len());
        if let Some(old) = self.docs[original].as_mut() {
            // The old editor goes away: its batches must not keep limiting undo.
            super::mcp::forget_mcp_batches(&mut self.mcp.clients, old.editor.instance());
            reference_views::ReferenceView::close_for_document(
                &mut self.reference_views,
                original,
                &mut old.tiles,
            );
        }
        self.close_parked_session(original);
        // The active (None) slot at the end replaces the old document.
        drop(self.docs.swap_remove(original));
        let mut tab = self.tabs.0.pop().expect("reopened view");
        tab.document = original;
        self.tabs.0[index] = tab;
        let mut active = index;
        for i in (0..self.tabs.len()).rev() {
            if i != active && self.tabs.document(i) == original {
                self.tabs.remove(i, &mut active);
            }
        }
        self.active = active;
    }

    fn park_navigation(&mut self) {
        let tab = &mut self.tabs.0[self.active];
        tab.view = self.view;
        tab.needs_fit = self.needs_fit;
        tab.auto_fit = self.auto_fit;
        tab.last_area_size = self.last_area_size;
        tab.last_doc_size = self.last_doc_size;
        tab.pending_zoom = self.pending_zoom;
    }

    fn restore_navigation(&mut self) {
        let tab = &self.tabs.0[self.active];
        self.view = tab.view;
        self.needs_fit = tab.needs_fit;
        self.auto_fit = tab.auto_fit;
        self.last_area_size = tab.last_area_size;
        self.last_doc_size = tab.last_doc_size;
        self.pending_zoom = tab.pending_zoom;
    }

    /// Make view `index` the active one. Used internally even while a close
    /// prompt is progressing. Another view of the same document keeps the
    /// document's state, textures and display caches as they are.
    pub(crate) fn activate_doc(&mut self, index: usize) {
        self.finish_text(true);
        if index == self.active {
            return;
        }
        self.cancel_shortcut_holds();
        let old = self.tabs.document(self.active);
        let new = self.tabs.document(index);
        if old != new {
            self.cancel_filter();
            let mut parked = self.docs[new].take().expect("inactive document");
            self.gpu_display.reset_document();
            std::mem::swap(&mut self.doc, &mut parked);
            // the pen-layer drags live in `pen` while a document is active
            std::mem::swap(&mut parked.pen_gestures, &mut self.pen.gestures);
            std::mem::swap(&mut self.doc.pen_gestures, &mut self.pen.gestures);
            self.docs[old] = Some(parked);
            self.doc.drop_unfinished_lasso(self.tool.canvas());
        }
        self.park_navigation();
        self.active = index;
        self.tabs.touch(index);
        self.restore_navigation();
    }

    /// Clicking the active tab minimizes its view (SAI 2 sends SC_MINIMIZE).
    /// The most recently used visible view takes over. If all views are
    /// hidden, the view area stays empty until a tab is clicked.
    pub(crate) fn hide_view(&mut self, index: usize) {
        if index >= self.tabs.len() || self.modal_open() || self.busy() {
            return;
        }
        self.tabs.0[index].hidden = true;
        if index == self.active && self.tabs.len() > 1 {
            let next = self.tabs.after_close(index);
            let hidden_now = self.tabs.hidden(next);
            self.activate_doc(next);
            self.tabs.0[next].hidden = hidden_now;
        }
    }

    /// Show view `index` and make it active (a click on its tab).
    pub(crate) fn show_view(&mut self, index: usize) {
        if index < self.tabs.len() && !self.modal_open() && !self.busy() {
            self.tabs.0[index].hidden = false;
            self.activate_doc(index);
        }
    }

    /// View `index` is hidden (for the self-test).
    pub(crate) fn view_hidden(&self, index: usize) -> bool {
        self.tabs.hidden(index)
    }

    /// Dragging a tab removes it from position `from` in the view selector
    /// and inserts it at `to`, as in SAI 2.
    pub(crate) fn move_view(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let active_tab = self.active;
        let tab = self.tabs.0.remove(from);
        self.tabs.0.insert(to, tab);
        // the active view stays the same view
        self.active = if active_tab == from {
            to
        } else if from < active_tab && active_tab <= to {
            active_tab - 1
        } else if to <= active_tab && active_tab < from {
            active_tab + 1
        } else {
            active_tab
        };
    }

    /// Dropping a layer on another view's tab activates that view. Insert
    /// a copy above its active layer and select the copy, as in SAI 2.
    pub(crate) fn copy_layer_to_view(&mut self, layer: LayerId, target: usize) {
        if target >= self.tabs.len() || target == self.active || self.modal_open() || self.busy() {
            return;
        }
        // the copy is what the canvas shows, not what is under a transform
        self.finish_document_edits();
        let Ok(data) = self.doc.editor.document().layer_data(layer) else {
            return;
        };
        self.show_view(target);
        let above = Some(self.doc.active_layer);
        if let Some(Outcome::LayerAdded { layer }) =
            self.apply(Command::InsertLayerData { above, data })
        {
            self.set_active(layer, false);
        }
    }

    /// The active view is hidden: the view area shows nothing.
    pub(crate) fn active_view_hidden(&self) -> bool {
        self.tabs.hidden(self.active)
    }

    pub(crate) fn switch_doc(&mut self, index: usize) {
        self.show_view(index);
    }

    pub(super) fn push_doc(&mut self, ed: Editor) {
        let document = self.docs.len();
        self.docs.push(Some(DocState::new(ed)));
        let index = self.tabs.push(document);
        self.activate_doc(index);
        self.new_count += 1;
        self.doc.doc_title = Some(trf("新建画布{n}", &[("n", &self.new_count)]));
    }

    /// The New View command (as in SAI 2) adds a view of the active
    /// document inside the main window and selects it in the view selector.
    pub(crate) fn new_view(&mut self) {
        if self.modal_open() || self.busy() {
            return;
        }
        let index = self.tabs.push(self.active_doc());
        self.activate_doc(index);
    }

    fn remove_tab(&mut self, index: usize) {
        self.tabs.remove(index, &mut self.active);
    }

    /// Closing a view leaves its document intact and skips the save prompt
    /// while another view of that document remains, as in SAI 2.
    fn close_view_tab(&mut self, index: usize) {
        debug_assert!(self.tabs.sibling(index).is_some());
        if index == self.active {
            self.activate_doc(self.tabs.after_close(index));
        }
        self.remove_tab(index);
    }

    /// Apply the pending transform and gradient of the document in view
    /// `index`, the active one or a parked one (without switching to it).
    pub(super) fn finish_reopen_edits(&mut self, index: usize) {
        let document = self.tabs.document(index);
        if self.docs[document].is_none() {
            self.finish_document_edits();
            return;
        }
        let parked = Some(document);
        if let Some(t) = self.docs[document]
            .as_mut()
            .and_then(DocState::take_transform)
        {
            self.end_transform(&t, true, parked);
        }
        if let Some(g) = self.docs[document]
            .as_mut()
            .and_then(DocState::take_gradient)
        {
            self.end_gradient(&g, true, parked);
        }
    }

    /// Apply what the canvas already shows but the document does not hold
    /// yet: a free transform or gradient waiting for 确定. Before anything
    /// that writes or copies the picture, so that it matches the screen.
    pub(super) fn finish_document_edits(&mut self) {
        if self.doc.transform.is_some() {
            self.finish_transform(true);
        }
        self.finish_gradient(true);
    }

    pub(crate) fn request_close_doc(&mut self, index: usize) {
        if index >= self.tabs.len() || self.modal_open() || self.busy() {
            return;
        }
        if self.tabs.close_step(index, |d| self.doc_status(d).1) == CloseStep::View {
            self.finish_text(true);
            self.close_view_tab(index);
            return;
        }
        // The document's last view: `request` asks when it is unsaved.
        self.activate_doc(index);
        self.finish_document_edits();
        self.request(Pending::CloseDoc);
    }

    /// Close the document's other views before prompting about the final
    /// view, as in SAI 2. Cancelling the save leaves that view open.
    pub(super) fn request_close_file(&mut self) {
        if self.modal_open() || self.busy() || self.mcp_running() {
            return;
        }
        let document = self.active_doc();
        reference_views::ReferenceView::close_for_document(
            &mut self.reference_views,
            document,
            &mut self.doc.tiles,
        );
        let first = self
            .tabs
            .0
            .iter()
            .position(|v| v.document == document)
            .unwrap();
        self.activate_doc(first);
        for index in (first + 1..self.tabs.len()).rev() {
            if self.tabs.document(index) == document {
                self.remove_tab(index);
            }
        }
        self.request_close_doc(first);
    }

    pub(super) fn request_close_all_views(&mut self) {
        if self.modal_open() || self.busy() {
            return;
        }
        self.cancel_shortcut_holds();
        // Close views until the first cancellation, as in SAI 2. Only a
        // document's final view can prompt for a save.
        loop {
            self.finish_text(true);
            if self.tabs.sibling(self.active).is_some() {
                self.close_view_tab(self.active);
                continue;
            }
            if self.doc.transform.is_some() {
                self.finish_transform(true);
            }
            self.finish_gradient(true);
            if self.modified() {
                self.unsaved = Some(Pending::CloseAllViews);
                return;
            }
            let last = self.doc_count() == 1;
            self.close_active_doc();
            if last {
                // sumi installs a fresh canvas when the last tab closes.
                return;
            }
        }
    }

    /// Close the active view; when it is its document's last view (the
    /// prompt, if any, was answered), the document closes with it.
    pub(super) fn close_active_doc(&mut self) {
        self.finish_text(true);
        let closed = self.active;
        if self.tabs.sibling(closed).is_some() {
            self.close_view_tab(closed);
            return;
        }
        let document = self.tabs.document(closed);
        super::mcp::forget_mcp_batches(&mut self.mcp.clients, self.doc.editor.instance());
        // Slots above the removed document shift down; views keep their owner.
        reference_views::ReferenceView::close_for_document(
            &mut self.reference_views,
            document,
            &mut self.doc.tiles,
        );
        for view in &mut self.reference_views {
            if view.document > document {
                view.document -= 1;
            }
        }
        self.close_session();
        if self.tabs.len() == 1 {
            // Install creates the replacement before removing the old slot.
            self.new_document(1600, 1200, false);
        } else {
            self.activate_doc(self.tabs.after_close(closed));
        }
        self.remove_tab(closed);
        drop(self.docs.remove(document));
        self.tabs.document_removed(document);
    }

    pub(crate) fn cancel_pending(&mut self) {
        self.unsaved = None;
        self.quit_next = None;
    }

    /// A pathless save in the viewer can span frames. Reopening also needs
    /// a save choice when the document being replaced has edits of its own.
    pub(super) fn document_save_prompt(&mut self, ctx: &egui::Context) {
        use crate::ui::dialog::{self, Answer};
        let Some(action) = &self.unsaved else { return };
        let reopen = if let Pending::Reopen(index, _) = action {
            Some(*index)
        } else {
            None
        };
        let message = if let Some(index) = reopen {
            let (name, modified) = self.doc_status(self.tab_document(index));
            if !modified {
                self.unsaved_dialog(ctx);
                return;
            }
            trf(
                "“{name}” 有未保存的更改。\n要在重新打开文件前保存吗？",
                &[("name", &name)],
            )
        } else if self.doc.file.is_none() && self.ui_cfg.use_file_viewer {
            trf(
                "“{name}” 有未保存的更改。\n要在关闭前保存吗？",
                &[("name", &self.doc_name())],
            )
        } else {
            self.unsaved_dialog(ctx);
            return;
        };

        let m = &self.metrics;
        let mut choice = None;
        let answer = dialog::show(
            ctx,
            "sumi-unsaved",
            "sumi",
            egui::vec2(380., 128.),
            false,
            m,
            |ui, c| {
                dialog::note(
                    ui,
                    c.min + egui::vec2(14., 14.) * m.scale,
                    c.width() - 28. * m.scale,
                    &message,
                    crate::ui::theme::TEXT,
                    m,
                );
                choice = dialog::footer(
                    ui,
                    c,
                    m,
                    &[(tr("保存"), true), (tr("不保存"), true), (tr("取消"), true)],
                );
                None
            },
        );
        match choice {
            Some(0) => {
                let action = self.unsaved.take();
                if let Some(index) = reopen {
                    self.activate_doc(index);
                }
                self.choose_save_path(ctx, &Act::Save, action);
            }
            Some(1) => {
                if let Some(action) = self.unsaved.take() {
                    self.run_pending(action);
                }
            }
            Some(2) => self.cancel_pending(),
            _ if answer == Some(Answer::Cancel) => self.cancel_pending(),
            _ => return,
        }
        ctx.request_repaint();
    }

    /// Each accepted answer advances the cursor (over documents, not
    /// views); cancellation leaves all documents open, including ones
    /// already answered "don't save".
    pub(super) fn continue_quit(&mut self) {
        self.finish_text(true);
        let mut next = self.quit_next.unwrap_or(0);
        while next < self.docs.len() {
            self.activate_doc(self.tabs.view_of(next, self.active));
            if self.doc.transform.is_some() {
                self.finish_transform(true);
            }
            self.finish_gradient(true);
            next += 1;
            self.quit_next = Some(next);
            if self.modified() && self.selftest.is_none() {
                self.unsaved = Some(Pending::Close);
                return;
            }
        }
        self.quit_next = None;
        self.allow_close = true;
        self.send_close = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xform::Preview;
    use sumi_core::tile::Tile;

    #[cfg(windows)]
    #[test]
    fn rename_keeps_a_distinct_unicode_folder() {
        use std::path::{Path, PathBuf};

        let old = Path::new("C:/drawings/\u{130}");
        let renamed = Path::new("C:/drawings/Archive");
        let original = PathBuf::from("C:/drawings/i\u{307}/page.sai2");
        let mut other_doc = original.clone();
        let rename = ViewerPathChange {
            old,
            new: Some(renamed),
        };
        assert!(rename.keep_path(&mut other_doc));
        assert_eq!(other_doc, original);
    }

    #[test]
    fn viewer_rename_and_recycle_update_open_queue_in_order() {
        let old = std::path::absolute("work").unwrap();
        let new = old.with_file_name("archive");
        let first = old.with_file_name("first.sai2");
        let last = old.with_file_name("last.sai2");
        let mut queue = std::collections::VecDeque::from([
            first.clone(),
            old.join("a.sai2"),
            old.join("sub/b.sai2"),
            last.clone(),
        ]);
        ViewerPathChange {
            old: &old,
            new: Some(&new),
        }
        .open_queue(&mut queue);
        assert_eq!(
            queue,
            [
                first.clone(),
                new.join("a.sai2"),
                new.join("sub/b.sai2"),
                last.clone()
            ]
        );
        ViewerPathChange {
            old: &new,
            new: None,
        }
        .open_queue(&mut queue);
        assert_eq!(queue, [first, last]);
    }

    #[test]
    fn viewer_rename_and_recycle_update_document_targets() {
        let old = std::path::absolute("work").unwrap();
        let new = old.with_file_name("archive");
        let mut file = Some(old.join("sub/draft.sai2"));
        let mut source = Some(old.join("source.sai"));
        let mut title = None;
        ViewerPathChange {
            old: &old,
            new: Some(&new),
        }
        .document(&mut file, &mut source, &mut title);
        assert_eq!(file, Some(new.join("sub/draft.sai2")));
        assert_eq!(source, Some(new.join("source.sai")));

        let renamed = new.join("final.sai2");
        let draft = file.clone().unwrap();
        ViewerPathChange {
            old: &draft,
            new: Some(&renamed),
        }
        .document(&mut file, &mut source, &mut title);
        assert_eq!(file.as_ref().unwrap().as_os_str(), renamed.as_os_str());
        ViewerPathChange {
            old: &renamed,
            new: None,
        }
        .document(&mut file, &mut source, &mut title);
        assert!(file.is_none());
        assert_eq!(title.as_deref(), Some("final"));
        assert_eq!(source, Some(new.join("source.sai")));
        let mut similar = old.with_file_name("work-old").join("keep.sai2");
        assert!(
            ViewerPathChange {
                old: &old,
                new: None
            }
            .keep_path(&mut similar)
        );
    }

    fn saved_as(path: &std::path::Path) -> DocState {
        let mut doc = DocState::new(Editor::new(Document::new(4, 4, None).unwrap()));
        doc.file = Some(path.to_owned());
        doc.saved_state = doc.editor.state_id();
        doc
    }

    #[test]
    fn a_document_whose_file_was_overwritten_is_unsaved_and_has_no_file() {
        let path = std::path::absolute("shared.sai2").unwrap();
        let mut doc = saved_as(&path);
        doc.file_replaced();
        assert_eq!(doc.file, None);
        assert_ne!(doc.saved_state, doc.editor.state_id());
        assert_eq!(doc.doc_title.as_deref(), Some("shared"));
        assert!(same_file(&path)(&path));
        assert!(!same_file(&path)(&path.with_file_name("other.sai2")));
    }

    #[test]
    fn same_file_sees_through_spelling() {
        let dir = std::env::temp_dir().join(format!("sumi-same-file-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let path = dir.join("a.sai2");
        std::fs::write(&path, b"x").unwrap();
        assert!(same_file(&path)(&dir.join("sub").join("..").join("a.sai2")));
        #[cfg(windows)]
        assert!(same_file(&path)(&dir.join("A.SAI2")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unfinished_lasso_only_waits_for_the_lasso_tool() {
        let mut doc = DocState::new(Editor::new(Document::new(4, 4, None).unwrap()));
        let mut lasso = SelDrag::new(SelShape::Lasso, Pos2::ZERO, Combine::Replace);
        lasso.polygon = true;
        doc.sel_drag = Some(lasso);
        doc.drop_unfinished_lasso(Some(CanvasTool::Lasso));
        assert!(doc.sel_drag.is_some());
        doc.drop_unfinished_lasso(None);
        assert!(doc.sel_drag.is_none(), "a brush is in hand");
    }

    #[test]
    fn a_recycled_file_leaves_its_document_unsaved() {
        let path = std::path::absolute("gone.sai2").unwrap();
        let renamed = path.with_file_name("kept.sai2");
        let mut doc = saved_as(&path);
        doc.source_moved(&ViewerPathChange {
            old: &path,
            new: Some(&renamed),
        });
        assert_eq!(doc.saved_state, doc.editor.state_id(), "renamed: saved");
        doc.source_moved(&ViewerPathChange {
            old: &renamed,
            new: None,
        });
        assert_ne!(doc.saved_state, doc.editor.state_id());
        // an unrelated deletion changes nothing, also for a new canvas
        let mut blank = DocState::new(Editor::new(Document::new(4, 4, None).unwrap()));
        blank.source_moved(&ViewerPathChange {
            old: &path,
            new: None,
        });
        assert_eq!(blank.saved_state, blank.editor.state_id());
    }

    #[test]
    fn parked_tiles_show_the_documents_move_and_transform() {
        let ctx = egui::Context::default();
        let mut parked = DocState::new(Editor::new(Document::new(16, 16, None).unwrap()));
        let area = Rect::from_min_max(Pos2::ZERO, egui::pos2(16., 16.));
        let view = View::default();
        let layer = parked.active_layer;
        let key = (0, 0);
        let preview =
            |color| Preview::from_tiles(layer, &[(key, Tile::filled(color))].into(), [key].into());
        parked.sync_parked_view(&ctx, area, &view);
        assert_eq!(
            parked.tiles.uploaded_first_pixel(&ctx, key),
            Some(Color32::TRANSPARENT)
        );

        let mut moving = MoveDrag::new(layer, Pos2::ZERO);
        moving.preview = Some(preview([1., 0., 0., 1.]));
        parked.drag = Some(Drag::Move(moving));
        parked.tiles.invalidate(&Dirty::Tiles([key].into()));
        parked.sync_parked_view(&ctx, area, &view);
        assert_eq!(
            parked.tiles.uploaded_first_pixel(&ctx, key),
            Some(Color32::RED)
        );

        parked.drag = None;
        let mut transform = Transform::new(layer, (0, 0, 16, 16));
        transform.preview = Some(preview([0., 0., 1., 1.]));
        parked.transform = Some(transform);
        parked.tiles.invalidate(&Dirty::Tiles([key].into()));
        parked.sync_parked_view(&ctx, area, &view);
        assert_eq!(
            parked.tiles.uploaded_first_pixel(&ctx, key),
            Some(Color32::BLUE)
        );
    }

    /// Two documents; document 0 gets a second view at the end.
    fn two_documents_three_views() -> Tabs {
        let mut tabs = Tabs::with_first(0);
        tabs.push(1);
        assert_eq!(tabs.push(0), 2);
        tabs
    }

    #[test]
    fn tab_menu_target_survives_reordering_but_not_removal() {
        let mut tabs = two_documents_three_views();
        let target = tabs.0[0].id;
        tabs.0.swap(0, 2);
        assert_eq!(tabs.index_of(target), Some(2));
        let mut active = 0;
        tabs.remove(2, &mut active);
        tabs.push(0);
        assert_eq!(tabs.index_of(target), None);
    }

    #[test]
    fn a_new_view_shows_the_same_document() {
        let tabs = two_documents_three_views();
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs.document(2), tabs.document(0));
        assert_eq!(tabs.sibling(2), Some(0));
        assert_eq!(tabs.sibling(0), Some(2));
        assert_eq!(tabs.sibling(1), None);
        // Fresh navigation: fitted on first show, not copied.
        assert!(tabs.0[2].needs_fit && tabs.0[2].auto_fit);
    }

    #[test]
    fn closing_one_view_keeps_the_document() {
        let mut tabs = two_documents_three_views();
        // Even unsaved: other views still show the document, so no prompt.
        assert_eq!(tabs.close_step(2, |_| true), CloseStep::View);
        assert_eq!(tabs.close_step(0, |_| true), CloseStep::View);
        let mut active = 2;
        assert_eq!(tabs.after_close(active), 1);
        tabs.remove(2, &mut active);
        assert_eq!((tabs.len(), tabs.document(0)), (2, 0));
        // Closing the first view instead shifts the active index down.
        let mut tabs = two_documents_three_views();
        let mut active = 2;
        tabs.remove(0, &mut active);
        assert_eq!((active, tabs.document(active)), (1, 0));
    }

    #[test]
    fn closing_the_active_view_activates_the_most_recently_used_one() {
        let mut tabs = two_documents_three_views();
        // used in the order 2, 0, 1 after they were made: 1 is active and
        // 0 the one used before it, though 2 is its neighbour
        tabs.touch(2);
        tabs.touch(0);
        tabs.touch(1);
        assert_eq!(tabs.after_close(1), 0);
        tabs.touch(2);
        assert_eq!(tabs.after_close(2), 1);
    }

    #[test]
    fn the_last_view_closes_the_document_after_the_prompt() {
        let mut tabs = two_documents_three_views();
        let mut active = 0;
        tabs.remove(2, &mut active);
        assert_eq!(tabs.close_step(0, |_| true), CloseStep::AskToSave);
        assert_eq!(tabs.close_step(0, |_| false), CloseStep::Document);
        // The document goes: its view first, then the slot.
        let mut active = 1;
        tabs.remove(0, &mut active);
        tabs.document_removed(0);
        assert_eq!((tabs.len(), active, tabs.document(0)), (1, 0, 0));
    }

    #[test]
    fn saving_from_one_view_saves_for_all() {
        // The saved state is per document: both views of document 0 read it.
        let mut tabs = two_documents_three_views();
        let mut saved = [false, false];
        let modified = |saved: &[bool; 2], d: usize| !saved[d];
        assert_eq!(
            tabs.close_step(1, |d| modified(&saved, d)),
            CloseStep::AskToSave
        );
        saved[tabs.document(2)] = true;
        for view in [0, 2] {
            assert!(!modified(&saved, tabs.document(view)));
        }
        let mut active = 0;
        tabs.remove(2, &mut active);
        assert_eq!(
            tabs.close_step(0, |d| modified(&saved, d)),
            CloseStep::Document
        );
    }

    #[test]
    fn view_of_prefers_the_active_view() {
        let tabs = two_documents_three_views();
        assert_eq!(tabs.view_of(0, 2), 2);
        assert_eq!(tabs.view_of(0, 1), 0);
        assert_eq!(tabs.view_of(1, 2), 1);
    }
}
