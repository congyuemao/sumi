//! Colors and the color picker, the bucket, layer merging, the clipboard,
//! and keeping track of unsaved changes.
//! Pixel Art picker routing adapted from GrazySAI paint-app/src/main.rs,
//! commit 0dece6f (MIT); see THIRD-PARTY-NOTICES.md.

use eframe::egui::{self, Pos2};
use sumi_core::{Color, Command, Document, LayerId, Outcome, SampleSource, Target};

use super::{App, CanvasTool, NewDocDialog};
use crate::i18n::{tr, trf};

const PASTED_LAYER_NAME: &str = "粘贴"; // i18n: key

/// What waits for the "save changes?" answer.
#[derive(Clone, Debug)]
pub enum Pending {
    Close,
    CloseDoc,
    CloseAllViews,
    NewDocument,
    Open,
    OpenPath(std::path::PathBuf),
    Reopen(usize, std::path::PathBuf),
    NewFromClipboard,
    /// Recover a kept session (its folder; replay the whole history).
    Recover(std::path::PathBuf, bool),
}

/// What sumi itself last copied: where it came from, so pasting it back
/// puts it in the same place (as SAI does).
pub struct Clip {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The system clipboard took it too (another program may have it busy).
    pub shared: bool,
}

/// Whether sumi's own copy may stand in for the system clipboard, which gave
/// no image because of `error`. Not when it had the copy and now holds
/// something else, a text or a file: the user copied that later, and an old
/// picture turning up instead would be a surprise.
fn own_copy_stands_in(shared: bool, error: &arboard::Error) -> bool {
    !(shared && matches!(error, arboard::Error::ContentNotAvailable))
}

impl Clip {
    /// Whether all of it is inside a canvas of this size.
    fn fits(&self, width: u32, height: u32) -> bool {
        let inside = |at: i32, size: u32, canvas: u32| {
            at >= 0 && i64::from(at) + i64::from(size) <= i64::from(canvas)
        };
        inside(self.x, self.width, width) && inside(self.y, self.height, height)
    }
}

impl App {
    // ---- colors ----

    /// SAI's X: swap the foreground and background colors.
    pub fn swap_colors(&mut self) {
        std::mem::swap(&mut self.color, &mut self.bg_color);
        self.transparent_paint = false;
    }

    /// SAI's "-": paint with the transparent color (erase with any brush).
    pub fn toggle_transparent(&mut self) {
        self.transparent_paint = !self.transparent_paint;
    }

    /// The color picker: the picture as shown, or the current layer.
    pub fn pick_at(&mut self, at: Pos2) {
        let pixel_picker = self.tool.canvas().is_none()
            && self.tool.selection_pen().is_none()
            && !self.pen_active()
            && self.brush().tool == sumi_core::ToolKind::PixelPen
            && self.brush().details.layer_argb;
        let layer = (pixel_picker || !self.pick_merged).then_some(self.doc.active_layer);
        let doc = self.doc.editor.document();
        let (x, y) = (at.x.floor() as i32, at.y.floor() as i32);
        let sample = if pixel_picker && self.edit_target() == Target::Mask {
            // Sample the mask as opaque grayscale, as in SAI 2.
            doc.layer(self.doc.active_layer).map(|layer| {
                layer
                    .mask
                    .as_ref()
                    .filter(|_| x >= 0 && y >= 0 && x < doc.width as i32 && y < doc.height as i32)
                    .map(|mask| {
                        let value = 1.0 - mask.hide.get(x, y);
                        [value, value, value, 1.0]
                    })
            })
        } else if pixel_picker && doc.raster(self.doc.active_layer).is_err() {
            return;
        } else {
            doc.pick_color(x, y, layer)
        };
        match sample {
            Ok(Some(p)) if pixel_picker => {
                // Picking a transparent layer pixel keeps the foreground RGB, as in SAI 2.
                let (color, opacity) = sumi_core::brush::pixel_pen_sample(p);
                if let Some(rgb) = color {
                    self.color = rgb;
                }
                self.transparent_paint = false;
                self.brush_mut().details.pixel_opacity = opacity;
            }
            Ok(Some(p)) => {
                let [r, g, b, a] = sumi_core::document::unpremultiply_u8(p);
                if a == 0 {
                    // nothing there: SAI picks the transparent color
                    self.transparent_paint = true;
                    self.status = tr("取色：透明").into();
                } else {
                    self.color = Color([r, g, b]);
                    self.transparent_paint = false;
                }
            }
            Ok(None) => {}
            Err(e) => self.status = format!("⚠ {}", crate::i18n::error_text(&e)),
        }
    }

    // ---- bucket ----

    pub fn bucket_at(&mut self, at: Pos2) {
        if self.transparent_paint {
            self.status = tr("⚠ 油漆桶暂不支持透明色（可先用魔棒选取再按 Delete）").into();
            return;
        }
        let doc = self.doc.editor.document();
        if doc.raster(self.doc.active_layer).is_err() {
            self.status = tr("⚠ 油漆桶需要普通图层").into();
            return;
        }
        let b = self.bucket;
        let source = if b.marked {
            SampleSource::Marked
        } else if b.merged {
            SampleSource::Flattened
        } else {
            SampleSource::Layer(self.doc.active_layer)
        };
        self.apply(Command::BucketFill {
            layer: self.doc.active_layer,
            x: f64::from(at.x),
            y: f64::from(at.y),
            color: self.color,
            source: Some(source),
            mode: b.mode,
            tolerance: b.tolerance,
            gap: b.gap,
            expand: b.expand,
            omissions: b.omissions,
            antialias: b.antialias,
            ignore_filled: b.ignore_existing,
            opacity: 1.0,
        });
    }

    // ---- layers ----

    pub fn duplicate_layer(&mut self) {
        if let Some(Outcome::LayerAdded { layer }) = self.apply(Command::DuplicateLayer {
            layer: self.doc.active_layer,
        }) {
            self.set_active(layer, false);
        }
    }

    /// Ctrl+E (merge down) and F (transfer down).
    pub fn merge_down(&mut self, keep_upper: bool) {
        let id = self.doc.active_layer;
        if !self.ui_cfg.merge_clipping_without_mask {
            let doc = self.doc.editor.document();
            if let Ok(loc) = doc.location(id)
                && let Ok(sibs) = doc.siblings(loc.parent)
            {
                let layer = &sibs[loc.index];
                let has_clips = layer.takes_clips()
                    && sibs.get(loc.index + 1).is_some_and(|l| l.props.clipping);
                if has_clips {
                    if keep_upper {
                        self.status =
                            tr("⚠ 请先合并此图层的剪贴蒙版，或启用无需合并剪贴蒙版").into();
                    } else {
                        self.apply(Command::MergeClippingGroup { layer: id });
                    }
                    return;
                }
                if !layer.props.clipping
                    && loc
                        .index
                        .checked_sub(1)
                        .is_some_and(|i| sibs[i].props.clipping)
                {
                    self.status =
                        tr("⚠ 下一图层是剪贴蒙版，请先合并该组或启用无需合并剪贴蒙版").into();
                    return;
                }
            }
        }
        let below = self.layer_below(id);
        // Merging shows the paint of both layers, so a hidden one would
        // suddenly appear in the picture.
        let folder = (self.doc.editor.document().layer(id)).is_ok_and(|l| l.is_folder());
        if !keep_upper
            && !folder
            && let Some(b) = below
            && !(self.doc.layer_shown(id) && self.doc.layer_shown(b))
        {
            self.status = tr("⚠ 图层或其父文件夹已隐藏").into();
            return;
        }
        if self
            .apply(Command::MergeDown {
                layer: id,
                keep_upper,
            })
            .is_some()
            && !keep_upper
            && let Some(b) = below
        {
            self.set_active(b, false);
        }
    }

    fn layer_below(&self, id: LayerId) -> Option<LayerId> {
        let doc = self.doc.editor.document();
        let loc = doc.location(id).ok()?;
        let i = loc.index.checked_sub(1)?;
        Some(doc.siblings(loc.parent).ok()?[i].id)
    }

    pub fn merge_all(&mut self, flatten: bool) {
        let cmd = if flatten {
            Command::Flatten
        } else {
            Command::MergeVisible
        };
        if let Some(Outcome::LayerAdded { layer }) = self.apply(cmd) {
            self.set_active(layer, false);
        }
    }

    /// Alt+[ / Alt+]: make the layer above / below in the panel current.
    pub fn step_active(&mut self, up: bool) {
        let infos = self.doc.editor.document().layer_infos();
        let next = crate::layers::step(&infos, &self.doc.collapsed, self.doc.active_layer, up);
        if let Some(id) = next {
            self.set_active(id, false);
        }
    }

    /// Shift+Ctrl+[ / ]: to the top / bottom of its folder.
    pub fn layer_to_end(&mut self, top: bool) {
        let doc = self.doc.editor.document();
        let Ok(loc) = doc.location(self.doc.active_layer) else {
            return;
        };
        let Ok(sibs) = doc.siblings(loc.parent) else {
            return;
        };
        let index = if top { sibs.len() - 1 } else { 0 };
        if index != loc.index {
            self.apply(Command::MoveLayer {
                layer: self.doc.active_layer,
                parent: loc.parent,
                index,
            });
        }
    }

    // ---- clipboard ----

    /// The selected part of the active layer (or all of it) as straight
    /// RGBA8 with its canvas position.
    pub(crate) fn copy_region(&self) -> Option<Clip> {
        use sumi_core::tile::{TILE_I32, tile_key};
        let doc = self.doc.editor.document();
        let layer = doc.raster(self.doc.active_layer).ok()?;
        let sel = doc.selection();
        let (x0, y0, x1, y1) = if sel.tiles.is_empty() {
            sumi_core::selection::content_bounds(&layer.tiles)?
        } else {
            doc.selection_bounds()?
        };
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (x1.min(doc.width as i32), y1.min(doc.height as i32));
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        // arboard and PasteImage both require a contiguous RGBA image.
        // Apply the same limit as clipboard import before allocating it.
        let count = w.checked_mul(h)?;
        if count > sumi_core::io::MAX_IMAGE_PIXELS {
            return None;
        }
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(count * 4).ok()?;
        rgba.resize(count * 4, 0);
        let first = tile_key(x0, y0);
        let last = tile_key(x1 - 1, y1 - 1);
        for (&key @ (tx, ty), tile) in &layer.tiles {
            if !(first.0..=last.0).contains(&tx) || !(first.1..=last.1).contains(&ty) {
                continue;
            }
            let mask = sel.tile(key);
            if !sel.tiles.is_empty() && mask.is_none() {
                continue;
            }
            let (ox, oy) = (tx * TILE_I32, ty * TILE_I32);
            for y in y0.max(oy)..y1.min(oy + TILE_I32) {
                for x in x0.max(ox)..x1.min(ox + TILE_I32) {
                    let (lx, ly) = ((x - ox) as usize, (y - oy) as usize);
                    let amount = mask.map_or(1.0, |m| m[ly * sumi_core::TILE + lx]);
                    let p = tile.get(lx, ly).map(|v| v * amount);
                    let dst = ((y - y0) as usize * w + (x - x0) as usize) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&sumi_core::document::unpremultiply_u8(p));
                }
            }
        }
        Some(Clip {
            x: x0,
            y: y0,
            width: w as u32,
            height: h as u32,
            rgba,
            shared: false,
        })
    }

    pub fn copy(&mut self) -> bool {
        self.finish_document_edits();
        let Some(mut clip) = self.copy_region() else {
            self.status = tr("⚠ 没有可复制的内容（文件夹和空图层不能复制）").into();
            return false;
        };
        let image = arboard::ImageData {
            width: clip.width as usize,
            height: clip.height as usize,
            bytes: std::borrow::Cow::Borrowed(&clip.rgba),
        };
        match arboard::Clipboard::new().and_then(|mut c| c.set_image(image)) {
            Ok(()) => {
                clip.shared = true;
                self.status = trf(
                    "已复制 {width}×{height}",
                    &[("width", &clip.width), ("height", &clip.height)],
                )
            }
            Err(e) => {
                self.status = trf(
                    "已复制到 sumi 内部（系统剪贴板不可用：{error}）",
                    &[("error", &crate::i18n::error_text(&e))],
                )
            }
        }
        self.clip = Some(clip);
        true
    }

    pub fn cut(&mut self) {
        if let Some(why) = self.adjustment_problem(self.doc.active_layer, false, true) {
            self.status = why.into();
            return;
        }
        if self.copy() {
            self.clear_cut_pixels();
        }
    }

    /// The second half of [`Self::cut`]. It does not go through
    /// [`Self::apply`], which refuses to clear a hidden layer: `cut` has
    /// asked by its own rule, and the preference may allow it there.
    pub(super) fn clear_cut_pixels(&mut self) {
        let cmd = Command::Clear {
            layer: self.doc.active_layer,
            target: Target::Pixels,
        };
        self.apply_allowed(cmd, None, None);
    }

    /// The clipboard image: the system clipboard's, placed where sumi
    /// copied it from when it is sumi's own copy, else in the middle of the
    /// view.
    fn clipboard_image(&self) -> Option<Clip> {
        let (system, own) = match arboard::Clipboard::new().and_then(|mut c| c.get_image()) {
            Ok(image) => (Some(image), self.clip.as_ref()),
            Err(e) => {
                let own = self.clip.as_ref();
                (None, own.filter(|c| own_copy_stands_in(c.shared, &e)))
            }
        };
        match (system, own) {
            (Some(img), Some(own))
                if img.width == own.width as usize
                    && img.height == own.height as usize
                    && img.bytes.as_ref() == own.rgba.as_slice() =>
            {
                Some(self.place_clip(clone_clip(own)))
            }
            // Another program's clipboard image: refuse sizes the decoders
            // also refuse, and a byte count that does not match its size.
            (Some(img), _)
                if img.width.checked_mul(img.height).is_none_or(|n| {
                    n == 0 || n > sumi_core::io::MAX_IMAGE_PIXELS || img.bytes.len() != n * 4
                }) =>
            {
                eprintln!(
                    "sumi: clipboard image refused ({}x{}, {} bytes)",
                    img.width,
                    img.height,
                    img.bytes.len()
                );
                None
            }
            (Some(img), _) => {
                let (w, h) = (img.width as u32, img.height as u32);
                Some(self.centre_clip(Clip {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                    rgba: img.bytes.into_owned(),
                    shared: true,
                }))
            }
            (None, Some(own)) => Some(self.place_clip(clone_clip(own))),
            (None, None) => None,
        }
    }

    /// sumi's own copy goes where it came from. In a canvas that does not
    /// reach that far (another document, or one cropped since) the pixels
    /// outside would be lost, up to an empty layer, so it goes to the middle
    /// of the view there.
    fn place_clip(&self, clip: Clip) -> Clip {
        let doc = self.doc.editor.document();
        if clip.fits(doc.width, doc.height) {
            clip
        } else {
            self.centre_clip(clip)
        }
    }

    fn centre_clip(&self, clip: Clip) -> Clip {
        let mid = self
            .view
            .to_canvas(self.canvas_area, self.canvas_area.center());
        Clip {
            x: (mid.x - clip.width as f32 / 2.0).round() as i32,
            y: (mid.y - clip.height as f32 / 2.0).round() as i32,
            ..clip
        }
    }

    /// Ctrl+V: the clipboard image on a new layer above the current one;
    /// the selection is removed unless `keep_selection` (SAI's "粘贴（不取消
    /// 选区）").
    pub fn paste(&mut self, keep_selection: bool) {
        let Some(clip) = self.clipboard_image() else {
            self.status = tr("⚠ 剪贴板中没有图像").into();
            return;
        };
        self.paste_clip(
            clip,
            Some(tr(PASTED_LAYER_NAME).into()),
            !keep_selection && self.has_selection(),
        );
    }

    /// `deselect`: also remove the selection, in the same undo step. That
    /// comes second, because a step is named after its first command and the
    /// user pasted.
    pub(super) fn paste_clip(&mut self, clip: Clip, name: Option<String>, deselect: bool) -> bool {
        let key = deselect.then(|| 0x5053_0000_0000_0000 ^ self.doc.editor.state_id());
        let cmd = Command::PasteImage {
            name,
            above: Some(self.doc.active_layer),
            x: clip.x,
            y: clip.y,
            width: clip.width,
            height: clip.height,
            rgba: clip.rgba,
        };
        if let Some(Outcome::LayerAdded { layer }) = self.apply_with(cmd, key, None) {
            self.set_active(layer, false);
            if let Some(key) = key {
                self.apply_merging(Command::Deselect, key);
            }
            true
        } else {
            false
        }
    }

    /// A PNG or JPEG dropped on the window: on a new layer at the top-left.
    pub fn paste_png_file(&mut self, path: &std::path::Path) {
        let decoded = std::fs::read(path)
            .map_err(sumi_core::Error::from)
            .and_then(|b| sumi_core::io::decode_image(&b));
        match decoded {
            Ok((width, height, rgba)) => {
                let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                if self.paste_clip(
                    Clip {
                        x: 0,
                        y: 0,
                        width,
                        height,
                        rgba,
                        shared: false,
                    },
                    name,
                    false,
                ) {
                    self.ui_cfg.add_recent(path);
                }
            }
            Err(e) => {
                self.status = trf(
                    "⚠ 打开失败：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                )
            }
        }
    }

    /// Ctrl+B: a new canvas the size of the clipboard image, with it.
    fn new_from_clipboard_now(&mut self) {
        let Some(clip) = self.clipboard_image() else {
            self.status = tr("⚠ 剪贴板中没有图像").into();
            return;
        };
        match Document::new(clip.width, clip.height, Some(Color::WHITE)) {
            Ok(doc) => {
                self.replace_document(doc);
                self.doc.file = None;
                // a failed paste has put its reason in the status line
                if self.paste_clip(
                    Clip { x: 0, y: 0, ..clip },
                    Some(tr(PASTED_LAYER_NAME).into()),
                    false,
                ) {
                    // the new canvas counts as unsaved
                    self.opened(tr("已从剪贴板新建画布").into());
                }
            }
            Err(e) => self.status = format!("⚠ {}", crate::i18n::error_text(&e)),
        }
    }

    // ---- unsaved changes ----

    /// The document differs from what was last saved or opened.
    pub fn modified(&self) -> bool {
        self.doc.editor.state_id() != self.doc.saved_state
    }

    pub fn mark_saved(&mut self) {
        self.doc.saved_state = self.doc.editor.state_id();
    }

    /// Do `action` now, or first ask about unsaved changes.
    pub fn request(&mut self, action: Pending) {
        self.finish_text(true);
        if self.mcp_running() {
            return;
        }
        if self.modal_open() || self.busy() {
            return;
        }
        if matches!(action, Pending::Close) {
            self.continue_quit();
            return;
        }
        if matches!(action, Pending::CloseDoc) && self.modified() && self.selftest.is_none() {
            self.unsaved = Some(action);
        } else {
            self.run_pending(action);
        }
    }

    pub fn run_pending(&mut self, action: Pending) {
        match action {
            Pending::Close => self.continue_quit(),
            Pending::CloseDoc => self.close_active_doc(),
            Pending::CloseAllViews => {
                let last = self.doc_count() == 1;
                self.close_active_doc();
                if !last {
                    self.request_close_all_views();
                }
            }
            Pending::NewDocument => {
                let name = trf("新建画布{n}", &[("n", &(self.new_count + 1))]);
                self.new_doc = Some(NewDocDialog::from_doc(self.doc.editor.document(), name));
            }
            Pending::Open => self.open_dialog(),
            Pending::Reopen(index, p) => {
                let count = self.doc_count();
                self.read_path(&p, true);
                if self.doc_count() > count {
                    self.adopt_reopened(index);
                }
            }
            Pending::OpenPath(p) => self.open_path(&p),
            Pending::NewFromClipboard => self.new_from_clipboard_now(),
            Pending::Recover(dir, full) => self.recover_now(dir, full),
        }
    }

    /// The "save changes?" window.
    pub fn unsaved_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.unsaved.clone() else {
            return;
        };
        if let Pending::Reopen(_, path) = &action {
            use crate::ui::dialog::{self, Answer};
            let answer = dialog::show(
                ctx,
                "sumi-reopen",
                tr("确认重新打开画布"),
                egui::vec2(420., 152.),
                false,
                &self.metrics,
                |ui, c| {
                    dialog::note(
                        ui,
                        c.min + egui::vec2(12., 12.) * self.metrics.scale,
                        c.width() - 24. * self.metrics.scale,
                        &trf(
                            "{path}\n该文件已打开。是否放弃当前修改并重新打开？",
                            &[("path", &path.display())],
                        ),
                        crate::ui::theme::TEXT,
                        &self.metrics,
                    );
                    dialog::ok_cancel(ui, c, &self.metrics)
                },
            );
            if let Some(answer) = answer {
                self.unsaved = None;
                if answer == Answer::Ok {
                    self.run_pending(action);
                }
            }
            return;
        }
        let name = self.doc_name();
        let m = self.metrics;
        let q = |v: f32| (v * m.scale).round();
        let mut answer = None;
        crate::ui::dialog::show(
            ctx,
            "sumi-unsaved",
            "sumi",
            egui::vec2(380.0, 128.0),
            false,
            &m,
            |ui, c| {
                let text = trf(
                    "“{name}” 有未保存的更改。\n要在关闭前保存吗？",
                    &[("name", &name)],
                );
                crate::ui::dialog::note(
                    ui,
                    egui::pos2(c.min.x + q(14.0), c.min.y + q(14.0)),
                    c.width() - q(28.0),
                    &text,
                    crate::ui::theme::TEXT,
                    &m,
                );
                answer = crate::ui::dialog::footer(
                    ui,
                    c,
                    &m,
                    &[(tr("保存"), true), (tr("不保存"), true), (tr("取消"), true)],
                );
                None
            },
        );
        // Esc = 取消
        if answer.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            answer = Some(2);
        }
        match answer {
            Some(0) => {
                self.unsaved = None;
                self.save(false);
                if !self.modified() {
                    self.run_pending(action);
                } else {
                    self.cancel_pending();
                }
            }
            Some(1) => {
                self.unsaved = None;
                self.run_pending(action);
            }
            Some(2) => {
                self.cancel_pending();
            }
            _ => {}
        }
    }

    /// Tools that pick with Alt+click / right click (SAI: the brushes).
    pub fn alt_picks(&self) -> bool {
        matches!(self.tool.canvas(), None | Some(CanvasTool::Bucket))
    }
}

fn clone_clip(c: &Clip) -> Clip {
    Clip {
        x: c.x,
        y: c.y,
        width: c.width,
        height: c.height,
        rgba: c.rgba.clone(),
        shared: c.shared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_copy_does_not_replace_what_was_copied_later() {
        use arboard::Error;
        // a file or a text is on the clipboard now
        assert!(!own_copy_stands_in(true, &Error::ContentNotAvailable));
        // the clipboard never got the copy, or cannot be read just now
        assert!(own_copy_stands_in(false, &Error::ContentNotAvailable));
        assert!(own_copy_stands_in(true, &Error::ClipboardOccupied));
    }

    #[test]
    fn a_copy_keeps_its_place_only_where_all_of_it_fits() {
        let clip = Clip {
            x: 30,
            y: 20,
            width: 10,
            height: 5,
            rgba: Vec::new(),
            shared: false,
        };
        assert!(clip.fits(40, 25));
        assert!(!clip.fits(39, 25));
        assert!(!clip.fits(40, 24));
        assert!(!clip.fits(20, 20));
        assert!(!Clip { x: -1, ..clip }.fits(100, 100));
    }
}
