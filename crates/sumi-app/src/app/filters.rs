//! Live filter previews leave the document unchanged until confirmation.
//! The dialogs cover hue and saturation (452×197), brightness and contrast
//! (464×175), Gaussian blur (496×141) and layer outlines (346×187).
//!
//! Background job dispatch and polling adapted from GrazySAI
//! (crates/paint-app/src/main.rs, update_filter and poll_filter, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9, MIT, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md). Sumi composites an immutable
//! snapshot and validates the prepared command before committing it.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui::{self, Id, pos2, vec2};
use sumi_core::outline::Position;

use crate::canvas::TileTextures;
use sumi_core::command::{EffectSource, PreparedEffect};
/// For the self-test.
pub(crate) use sumi_core::outline::Position as OutlinePosition;
use sumi_core::{Color, Command, LayerId};

use super::App;
use crate::i18n::{tr, trc, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets;
use crate::xform::Preview;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    HueSaturation,
    BrightnessContrast,
    GaussianBlur,
    /// 图层 → 描边 (SAI shares the dialog with 扩展/收缩选区).
    Outline,
}

pub struct FilterDialog {
    kind: FilterKind,
    layer: LayerId,
    /// Slider values (hue / saturation / lightness, brightness / contrast /
    /// 颜色浓度, or the blur radius in the first slot).
    pub vals: [f32; 3],
    colorize: bool,
    sample_outside: bool,
    /// 描边: where the band lies, whether the canvas edge is an edge, and
    /// the foreground color when the dialog opened.
    pub(crate) outline_position: Position,
    canvas_border: bool,
    color: Color,
    show_preview: bool,
    /// The command the preview on screen was made from.
    pub(crate) shown: Option<Command>,
    pub(crate) preview: Option<Preview>,
    source: Arc<EffectSource>,
    /// The layers below and above the filtered one in `source`, composited
    /// by the first preview and kept for the next ones (the source copy of
    /// the document never changes).
    cache: Arc<PreviewCache>,
    request: Option<FilterJob>,
    prepared: Option<PreparedEffect>,
    // Original display textures for exactly the currently previewed tiles.
    originals: TileTextures,
}

/// Made on first use, in the preview thread.
type PreviewCache = std::sync::OnceLock<Option<sumi_core::StrokeCache>>;

struct Rendered {
    effect: PreparedEffect,
    preview: Preview,
    textures: TileTextures,
}

struct FilterJob {
    cmd: Command,
    rx: mpsc::Receiver<Result<Rendered, String>>,
    // Dropping the request revokes all subsequent work and publication.
    _alive: Arc<()>,
}

impl FilterDialog {
    fn command(&self) -> Command {
        let layer = self.layer;
        let [a, b, c] = self.vals;
        match self.kind {
            FilterKind::HueSaturation => Command::AdjustHueSaturation {
                layer,
                hue: a,
                saturation: b,
                lightness: c,
                colorize: self.colorize,
            },
            FilterKind::BrightnessContrast => Command::AdjustBrightnessContrast {
                layer,
                brightness: a,
                contrast: b,
                saturation: c,
            },
            FilterKind::GaussianBlur => Command::GaussianBlur {
                layer,
                radius: a,
                sample_outside: self.sample_outside,
            },
            FilterKind::Outline => Command::Outline {
                layer,
                color: self.color,
                width: a,
                position: self.outline_position,
                canvas_border: self.canvas_border,
            },
        }
    }

    /// True when the settings change nothing.
    fn neutral(&self) -> bool {
        match self.kind {
            FilterKind::GaussianBlur | FilterKind::Outline => false,
            FilterKind::HueSaturation => !self.colorize && self.vals == [0.0; 3],
            FilterKind::BrightnessContrast => self.vals == [0.0; 3],
        }
    }
}

/// Blur preferences are live, even on Cancel. Borrow them separately so the
/// controls cannot reach the document, preview cache or outstanding job.
struct BlurPreferences<'a> {
    scale: &'a mut usize,
    radius: &'a mut f32,
    sample_outside: &'a mut bool,
    has_selection: bool,
}

#[derive(Clone, Copy)]
struct BlurScale {
    step: f32,
    ticks: f32,
}

impl BlurScale {
    const ALL: [Self; 3] = [
        Self {
            step: 0.1,
            ticks: 400.0,
        },
        Self {
            step: 0.5,
            ticks: 400.0,
        },
        Self {
            step: 5.0,
            ticks: 200.0,
        },
    ];

    fn fraction(self, radius: f32) -> f32 {
        (radius / self.step - 1.0) / (self.ticks - 1.0)
    }

    fn radius(self, fraction: f32) -> f32 {
        (1.0 + fraction * (self.ticks - 1.0)).round() * self.step
    }

    /// The nearest radius this scale can show, for a change of scale. (The
    /// rounding is sumi's own choice; no reference value was measured.)
    fn snap(self, radius: f32) -> f32 {
        (radius / self.step).round().clamp(1.0, self.ticks) * self.step
    }
}

fn show_filter(
    ctx: &egui::Context,
    m: &t::Metrics,
    d: &mut FilterDialog,
    scale_id: Id,
    blur: BlurPreferences<'_>,
) -> Option<Answer> {
    let s = m.scale;
    let q = |v: f32| (v * s).round();
    let (title, size) = match d.kind {
        FilterKind::HueSaturation => (tr("色相/饱和度"), vec2(452.0, 197.0)),
        FilterKind::BrightnessContrast => (tr("亮度/对比度"), vec2(464.0, 175.0)),
        FilterKind::GaussianBlur => (tr("高斯模糊"), vec2(496.0, 141.0)),
        FilterKind::Outline => (tr("描边"), vec2(346.0, 187.0)),
    };
    // the slider labels' column (and the blur's check box) grow with a
    // longer language; the window grows by as much
    let slider_labels: &[&str; 3] = if d.kind == FilterKind::HueSaturation {
        &[tr("色相："), tr("饱和度："), tr("明度：")]
    } else {
        &[tr("亮度："), tr("对比度："), tr("颜色浓度：")]
    };
    let e = match d.kind {
        FilterKind::HueSaturation => dlg::left_labels(ctx, slider_labels, 53.0, m),
        FilterKind::BrightnessContrast => dlg::left_labels(ctx, slider_labels, 64.0, m),
        FilterKind::GaussianBlur => {
            dlg::label_room(ctx, &[tr("半径：")], 36.0, m)
                + dlg::label_room(ctx, &[tr("采样选区外")], 206.0, m)
        }
        FilterKind::Outline => {
            dlg::label_room(ctx, &[tr("宽度："), tr("位置：")], 36.0, m)
                + dlg::label_room(
                    ctx,
                    &[tr("应用到画布边界线"), tr("调整滑块时更新预览")],
                    262.0 - dlg::letter(ctx, m),
                    m,
                )
        }
    };
    let size = size + vec2(e, 0.0);
    // Snapshot the popup before drawing it. Its closing click can otherwise
    // hit a footer button underneath in this same frame.
    let scale_list_open = d.kind == FilterKind::GaussianBlur
        && ctx.data(|data| {
            data.get_temp::<bool>(scale_id.with("open"))
                .unwrap_or(false)
        });
    dlg::show(ctx, "sumi-filter", title, size, false, m, |ui, c| {
        match d.kind {
            FilterKind::Outline => outline_controls(
                ui,
                c,
                m,
                &mut d.vals[0],
                &mut d.outline_position,
                &mut d.canvas_border,
            ),
            FilterKind::GaussianBlur => blur_controls(
                ui,
                c,
                m,
                scale_id,
                &mut d.vals[0],
                &mut d.sample_outside,
                blur,
            ),
            FilterKind::HueSaturation | FilterKind::BrightnessContrast => {
                color_controls(ui, c, m, d, slider_labels, e)
            }
        }
        let fy = c.max.y - q(34.0) + 1.0 + q(6.0) + q(3.0);
        let (resp, _) = widgets::check_box(
            ui,
            pos2(c.min.x + q(13.0), fy),
            tr("预览"),
            d.show_preview,
            true,
            Id::unique("flt-preview"),
            m,
        );
        if resp.clicked() {
            d.show_preview = !d.show_preview;
        }
        dlg::ok_cancel(ui, c, m).filter(|_| !scale_list_open)
    })
}

// Outline and blur place the same thin track after a localized label.
// The label shift shortens the track, keeping its right endpoint fixed.
fn labeled_track(
    ui: &egui::Ui,
    c: egui::Rect,
    m: &t::Metrics,
    dx: f32,
    width: f32,
    label: &str,
) -> egui::Rect {
    let q = |v: f32| (v * m.scale).round();
    let track = r(
        c.min.x + q(54.0) + dx,
        c.min.y + q(25.0),
        q(width) - dx,
        2.0,
    );
    paint::text_at(
        ui.painter(),
        c.min.x + q(13.0),
        track.min.y + 1.0,
        label,
        m.font,
        t::TEXT,
    );
    track
}

fn outline_controls(
    ui: &mut egui::Ui,
    c: egui::Rect,
    m: &t::Metrics,
    width: &mut f32,
    position: &mut Position,
    border: &mut bool,
) {
    let q = |v: f32| (v * m.scale).round();
    let dx = dlg::label_shift(ui, &[tr("宽度："), tr("位置：")], m);
    let track = labeled_track(ui, c, m, dx, 250.0, tr("宽度："));
    let v = *width;
    let frac = (v - 1.0) / 99.0;
    if let Some(f) = dlg::filter_slider(
        ui,
        track,
        Id::unique("flt-outline-w"),
        tr("(1～100)"),
        &format!("{}", v as u32),
        frac,
        m,
    ) {
        *width = (1.0 + f * 99.0).round();
    }
    let y = c.min.y + q(49.0);
    paint::text_at(
        ui.painter(),
        c.min.x + q(13.0),
        y + q(8.0),
        tr("位置："),
        m.font,
        t::TEXT,
    );
    let mut x = c.min.x + q(50.0) + dx;
    for (label, pos) in [
        ("内侧", Position::Inside),  // i18n: key
        ("居中", Position::Center),  // i18n: key
        ("外侧", Position::Outside), // i18n: key
    ] {
        let (clicked, w) = dlg::radio(
            ui,
            pos2(x, y),
            tr(label),
            *position == pos,
            true,
            Id::unique(("flt-outline-pos", label)),
            m,
        );
        if clicked {
            *position = pos;
        }
        x += w + q(9.0);
    }
    let (resp, _) = widgets::check_box(
        ui,
        pos2(c.min.x + q(50.0) + dx, c.min.y + q(73.0)),
        tr("应用到画布边界线"),
        *border,
        true,
        Id::unique("flt-outline-edge"),
        m,
    );
    if resp.clicked() {
        *border = !*border;
    }
    // the preview always follows the slider (throttled by cost)
    widgets::check_box(
        ui,
        pos2(c.min.x + q(50.0) + dx, c.min.y + q(95.0)),
        tr("调整滑块时更新预览"),
        true,
        false,
        Id::unique("flt-outline-live"),
        m,
    );
}

fn blur_controls(
    ui: &mut egui::Ui,
    c: egui::Rect,
    m: &t::Metrics,
    scale_id: Id,
    radius: &mut f32,
    outside: &mut bool,
    prefs: BlurPreferences<'_>,
) {
    let q = |v: f32| (v * m.scale).round();
    let dx = dlg::label_shift(ui, &[tr("半径：")], m);
    let track = labeled_track(ui, c, m, dx, 401.0, tr("半径："));
    let v = *radius;
    // As in SAI 2: integer ticks, a caption for each scale.
    let captions = [
        tr("x0.1 (0.1～40.0)"),
        tr("x0.5 (0.5～200.0)"),
        tr("x5.0 (5.0～1000.0)"),
    ];
    // Apply the old scale first. Changing scale then snaps the current
    // radius to a tick of the newly selected scale.
    let scale = BlurScale::ALL[*prefs.scale];
    let frac = scale.fraction(v);
    if let Some(f) = dlg::filter_slider(
        ui,
        track,
        Id::unique("flt-radius"),
        "",
        &format!("{v:.1}"),
        frac,
        m,
    ) {
        *radius = scale.radius(f);
        *prefs.radius = *radius;
    }
    if let Some(i) = widgets::combo(
        ui,
        r(c.min.x + q(54.0) + dx, c.min.y + q(44.0), q(182.0), q(21.0)),
        scale_id,
        captions[*prefs.scale],
        &captions.map(|s| widgets::DropItem::Text(s.into())),
        Some(*prefs.scale),
        true,
        m,
    ) {
        *prefs.scale = i;
        *prefs.radius = BlurScale::ALL[i].snap(*radius);
        *radius = *prefs.radius;
    }
    let enabled = prefs.has_selection;
    let (resp, _) = widgets::check_box(
        ui,
        pos2(c.min.x + q(256.0) + dx, c.min.y + q(49.0)),
        tr("采样选区外"),
        *outside,
        enabled,
        Id::unique("flt-sample-outside"),
        m,
    );
    if resp.clicked() && enabled {
        *outside = !*outside;
        *prefs.sample_outside = *outside;
    }
}

fn color_controls(
    ui: &mut egui::Ui,
    c: egui::Rect,
    m: &t::Metrics,
    d: &mut FilterDialog,
    labels: &[&str; 3],
    e: f32,
) {
    let q = |v: f32| (v * m.scale).round();
    let kind = d.kind;
    let (colon, x0, x1, ranges): (f32, f32, f32, [f32; 3]) = if kind == FilterKind::HueSaturation {
        (53.0 + e, 65.0 + e, 426.0 + e, [180.0, 100.0, 100.0])
    } else {
        (64.0 + e, 77.0 + e, 437.0 + e, [100.0; 3])
    };
    for (i, label) in labels.iter().enumerate() {
        let y = c.min.y + q([25.0, 55.0, 84.0][i]);
        let track = r(c.min.x + q(x0), y, q(x1 - x0), 2.0);
        dlg::label_right(ui, c.min.x + q(colon), y + 1.0, label, m);
        let range = ranges[i];
        let v = d.vals[i];
        let frac = (v + range) / (2.0 * range);
        let text = format!("{:+}", v as i32);
        let range_text = trf(
            "({min}～{max})",
            &[("min", &(-range as i32)), ("max", &(range as i32))],
        );
        if let Some(f) = dlg::filter_slider(
            ui,
            track,
            Id::unique(("flt-slider", i)),
            &range_text,
            &text,
            frac,
            m,
        ) {
            d.vals[i] = (f * 2.0 * range - range).round();
        }
    }
    if kind == FilterKind::HueSaturation {
        let (resp, _) = widgets::check_box(
            ui,
            pos2(c.min.x + q(61.0 + e), c.min.y + q(105.0)),
            trc("色相饱和度", "着色"),
            d.colorize,
            true,
            Id::unique("flt-colorize"),
            m,
        );
        if resp.clicked() {
            d.colorize = !d.colorize;
        }
    }
}

impl App {
    /// Open a filter dialog for the active layer (when the filter can work
    /// on it).
    pub fn open_filter(&mut self, kind: FilterKind) {
        if matches!(
            kind,
            FilterKind::HueSaturation | FilterKind::BrightnessContrast
        ) && let Some(why) = self.adjustment_problem(self.doc.active_layer, false, false)
        {
            self.status = why.into();
            return;
        }
        self.finish_transform(true);
        let validation = Command::AdjustHueSaturation {
            layer: self.doc.active_layer,
            hue: 0.0,
            saturation: 0.0,
            lightness: 0.0,
            colorize: false,
        };
        let source = match self.doc.editor.effect_source(&validation) {
            Ok(source) => Arc::new(source),
            Err(e) => {
                self.status = format!("⚠ {}", crate::i18n::error_text(&e));
                return;
            }
        };
        self.cancel_filter();
        let d = FilterDialog {
            kind,
            layer: self.doc.active_layer,
            vals: if kind == FilterKind::GaussianBlur {
                [self.blur_radius, 0.0, 0.0]
            } else if kind == FilterKind::Outline {
                [1.0, 0.0, 0.0]
            } else {
                [0.0; 3]
            },
            colorize: false,
            sample_outside: self.blur_sample_outside,
            outline_position: Position::Inside,
            canvas_border: false,
            color: self.color,
            show_preview: true,
            shown: None,
            preview: None,
            source,
            cache: Arc::default(),
            request: None,
            prepared: None,
            originals: TileTextures::default(),
        };
        self.filter = Some(d);
    }

    pub fn filter_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.filter.take() else {
            return;
        };
        if !d.source.is_current(&self.doc.editor) || self.mcp_running() {
            self.restore_filter(&mut d);
            return;
        }
        let scale_id = Id::unique("flt-scale");
        let blur = BlurPreferences {
            has_selection: d.kind == FilterKind::GaussianBlur && self.has_selection(),
            scale: &mut self.blur_scale,
            radius: &mut self.blur_radius,
            sample_outside: &mut self.blur_sample_outside,
        };
        let answer = show_filter(ctx, &self.metrics, &mut d, scale_id, blur);
        // Resolve the answer before updating the preview. A closing frame
        // restores the original tiles and never requests another preview.
        match answer {
            Some(a) => {
                ctx.data_mut(|data| data.remove::<bool>(scale_id.with("open")));
                let cmd = d.command();
                self.restore_filter(&mut d);
                if a == Answer::Ok && !d.neutral() {
                    let prepared = d
                        .poll_job(&cmd)
                        .and_then(Result::ok)
                        .map(|r| r.effect)
                        .or_else(|| {
                            (d.shown.as_ref() == Some(&cmd))
                                .then_some(d.prepared)
                                .flatten()
                        });
                    d.request = None;
                    self.apply_with(cmd, None, prepared.map(Into::into));
                }
            }
            None => {
                self.update_filter_preview(ctx, &mut d);
                self.filter = Some(d);
            }
        }
    }

    fn restore_filter(&mut self, d: &mut FilterDialog) {
        if let Some(p) = d.preview.take() {
            self.doc.tiles.swap_preview(&mut d.originals, &p.touched);
            if !d.source.is_current(&self.doc.editor) {
                self.doc.stale_tiles.extend(p.touched);
            }
            d.originals = TileTextures::default();
        }
    }

    pub(crate) fn filter_worker_running(&self) -> bool {
        self.filter_worker
            .as_ref()
            .is_some_and(|h| !h.is_finished())
    }

    pub(super) fn cancel_filter(&mut self) {
        if let Some(mut d) = self.filter.take() {
            self.restore_filter(&mut d);
        }
    }

    fn update_filter_preview(&mut self, ctx: &egui::Context, d: &mut FilterDialog) {
        if !d.show_preview || d.neutral() {
            self.restore_filter(d);
            d.request = None;
            d.shown = None;
            d.prepared = None;
            return;
        }
        let cmd = d.command();
        if d.request.as_ref().is_some_and(|r| r.cmd != cmd) {
            d.request = None;
        }
        if d.shown.as_ref() == Some(&cmd) {
            return;
        }
        if let Some(result) = d.poll_job(&cmd) {
            self.restore_filter(d);
            match result {
                Ok(mut r) => {
                    self.doc
                        .tiles
                        .swap_preview(&mut r.textures, &r.preview.touched);
                    d.originals = r.textures;
                    d.preview = Some(r.preview);
                    d.prepared = Some(r.effect);
                    d.shown = Some(cmd);
                }
                Err(e) => {
                    self.status = trf("⚠ 预览失败：{error}", &[("error", &e)]);
                    d.show_preview = false;
                }
            }
            ctx.request_repaint();
            return;
        }
        if d.request.is_some() {
            return;
        }
        // Sumi schedules at most one calculation across all dialogs. While
        // it runs, the current controls themselves hold the latest request.
        if self.filter_worker_running() {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        match d.start_job(ctx, cmd) {
            Ok(worker) => self.filter_worker = Some(worker),
            Err(e) => {
                self.restore_filter(d);
                self.status = trf(
                    "⚠ 无法启动预览线程：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                );
                d.show_preview = false;
                ctx.request_repaint();
            }
        }
    }
}

impl FilterDialog {
    // Adapted from GrazySAI's update_filter: one snapshot, a one-shot
    // receiver, and a repaint once the background result is available.
    fn start_job(
        &mut self,
        ctx: &egui::Context,
        cmd: Command,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        let (source, layer, wake) = (self.source.clone(), self.layer, ctx.clone());
        let cache = self.cache.clone();
        let (tx, rx) = mpsc::channel();
        let alive = Arc::new(());
        let valid = Arc::downgrade(&alive);
        let settings = cmd.clone();
        let worker = std::thread::Builder::new()
            .name("filter preview".into())
            .spawn(move || {
                sumi_core::parallelism::enter_background();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    render_filter(&source, &cache, layer, settings, &valid, &wake)
                }))
                .unwrap_or_else(|_| Err(tr("计算线程异常退出").into()));
                if let Some(result) = result.transpose() {
                    let _ = tx.send(result);
                }
                wake.request_repaint();
            })?;
        self.request = Some(FilterJob {
            cmd,
            rx,
            _alive: alive,
        });
        Ok(worker)
    }

    // Adapted from GrazySAI's poll_filter. Each receiver belongs to one
    // generation; dropping it also prevents publication across dialogs.
    fn poll_job(&mut self, cmd: &Command) -> Option<Result<Rendered, String>> {
        let r = self.request.as_ref().filter(|r| r.cmd == *cmd)?;
        let result = match r.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(tr("计算线程已退出").into()),
        };
        self.request = None;
        Some(result)
    }

    pub(crate) fn preview_ready(&self) -> bool {
        self.shown.as_ref() == Some(&self.command())
    }

    pub(crate) fn preview_pending(&self) -> bool {
        self.request.is_some()
    }
}

fn render_filter(
    source: &EffectSource,
    cache: &PreviewCache,
    layer: LayerId,
    cmd: Command,
    valid: &std::sync::Weak<()>,
    ctx: &egui::Context,
) -> Result<Option<Rendered>, String> {
    if valid.strong_count() == 0 {
        return Ok(None);
    }
    let effect = source.compute(cmd).map_err(|e| e.to_string())?;
    if valid.strong_count() == 0 {
        return Ok(None);
    }
    let doc = source.document();
    let old = &doc.raster(layer).map_err(|e| e.to_string())?.tiles;
    let next = effect.tiles();
    let changed = old
        .keys()
        .chain(next.keys())
        .copied()
        .filter(|k| old.get(k) != next.get(k));
    let mut preview = Preview::from_tiles(layer, next, changed.collect());
    preview.touched = doc.composite_damage(layer, preview.touched.iter().copied());
    let keys: Vec<_> = preview
        .touched
        .iter()
        .copied()
        .filter(|&k| {
            let (w, h) = doc.tile_extent(k);
            w > 0 && h > 0
        })
        .collect();
    let cache = cache.get_or_init(|| doc.stroke_cache(layer)).as_ref();
    let pixels = doc.render_tiles_premul8(&keys, Some(&preview.as_stroke_preview()), cache);
    if valid.strong_count() == 0 {
        return Ok(None);
    }
    let mut textures = TileTextures::default();
    textures.upload_pixels(ctx, doc, keys, pixels);
    Ok(Some(Rendered {
        effect,
        preview,
        textures,
    }))
}

#[cfg(test)]
mod tests {
    use super::BlurScale;

    #[test]
    fn blur_scales_snap_to_their_own_tick_ranges() {
        for (scale, maximum) in BlurScale::ALL.into_iter().zip([40.0, 200.0, 1000.0]) {
            assert_eq!(scale.radius(0.0), scale.step);
            assert_eq!(scale.radius(1.0), maximum);
            assert_eq!(scale.snap(0.0), scale.step);
            assert_eq!(scale.snap(1500.0), maximum);
            for i in 1..=scale.ticks as usize {
                let radius = i as f32 * scale.step;
                assert_eq!(scale.radius(scale.fraction(radius)), radius);
            }
        }
    }
}
