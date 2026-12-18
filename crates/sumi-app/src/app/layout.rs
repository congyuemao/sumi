//! Placement of the main window panels, bars and canvas.
//!
//! Two panel groups — navigator + layers, colour + tools — sit left of the
//! canvas (navigator + layers outermost) or right of it (mirrored: colour +
//! tools next to the canvas). Between navigator + layers and its neighbour
//! is a draggable splitter; colour + tools has its narrow scroll bar on the
//! canvas side. The quick bar and view tabs only span the canvas column;
//! the status bar spans the window. Tab (显示所有的操作面板) hides panels,
//! quick bar, view tabs and status bar.
//!
//! At 100% scale, margins are 3 px. The splitter is 7 px wide with a
//! 1-px centre line. The scroll strip is 15 px plus 3 px on each side.

use crate::i18n::{tr, trf};
use eframe::egui::{self, Rect, Ui, pos2};

use super::App;
use crate::layers;
use crate::panels;
use crate::ui::paint::{self, r};
use crate::ui::theme::{self as t, Metrics};
use crate::ui::widgets;

/// Which panel has the keyboard focus (drawn with SAI's orange frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Canvas,
    Navigator,
    Layers,
    Other,
}

/// Below this client width the panels go under the canvas (sumi's own
/// layout for portrait screens; SAI has none).
pub const NARROW_WIDTH: f32 = 900.0;

impl App {
    /// Pin egui to physical pixels and pick the metrics for the interface
    /// scale.
    pub fn update_scale(&mut self, ctx: &egui::Context) {
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let want = 1.0 / native;
        if (ctx.zoom_factor() - want).abs() > 1e-4 {
            ctx.set_zoom_factor(want);
        }
        if std::env::var_os("SUMI_DEBUG_PPP").is_some() {
            eprintln!(
                "ppp={} native={native} zoom={} content={:?}",
                ctx.pixels_per_point(),
                ctx.zoom_factor(),
                ctx.content_rect()
            );
        }
        let scale = self.ui_cfg.scale.factor(native);
        if scale != self.metrics.scale || !self.style_set {
            self.metrics = Metrics::new(scale);
            set_egui_style(ctx, scale);
            if let Some(icons) = self.icons.as_mut() {
                // SAI's bitmaps keep their size up to 150 %; at 200 % sumi
                // doubles its pixel icons (whole pixels, still sharp)
                icons.zoom = if scale >= 2.0 { 2.0 } else { 1.0 };
            }
            self.style_set = true;
        }
    }

    /// Write the interface settings when they changed (not in the middle of
    /// a drag, so a splitter drag is written once).
    pub fn save_ui_config(&mut self, ctx: &egui::Context) {
        if self.ui_cfg == self.ui_cfg_saved || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        match self.ui_cfg.save(&self.ui_cfg_path) {
            Ok(()) => self.ui_cfg_saved = self.ui_cfg.clone(),
            Err(e) => {
                self.status = trf(
                    "⚠ 无法保存界面设置：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                );
                // do not retry every frame
                self.ui_cfg_saved = self.ui_cfg.clone();
            }
        }
    }

    /// The whole window.
    pub fn sai_frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        // a press moves the keyboard focus to the panel under it (where the
        // panels were last frame)
        if ctx.input(|i| i.pointer.any_pressed())
            && let Some(pos) = ctx.pointer_interact_pos()
        {
            self.focus = self
                .focus_hit
                .iter()
                .find(|(_, r)| r.contains(pos))
                .map_or(Focus::Other, |(f, _)| *f);
        }
        self.focus_hit.clear();
        let full = ui.max_rect();
        let client = self.window_chrome(ui, full);
        paint::fill(ui.painter(), client, t::PANEL);
        let menu_h = self.menu_bar_sai(ui, client);
        let m = self.metrics;
        let body = Rect::from_min_max(pos2(client.min.x, client.min.y + menu_h), client.max);
        let panels = self.ui_cfg.show_all_panels;
        let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let status_h =
            if (panels && self.ui_cfg.show_status_bar) || self.mcp_running() || self.mcp.paused {
                m.status_h
            } else {
                0.0
            };
        let area = Rect::from_min_max(body.min, pos2(body.max.x, body.max.y - status_h));
        if status_h > 0.0 {
            let bar = Rect::from_min_max(pos2(body.min.x, area.max.y), body.max);
            self.status_bar_sai(ui, bar, !maxed && !self.fullscreen);
        }
        if !panels {
            self.view_area(ui, area.shrink(m.pad));
            return;
        }
        if area.width() < NARROW_WIDTH {
            self.narrow_layout(ui, area);
            return;
        }

        let s = m.scale;
        let d = self.ui_cfg.detached;
        let nl_on = (self.ui_cfg.show_navigator && !d[0]) || (self.ui_cfg.show_layers && !d[1]);
        let ct_on = (self.ui_cfg.show_color && !d[2]) || (self.ui_cfg.show_tools && !d[3]);
        // SAI keeps the column width in physical pixels (250 at 100 % and
        // 150 %); at larger scales that no longer fits the navigator's text,
        // so the column is at least 168 px per 100 %, and wide enough for
        // the navigator's and layer box's labels in the current language
        let nl_min = (168.0 * s).max(self.nav_layer_text_width(ui.ctx())).round();
        let nl_w = self
            .ui_cfg
            .nav_layer_width
            .max(nl_min)
            .clamp(120.0, (area.width() * 0.4).max(120.0))
            .round();
        let ct_w = (201.0 * s).round();
        let pad = m.pad;
        let split = 2.0 * pad + 1.0;
        let strip = 2.0 * pad + m.scroll_w;
        let mut left = area.min.x + pad;
        let mut right = area.max.x - pad;
        let mut nl_rect = None;
        let mut ct_rect = None;
        let mut splitter_x = None;
        let mut strip_rect = None;
        // left side, outermost first
        if nl_on && !self.ui_cfg.nav_layer_right {
            nl_rect = Some(r(left, area.min.y, nl_w, area.height()));
            left += nl_w;
            splitter_x = Some((left + pad, false));
            left += split;
        }
        if ct_on && !self.ui_cfg.color_tool_right {
            ct_rect = Some(r(left, area.min.y, ct_w, area.height()));
            left += ct_w;
            strip_rect = Some(r(
                left + pad,
                area.min.y + pad,
                m.scroll_w,
                area.height() - pad,
            ));
            left += strip;
        }
        // right side, outermost first
        if nl_on && self.ui_cfg.nav_layer_right {
            right -= nl_w;
            nl_rect = Some(r(right, area.min.y, nl_w, area.height()));
            right -= split;
            splitter_x = Some((right + pad, true));
        }
        if ct_on && self.ui_cfg.color_tool_right {
            right -= ct_w;
            ct_rect = Some(r(right, area.min.y, ct_w, area.height()));
            right -= strip;
            strip_rect = Some(r(
                right + pad,
                area.min.y + pad,
                m.scroll_w,
                area.height() - pad,
            ));
        }
        if let Some((x, on_right)) = splitter_x {
            let line = r(x, area.min.y, 1.0, area.height());
            let d = widgets::splitter(ui, line, egui::Id::unique("sumi-split-nl"), true, &m);
            if d != 0.0 {
                let d = if on_right { -d } else { d };
                self.ui_cfg.nav_layer_width = (self.ui_cfg.nav_layer_width + d).max(120.0);
            }
        }

        if let Some(rect) = nl_rect {
            self.nav_layer_group(ui, rect);
        }
        if let Some(rect) = ct_rect {
            self.middle_column(ui, rect, strip_rect);
        }
        let column = Rect::from_min_max(pos2(left, area.min.y), pos2(right, area.max.y));
        self.canvas_column(ui, column);
    }

    /// Colour panel over tool panel, scrolled together by the narrow
    /// scroll bar beside them (as in SAI).
    fn middle_column(&mut self, ui: &mut Ui, rect: Rect, strip: Option<Rect>) {
        let off = self.tool_ui.col_scroll;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("sumi-mid"));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let top = rect.min.y - off;
        let mut y = top;
        let d = self.ui_cfg.detached;
        if self.ui_cfg.show_color && !d[2] {
            y = self.color_panel(&mut child, rect.min.x, y, rect.width());
        }
        if self.ui_cfg.show_tools && !d[3] {
            y = self.tool_panel_sai(&mut child, rect.min.x, y, rect.width(), rect.max.y - off);
        }
        let content = y - top;
        self.tool_ui.col_content = content;
        if let Some(sr) = strip {
            match widgets::scroll_bar(
                ui,
                sr,
                egui::Id::unique("sumi-mid-scroll"),
                true,
                content,
                rect.height(),
                off,
            ) {
                Some(v) => self.tool_ui.col_scroll = v,
                None if content <= rect.height() => self.tool_ui.col_scroll = 0.0,
                None => {}
            }
        }
    }

    /// Quick bar, canvas frame and view tabs.
    fn canvas_column(&mut self, ui: &mut Ui, col: Rect) {
        let m = self.metrics;
        let mut top = col.min.y;
        if self.ui_cfg.show_quick_bar {
            let bar = r(col.min.x, top, col.width(), m.quick_h);
            self.quick_bar(ui, bar);
            top += m.quick_h;
        } else {
            top += m.pad;
        }
        let mut bottom = col.max.y;
        if self.ui_cfg.show_view_tabs {
            bottom -= m.tabbar_h;
            let bar = Rect::from_min_max(pos2(col.min.x, bottom), col.max);
            self.view_tabs(ui, bar);
        } else {
            bottom -= m.pad;
        }
        let frame = Rect::from_min_max(pos2(col.min.x, top), pos2(col.max.x, bottom));
        self.view_area(ui, frame);
    }

    fn view_area(&mut self, ui: &mut Ui, frame: Rect) {
        if self.views_maximized {
            self.extra_regions.clear();
            self.canvas_frame(ui, frame);
        } else {
            self.restored_views(ui, frame);
        }
    }

    /// Navigator over the layer panel, with the splitter between them.
    /// The narrowest navigator + layers column whose fixed labels fit in
    /// the current language: each labelled row needs its label, a letter's
    /// gap and a usable control (SAI's widths are measured for Chinese).
    fn nav_layer_text_width(&self, ctx: &egui::Context) -> f32 {
        let m = self.metrics;
        let s = m.scale;
        let w = |text: &str| paint::text_width(ctx, text, m.font);
        let widest = |texts: &[&str]| texts.iter().map(|t| w(t)).fold(0.0, f32::max);
        let letter = w("n");
        let control = 90.0 * s;
        // navigator: label and value on a slider, then three buttons
        let nav = 4.0 * s
            + widest(&[tr("缩放比例"), tr("显示角度")])
            + letter
            + w("100.0%")
            + 7.0 * s
            + 3.0 * m.panel_btn
            + 4.0
            + 4.0 * s;
        // layer box: a label column (at most half the box) and its controls
        let label = widest(&[tr("混合模式"), tr("不透明度"), tr("锁定")]) + 9.0 * s;
        let props = 6.0 * s + label + label.max(control);
        let effect_label = widest(&[
            tr("纸张质感"),
            tr("强度"),
            tr("比例"),
            crate::i18n::trc("layer_effects", "特殊效果"),
            tr("宽度"),
            tr("阈值"),
        ]) + 6.0 * s;
        let effects = 10.0 * s + effect_label + effect_label.max(control);
        // check boxes on their own rows, the section title
        let checks = 6.0 * s
            + 15.0 * s
            + 4.0 * s
            + widest(&[tr("创建剪贴蒙版"), tr("指定为选区样本"), tr("应用到钢笔线")]);
        let header = 15.0 * s + w(tr("特殊效果"));
        [nav, props, effects, checks, header]
            .into_iter()
            .fold(0.0, f32::max)
            .ceil()
    }

    fn nav_layer_group(&mut self, ui: &mut Ui, rect: Rect) {
        // text cut at the column's edge ("…"), never drawn into the next one
        let outer_clip = ui.clip_rect();
        ui.set_clip_rect(rect.intersect(outer_clip));
        self.nav_layer_contents(ui, rect);
        ui.set_clip_rect(outer_clip);
    }

    fn nav_layer_contents(&mut self, ui: &mut Ui, rect: Rect) {
        let m = self.metrics;
        let mut y = rect.min.y;
        let d = self.ui_cfg.detached;
        let (nav, lay) = (
            self.ui_cfg.show_navigator && !d[0],
            self.ui_cfg.show_layers && !d[1],
        );
        if nav {
            // keep room for the layer box's fixed rows (more with its
            // effects section open)
            let keep = if self.doc.layer_ui.effects_open {
                420.0
            } else {
                240.0
            };
            let max_h = (rect.height() - keep * m.scale).max(60.0);
            let nav_h = self.ui_cfg.navigator_height.clamp(60.0, max_h).round();
            let bottom = self.navigator(ui, rect.min.x, y + m.pad, rect.width(), nav_h);
            y = bottom + (10.0 * m.scale).round();
            if lay {
                let line = r(rect.min.x, y, rect.width(), 1.0);
                let d = widgets::splitter(ui, line, egui::Id::unique("sumi-split-nav"), false, &m);
                if d != 0.0 {
                    self.ui_cfg.navigator_height = (nav_h + d).clamp(60.0, max_h);
                }
                y += 2.0;
            }
        }
        if lay {
            let lr = Rect::from_min_max(pos2(rect.min.x, y), rect.max);
            layers::layer_panel(self, ui, lr);
        }
    }

    /// A panel drawn with egui's own widgets (until it gets SAI's look),
    /// scrolled inside `rect`.
    fn child_panel(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        id: &str,
        f: impl FnOnce(&mut App, &mut Ui),
    ) {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(id));
        child.set_clip_rect(rect);
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink(false)
            .show(&mut child, |ui| f(self, ui));
    }

    /// Narrow windows: the canvas column on top, tools and layers side by
    /// side under it.
    fn narrow_layout(&mut self, ui: &mut Ui, area: Rect) {
        let dock_h = (area.height() * 0.4).round();
        let top = Rect::from_min_max(
            area.min + egui::vec2(3.0, 0.0),
            pos2(area.max.x - 3.0, area.max.y - dock_h),
        );
        self.canvas_column(ui, top);
        let dock = Rect::from_min_max(
            pos2(area.min.x + 3.0, area.max.y - dock_h + 3.0),
            pos2(area.max.x - 3.0, area.max.y),
        );
        let half = (dock.width() / 2.0).floor();
        let (a, b) = (
            r(dock.min.x, dock.min.y, half - 3.0, dock.height()),
            r(
                dock.min.x + half + 3.0,
                dock.min.y,
                dock.width() - half - 3.0,
                dock.height(),
            ),
        );
        self.child_panel(ui, a, "dock-tools", panels::tool_panel);
        // clipped to its half, as in the wide layout: never over the status bar
        let outer_clip = ui.clip_rect();
        ui.set_clip_rect(b.intersect(outer_clip));
        layers::layer_panel(self, ui, b);
        ui.set_clip_rect(outer_clip);
    }
}

/// egui's own widgets (still used inside the panels) in a light theme on
/// SAI's panel colour, sized for the interface scale.
fn set_egui_style(ctx: &egui::Context, scale: f32) {
    ctx.set_theme(egui::ThemePreference::Light);
    let mut style = egui::Style {
        visuals: egui::Visuals::light(),
        ..Default::default()
    };
    style.visuals.panel_fill = t::PANEL;
    style.visuals.window_fill = t::PANEL;
    style.visuals.extreme_bg_color = egui::Color32::WHITE;
    // text selection in text boxes: grey, as in SAI
    style.visuals.selection.bg_fill = egui::Color32::from_gray(0xd0);
    style.visuals.selection.stroke = egui::Stroke::new(1.0, egui::Color32::BLACK);
    style.visuals.text_cursor.stroke = egui::Stroke::new(1.0, egui::Color32::BLACK);
    for (text_style, font) in style.text_styles.iter_mut() {
        let base = match text_style {
            egui::TextStyle::Small => 10.0,
            egui::TextStyle::Heading => 16.0,
            _ => 12.0,
        };
        font.size = (base * scale).round();
    }
    let sp = &mut style.spacing;
    sp.item_spacing *= scale;
    sp.button_padding *= scale;
    sp.interact_size *= scale;
    sp.slider_width *= scale;
    sp.combo_width *= scale;
    sp.icon_width *= scale;
    sp.icon_width_inner *= scale;
    sp.icon_spacing *= scale;
    sp.indent *= scale;
    sp.window_margin = egui::Margin::same((6.0 * scale) as i8);
    ctx.set_global_style(style);
}
