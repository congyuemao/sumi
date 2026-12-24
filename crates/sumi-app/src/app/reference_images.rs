//! Pictures kept beside the canvas, independent of documents and their history.

use std::path::Path;
use std::sync::Arc;
use sumi_mcp::window::{ReferenceInfo, ReferencePixels};

use eframe::egui::{
    self, Color32, ColorImage, Key, PointerButton, Pos2, Rect, Sense, TextureHandle,
    TextureOptions, ViewportBuilder, ViewportClass, ViewportId, WindowLevel, pos2, vec2,
};
use sumi_core::io;

use super::App;
use crate::canvas::View;
use crate::i18n::{tr, trf};
use crate::ui::config::ReferenceImageConfig;

/// Decoded pixels shared by all reference images: 16 photos of about
/// 30 megapixels, or two at the 16384 × 16384 limit.
const MAX_REFERENCE_BYTES: usize = 2 * 1024 * 1024 * 1024;

pub(crate) struct ReferenceImage {
    id: u64,
    pub(crate) config: ReferenceImageConfig,
    pub(crate) view: View,
    pub(crate) area: Rect,
    open: bool,
    width: u32,
    height: u32,
    /// Straight RGBA, never resized or converted to gray: picking uses the source.
    pixels: Arc<Vec<u8>>,
    ai_opened: bool,
    /// The AI connection that opened it; 0 once that client is gone.
    ai_client: u64,
    texture: Option<TextureHandle>,
    texture_gray: bool,
    texture_limit: usize,
    /// Keep the builder's geometry fixed so it does not fight native moves/resizes.
    initial_size: [f32; 2],
    initial_position: Option<[f32; 2]>,
    panning: bool,
}

impl ReferenceImage {
    fn load(id: u64, config: ReferenceImageConfig) -> Result<Self, String> {
        Self::load_with_limit(id, config, MAX_REFERENCE_BYTES)
    }

    fn load_with_limit(
        id: u64,
        config: ReferenceImageConfig,
        remaining: usize,
    ) -> Result<Self, String> {
        let bytes = std::fs::read(&config.path).map_err(|e| e.to_string())?;
        let (width, height, pixels) =
            io::decode_image_with_limit(&bytes, remaining).map_err(|e| e.to_string())?;
        Self::from_pixels(
            id,
            config,
            ReferencePixels {
                width,
                height,
                rgba: Arc::new(pixels),
            },
            false,
        )
    }

    fn from_pixels(
        id: u64,
        mut config: ReferenceImageConfig,
        image: ReferencePixels,
        ai_opened: bool,
    ) -> Result<Self, String> {
        let ReferencePixels {
            width,
            height,
            rgba: pixels,
        } = image;
        config.path = std::fs::canonicalize(&config.path).map_err(|e| e.to_string())?;
        // Older or hand-edited settings must not give the transform NaN/zero sizes.
        if !config.zoom.is_finite() || config.zoom <= 0.0 {
            config.zoom = 1.0;
            config.fit = true;
        }
        config.zoom = config.zoom.clamp(1.0 / width.max(height) as f32, 64.0);
        if !config.offset.iter().all(|v| v.is_finite()) {
            config.offset = [0.0; 2];
            config.fit = true;
        }
        if !config.size.iter().all(|v| v.is_finite() && *v >= 160.0) {
            config.size = ReferenceImageConfig::default().size;
        }
        config.position = config.position.filter(|p| p.iter().all(|v| v.is_finite()));
        Ok(Self {
            id,
            view: View {
                zoom: config.zoom,
                offset: config.offset.into(),
                mirror: config.mirror,
                ..View::default()
            },
            initial_size: config.size,
            initial_position: config.position,
            config,
            area: Rect::NOTHING,
            open: true,
            width,
            height,
            pixels,
            ai_opened,
            ai_client: 0,
            texture: None,
            texture_gray: false,
            texture_limit: 0,
            panning: false,
        })
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn info(&self, index: usize) -> ReferenceInfo {
        ReferenceInfo {
            id: self.id,
            index,
            filename: self
                .config
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            width: self.width,
            height: self.height,
        }
    }

    pub(super) fn shared_pixels(&self) -> ReferencePixels {
        ReferencePixels {
            width: self.width,
            height: self.height,
            rgba: self.pixels.clone(),
        }
    }

    pub(crate) fn viewport_id(&self) -> ViewportId {
        ViewportId::from_hash_of(("sumi-reference-image", self.id))
    }

    fn builder(&self) -> ViewportBuilder {
        let name = self
            .config
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let mut builder = ViewportBuilder::default()
            .with_title(trf("参考图 – {name}", &[("name", &name)]))
            .with_inner_size(self.initial_size)
            .with_min_inner_size([240.0, 160.0])
            .with_window_level(if self.config.on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
        if let Some(position) = self.initial_position {
            builder = builder.with_position(position);
        }
        builder
    }

    pub(crate) fn pick(&self, screen: Pos2) -> Option<[u8; 4]> {
        if !self.area.contains(screen) {
            return None;
        }
        let p = self.view.to_canvas(self.area, screen);
        if p.x < 0.0 || p.y < 0.0 || p.x >= self.width as f32 || p.y >= self.height as f32 {
            return None;
        }
        let offset = (p.y.floor() as usize * self.width as usize + p.x.floor() as usize) * 4;
        self.pixels[offset..offset + 4].try_into().ok()
    }

    fn display_image(&self, limit: usize) -> ColorImage {
        let limit = limit.max(1).min(u32::MAX as usize) as u32;
        let scale = f64::from(limit) / f64::from(self.width.max(self.height));
        let (w, h, mut pixels) = if scale < 1.0 {
            let w = (f64::from(self.width) * scale).round().max(1.0) as u32;
            let h = (f64::from(self.height) * scale).round().max(1.0) as u32;
            (
                w,
                h,
                io::downscale_rgba(&self.pixels, self.width, self.height, w, h),
            )
        } else {
            (self.width, self.height, self.pixels.as_ref().clone())
        };
        if self.config.grayscale {
            for p in pixels.as_chunks_mut::<4>().0 {
                // Luminance in linear light preserves perceived values when
                // comparing saturated reference colours in the gray view.
                let linear = egui::ecolor::linear_f32_from_gamma_u8;
                let gray = egui::ecolor::gamma_u8_from_linear_f32(
                    0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2]),
                );
                p[..3].fill(gray);
            }
        }
        ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels)
    }

    fn upload(&mut self, ctx: &egui::Context) {
        let limit = ctx.input(|i| i.max_texture_side).max(1);
        if self.texture.is_none()
            || self.texture_gray != self.config.grayscale
            || self.texture_limit != limit
        {
            let image = self.display_image(limit);
            let options = TextureOptions {
                magnification: egui::TextureFilter::Nearest,
                ..TextureOptions::LINEAR
            };
            if let Some(texture) = &mut self.texture {
                texture.set(image, options);
            } else {
                self.texture =
                    Some(ctx.load_texture(format!("reference-image-{}", self.id), image, options));
            }
            self.texture_gray = self.config.grayscale;
            self.texture_limit = limit;
        }
    }

    fn fit(&mut self) {
        // Very large references can need less than the canvas's 2% minimum.
        let size = (self.area.size() - vec2(24.0, 24.0)).max(vec2(1.0, 1.0));
        self.view.zoom = (size.x / self.width as f32)
            .min(size.y / self.height as f32)
            .min(1.0);
        self.view.center_on(
            self.area,
            pos2(self.width as f32 * 0.5, self.height as f32 * 0.5),
        );
    }

    fn zoom_at(&mut self, screen: Pos2, factor: f32) {
        let anchor = self.view.to_canvas(self.area, screen);
        self.view.zoom =
            (self.view.zoom * factor).clamp(1.0 / self.width.max(self.height) as f32, 64.0);
        self.view.offset += screen - self.view.to_screen(self.area, anchor);
        self.config.fit = false;
    }

    fn persistent_snapshot(&self) -> Option<ReferenceImageConfig> {
        (self.open && !self.ai_opened).then(|| ReferenceImageConfig {
            zoom: self.view.zoom,
            offset: self.view.offset.into(),
            mirror: self.view.mirror,
            ..self.config.clone()
        })
    }

    fn content(&mut self, ui: &mut egui::Ui, native: bool, can_pick: bool) -> Option<[u8; 4]> {
        let mut fit = false;
        let mut actual = false;
        let mut mirror = false;
        ui.horizontal_wrapped(|ui| {
            fit = ui.button(tr("适合窗口")).clicked();
            actual = ui.button("1:1").clicked();
            mirror = ui
                .selectable_label(self.view.mirror, tr("水平翻转 (H)"))
                .clicked();
            ui.toggle_value(&mut self.config.grayscale, tr("灰度"));
            ui.add_enabled_ui(native, |ui| {
                ui.toggle_value(&mut self.config.on_top, tr("置顶"));
            });
        });
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.area = area;
        if !area.is_positive() {
            return None;
        }
        self.config.fit |= fit;
        if self.config.fit {
            self.fit();
        }
        if actual {
            self.zoom_at(area.center(), 1.0 / self.view.zoom);
        }
        if mirror || ui.input(|i| i.key_pressed(Key::H)) {
            self.view.toggle_mirror(area);
        }
        let space = ui.input(|i| i.key_down(Key::Space));
        if response.hovered() {
            ui.input(|i| {
                if let Some(pos) = i.pointer.hover_pos()
                    && i.smooth_scroll_delta.y != 0.0
                {
                    self.zoom_at(pos, (i.smooth_scroll_delta.y * 0.002).exp());
                }
                if i.pointer.primary_pressed() {
                    self.panning = space;
                }
            });
        }
        if response.dragged_by(PointerButton::Primary) && space {
            self.panning = true;
        }
        if response.dragged_by(PointerButton::Middle)
            || (response.dragged_by(PointerButton::Primary) && self.panning)
        {
            self.view.offset += ui.input(|i| i.pointer.delta());
            self.config.fit = false;
        }
        let picked =
            if can_pick && response.clicked_by(PointerButton::Primary) && !space && !self.panning {
                response.interact_pointer_pos().and_then(|p| self.pick(p))
            } else {
                None
            };
        // Retain the pan gesture through release, even if Space was released first.
        if !ui.input(|i| i.pointer.primary_down()) {
            self.panning = false;
        }
        self.upload(ui.ctx());
        let painter = ui.painter().with_clip_rect(area);
        painter.rect_filled(area, 0.0, crate::ui::theme::CANVAS_OUTSIDE);
        let rect = Rect::from_two_pos(
            self.view.to_screen(area, Pos2::ZERO),
            self.view
                .to_screen(area, pos2(self.width as f32, self.height as f32)),
        );
        painter.rect_filled(rect, 0.0, Color32::WHITE);
        let uv = if self.view.mirror {
            Rect::from_min_max(pos2(1.0, 0.0), pos2(0.0, 1.0))
        } else {
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))
        };
        if let Some(texture) = &self.texture {
            painter.image(texture.id(), rect, uv, Color32::WHITE);
        }
        picked
    }
}

impl App {
    pub(super) fn choose_reference_images(&mut self) {
        if let Some(paths) = self
            .file_dialog(false)
            .set_title(tr("打开参考图"))
            .add_filter(tr("图像 (PNG / JPEG)"), &["png", "jpg", "jpeg"])
            .pick_files()
        {
            for path in paths {
                if let Err(e) = self.open_reference_image(&path) {
                    self.status = trf("⚠ 无法打开参考图：{error}", &[("error", &e)]);
                }
            }
        }
    }

    pub(crate) fn open_reference_image(&mut self, path: &Path) -> Result<(), String> {
        if self.reference_images.len() >= crate::ui::config::MAX_REFERENCE_IMAGES {
            return Err(tr("最多同时打开 16 张参考图").into());
        }
        let reference = ReferenceImage::load(
            self.next_reference_image,
            ReferenceImageConfig {
                path: path.to_path_buf(),
                ..Default::default()
            },
        )?;
        self.insert_reference(reference);
        Ok(())
    }

    fn insert_reference(&mut self, reference: ReferenceImage) {
        self.next_reference_image += 1;
        self.reference_images.push(reference);
        self.remember_reference_images();
    }

    /// A client replaces its own window, or one a disconnected client left.
    fn ai_owned(r: &ReferenceImage, client: u64) -> bool {
        r.ai_opened && (r.ai_client == client || r.ai_client == 0)
    }

    pub(super) fn ai_reference_budget(&self, client: u64) -> usize {
        MAX_REFERENCE_BYTES.saturating_sub(
            self.reference_images
                .iter()
                .filter(|r| !Self::ai_owned(r, client))
                .map(|r| r.pixels.len())
                .sum(),
        )
    }

    /// Windows of clients that disconnected become anyone's to replace.
    pub(super) fn orphan_ai_references(&mut self, live: &[u64]) {
        for r in &mut self.reference_images {
            if !live.contains(&r.ai_client) {
                r.ai_client = 0;
            }
        }
    }

    fn check_ai_reference_count(references: &[ReferenceImage], client: u64) -> Result<(), String> {
        if references
            .iter()
            .filter(|r| !Self::ai_owned(r, client))
            .count()
            >= crate::ui::config::MAX_REFERENCE_IMAGES
        {
            return Err("最多同时打开 16 张参考图".into()); // i18n: keep
        }
        Ok(())
    }

    pub(super) fn open_ai_reference(
        &mut self,
        client: u64,
        path: &Path,
        image: ReferencePixels,
    ) -> Result<(), String> {
        Self::check_ai_reference_count(&self.reference_images, client)?;
        if image.rgba.len() > self.ai_reference_budget(client) {
            return Err("参考图像素超过 2 GiB 上限".into()); // i18n: keep
        }
        let mut reference = ReferenceImage::from_pixels(
            self.next_reference_image,
            ReferenceImageConfig {
                path: path.to_path_buf(),
                ..Default::default()
            },
            image,
            true,
        )?;
        reference.ai_client = client;
        self.reference_images.retain(|r| !Self::ai_owned(r, client));
        self.insert_reference(reference);
        Ok(())
    }

    pub(super) fn close_ai_reference(&mut self, client: u64) {
        self.reference_images.retain(|r| !Self::ai_owned(r, client));
        self.remember_reference_images();
    }

    pub(crate) fn restore_reference_images(&mut self) {
        let mut remaining = MAX_REFERENCE_BYTES.saturating_sub(
            self.reference_images
                .iter()
                .map(|r| r.pixels.len())
                .sum::<usize>(),
        );
        for config in self
            .ui_cfg
            .reference_images
            .iter()
            .take(
                crate::ui::config::MAX_REFERENCE_IMAGES.saturating_sub(self.reference_images.len()),
            )
            .cloned()
        {
            match ReferenceImage::load_with_limit(
                self.next_reference_image,
                config.clone(),
                remaining,
            ) {
                Ok(reference) => {
                    remaining -= reference.pixels.len();
                    self.next_reference_image += 1;
                    self.reference_images.push(reference);
                }
                // Only in the log: moving or deleting a reference picture is
                // everyday housekeeping, not something to warn about at the
                // next start (the self-test holds this to be so).
                Err(e) => eprintln!(
                    "sumi: cannot reopen reference {}: {e}",
                    config.path.display()
                ),
            }
        }
        self.remember_reference_images();
    }

    pub(crate) fn remember_reference_images(&mut self) {
        self.ui_cfg.reference_images = self
            .reference_images
            .iter()
            .filter_map(ReferenceImage::persistent_snapshot)
            .collect();
    }

    pub(crate) fn pick_reference_color(&mut self, [r, g, b, a]: [u8; 4]) {
        if a == 0 {
            self.transparent_paint = true;
            self.status = tr("取色：透明").into();
        } else {
            self.color = sumi_core::Color([r, g, b]);
            self.transparent_paint = false;
        }
    }

    pub(super) fn show_reference_images(&mut self, ctx: &egui::Context) {
        let mut references = std::mem::take(&mut self.reference_images);
        let mut dropped = Vec::new();
        references.retain_mut(|reference| {
            if !reference.open {
                return false;
            }
            ctx.show_viewport_immediate(
                reference.viewport_id(),
                reference.builder(),
                |ui, class| {
                    let native = class != ViewportClass::EmbeddedWindow;
                    if let Some(pixel) = reference.content(ui, native, !self.mcp_running()) {
                        self.pick_reference_color(pixel);
                        ctx.request_repaint();
                    }
                    ui.input(|i| {
                        reference.open = !i.viewport().close_requested();
                        if native {
                            if let Some(rect) = i.viewport().outer_rect {
                                reference.config.position = Some(rect.min.into());
                            }
                            if let Some(rect) = i.viewport().inner_rect.filter(|r| r.is_positive())
                            {
                                reference.config.size = rect.size().into();
                            }
                        }
                    });
                    if native || ui.ui_contains_pointer() {
                        // Embedded viewports share the root input; consume drops here so
                        // the main canvas cannot also paste the reference into a layer.
                        ui.input_mut(|i| {
                            dropped.extend(
                                std::mem::take(&mut i.raw.dropped_files)
                                    .into_iter()
                                    .map(|f| f.path().to_path_buf()),
                            );
                        });
                    }
                },
            );
            reference.open
        });
        self.reference_images = references;
        for path in dropped {
            if let Err(e) = self.open_reference_image(&path) {
                self.status = trf("⚠ 无法打开参考图：{error}", &[("error", &e)]);
            }
        }
        self.remember_reference_images();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers};

    #[test]
    fn restored_references_share_a_decoded_byte_budget() {
        let path =
            std::env::temp_dir().join(format!("sumi-reference-budget-{}.png", std::process::id()));
        std::fs::write(&path, io::encode_png(&[255; 16], 2, 2).unwrap()).unwrap();
        let config = ReferenceImageConfig {
            path: path.clone(),
            ..Default::default()
        };
        let mut remaining = 16;
        let image = ReferenceImage::load_with_limit(0, config.clone(), remaining).unwrap();
        remaining -= image.pixels.len();
        let error = ReferenceImage::load_with_limit(1, config, remaining)
            .err()
            .unwrap();
        assert!(error.contains("decoded-byte limit"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ai_reference_limit_counts_other_clients_and_allows_replacement() {
        let mut refs: Vec<_> = (0..crate::ui::config::MAX_REFERENCE_IMAGES - 1)
            .map(|_| fixture())
            .collect();
        assert!(App::check_ai_reference_count(&refs, 1).is_ok());
        let mut owned = fixture();
        owned.ai_opened = true;
        owned.ai_client = 1;
        refs.push(owned);
        assert!(App::check_ai_reference_count(&refs, 2).is_err());
        assert!(App::check_ai_reference_count(&refs, 1).is_ok());
        refs.last_mut().unwrap().ai_client = 0;
        assert!(App::check_ai_reference_count(&refs, 2).is_ok());
    }

    fn fixture() -> ReferenceImage {
        let config = ReferenceImageConfig::default();
        let mut pixels = [220, 35, 65, 255].repeat(64 * 32);
        pixels[(8 * 64 + 11) * 4..(8 * 64 + 12) * 4].copy_from_slice(&[20, 150, 225, 128]);
        ReferenceImage {
            id: 0,
            view: View::default(),
            area: Rect::from_min_size(Pos2::ZERO, vec2(480.0, 360.0)),
            open: true,
            width: 64,
            height: 32,
            pixels: Arc::new(pixels),
            ai_opened: false,
            ai_client: 0,
            texture: None,
            texture_gray: false,
            texture_limit: 0,
            initial_size: config.size,
            initial_position: None,
            config,
            panning: false,
        }
    }

    #[test]
    fn only_open_user_references_are_persisted() {
        let mut reference = fixture();
        reference.config.path = "paper.png".into();
        assert_eq!(
            reference.persistent_snapshot().unwrap().path,
            reference.config.path
        );
        reference.ai_opened = true;
        assert!(reference.persistent_snapshot().is_none());
        reference.ai_opened = false;
        reference.open = false;
        assert!(reference.persistent_snapshot().is_none());
    }

    #[test]
    fn display_limit_and_gray_leave_source_pixels_intact() {
        let mut reference = fixture();
        let source = reference.pixels.clone();
        assert_eq!(reference.display_image(128).size, [64, 32]);
        assert_eq!(reference.display_image(16).size, [16, 8]);
        assert_eq!(reference.display_image(0).size, [1, 1]);
        reference.config.grayscale = true;
        let gray = reference.display_image(16);
        assert!(gray.pixels.iter().all(|p| p.r() == p.g() && p.g() == p.b()));
        assert_eq!(reference.pixels, source);
        assert_eq!(reference.pick(pos2(11.5, 8.5)), Some([20, 150, 225, 128]));
        assert_eq!(reference.pick(pos2(-0.1, 0.0)), None);
        assert_eq!(reference.pick(pos2(64.0, 0.0)), None);
        assert_eq!(reference.pick(pos2(0.0, 32.0)), None);
    }

    #[test]
    fn zoom_and_mirror_keep_the_source_point() {
        let mut reference = fixture();
        reference.fit();
        let at = reference.view.to_screen(reference.area, pos2(11.5, 8.5));
        reference.zoom_at(at, 3.0);
        assert_eq!(reference.pick(at), Some([20, 150, 225, 128]));
        reference.view.toggle_mirror(reference.area);
        let at = reference.view.to_screen(reference.area, pos2(11.5, 8.5));
        assert_eq!(reference.pick(at), Some([20, 150, 225, 128]));
        reference.width = 100_000;
        reference.fit();
        assert!(reference.view.zoom < crate::canvas::MIN_ZOOM);
        let before = reference.view.zoom;
        reference.zoom_at(reference.area.center(), 1.1);
        assert!((reference.view.zoom - before * 1.1).abs() < 1e-6);
    }

    fn frame(
        ctx: &egui::Context,
        reference: &mut ReferenceImage,
        events: Vec<Event>,
    ) -> Option<[u8; 4]> {
        frame_with_picking(ctx, reference, events, true)
    }

    fn frame_with_picking(
        ctx: &egui::Context,
        reference: &mut ReferenceImage,
        events: Vec<Event>,
        can_pick: bool,
    ) -> Option<[u8; 4]> {
        let mut picked = None;
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480.0, 360.0))),
                events,
                ..Default::default()
            },
            |ui| {
                picked = reference.content(ui, true, can_pick);
            },
        )
        .drop_without_applying_deltas();
        picked
    }

    fn button(at: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        }
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn reference_click_only_picks_when_window_colors_are_editable() {
        let ctx = egui::Context::default();
        let mut reference = fixture();
        frame(&ctx, &mut reference, Vec::new());
        let at = reference.view.to_screen(reference.area, pos2(11.5, 8.5));
        let click = || {
            vec![
                Event::PointerMoved(at),
                button(at, PointerButton::Primary, true, Modifiers::NONE),
                button(at, PointerButton::Primary, false, Modifiers::NONE),
            ]
        };
        assert_eq!(
            frame_with_picking(&ctx, &mut reference, click(), false),
            None
        );
        assert_eq!(
            frame_with_picking(&ctx, &mut reference, click(), true),
            Some([20, 150, 225, 128])
        );
    }

    #[test]
    fn pointer_controls_pick_and_pan_without_painting() {
        let ctx = egui::Context::default();
        let mut reference = fixture();
        frame(&ctx, &mut reference, Vec::new());
        let at = reference.view.to_screen(reference.area, pos2(11.5, 8.5));
        for modifiers in [Modifiers::NONE, Modifiers::ALT] {
            let picked = frame(
                &ctx,
                &mut reference,
                vec![
                    Event::PointerMoved(at),
                    button(at, PointerButton::Primary, true, modifiers),
                    button(at, PointerButton::Primary, false, modifiers),
                ],
            );
            assert_eq!(picked, Some([20, 150, 225, 128]));
        }
        reference.config.grayscale = true;
        frame(&ctx, &mut reference, vec![key(Key::H, true)]);
        assert!(reference.view.mirror && reference.texture_gray);
        let offset = reference.view.offset;
        frame(
            &ctx,
            &mut reference,
            vec![
                key(Key::Space, true),
                button(at, PointerButton::Primary, true, Modifiers::NONE),
            ],
        );
        let end = at + vec2(30.0, 20.0);
        assert_eq!(
            frame(&ctx, &mut reference, vec![Event::PointerMoved(end)]),
            None
        );
        assert_eq!(
            frame(
                &ctx,
                &mut reference,
                vec![
                    key(Key::Space, false),
                    button(end, PointerButton::Primary, false, Modifiers::NONE)
                ]
            ),
            None
        );
        assert_eq!(reference.view.offset, offset + vec2(30.0, 20.0));
        assert!(!reference.config.fit);
        let offset = reference.view.offset;
        frame(
            &ctx,
            &mut reference,
            vec![button(end, PointerButton::Middle, true, Modifiers::NONE)],
        );
        frame(&ctx, &mut reference, vec![Event::PointerMoved(at)]);
        frame(
            &ctx,
            &mut reference,
            vec![button(at, PointerButton::Middle, false, Modifiers::NONE)],
        );
        assert_eq!(reference.view.offset, offset - vec2(30.0, 20.0));
        let anchor = reference.view.to_canvas(reference.area, at);
        let zoom = reference.view.zoom;
        frame(
            &ctx,
            &mut reference,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 120.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(reference.view.zoom > zoom);
        assert!((reference.view.to_canvas(reference.area, at) - anchor).length() < 0.001);
    }
}
