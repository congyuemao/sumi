//! 分离操作面板: a panel taken out of its column into a window of its own,
//! as in SAI 2 — a dark 24-px title bar with the panel's name (no buttons),
//! a 4-px frame, the panel inside. It can be dragged anywhere (also outside
//! the main window and onto another screen); it does not dock when dragged
//! back, only through the 窗口 menu, as in SAI. The windows are owned by the
//! main window so they stay above it.

use eframe::egui::{
    self, CursorIcon, Id, Rect, ResizeDirection, Sense, ViewportBuilder, ViewportCommand,
    ViewportId, pos2, vec2,
};

use super::App;
use crate::i18n::tr;
use crate::layers;
use crate::ui::paint::{self, r};
use crate::ui::theme as t;

pub(crate) const TOOL_OPTIONS: usize = 4;

#[derive(Default)]
pub struct Floating {
    /// Where each window was opened (kept so the builder does not fight
    /// the user's moves).
    opened: [Option<Rect>; 5],
    pub tool_options: bool,
    options_rect: Option<Rect>,
    /// The level last set on each window: on top while sumi is in front.
    on_top: [Option<bool>; 5],
    /// Some sumi window had the focus last frame.
    focused: [bool; 6],
}

impl Floating {
    pub(super) fn place_tool_options(&mut self, button: egui::Pos2, scale: f32) {
        // On first use, place the window immediately above its toggle, as in SAI 2.
        let size = vec2(200.0, 198.0) * scale;
        self.options_rect
            .get_or_insert_with(|| Rect::from_min_size(button - vec2(0.0, size.y + 1.0), size));
    }
}

fn title(i: usize) -> &'static str {
    match i {
        0 => tr("导航器"),
        1 => tr("图层"),
        2 => tr("色"),
        3 => tr("工具"),
        TOOL_OPTIONS => tr("工具首选项"),
        _ => unreachable!(),
    }
}

impl App {
    pub(crate) fn tool_options_pressed(&self) -> bool {
        self.floating.tool_options && self.brush_options_enabled()
    }

    fn panel_shown(&self, i: usize) -> bool {
        let c = &self.ui_cfg;
        [c.show_navigator, c.show_layers, c.show_color, c.show_tools][i]
    }

    /// The default window for panel `i`, next to the main window's left
    /// edge.
    fn default_float_rect(&self, i: usize, main: Rect) -> Rect {
        let m = self.metrics;
        let s = m.scale;
        let chrome = vec2(
            2.0 * m.border + 2.0 * m.pad,
            m.title_h + m.border + 2.0 * m.pad,
        );
        let content = match i {
            0 => vec2(
                self.ui_cfg.nav_layer_width,
                self.ui_cfg.navigator_height + 60.0 * s,
            ),
            1 => vec2(self.ui_cfg.nav_layer_width, 560.0 * s),
            2 => vec2(201.0 * s, 260.0 * s),
            _ => vec2(201.0 * s, 720.0 * s),
        };
        let offset = vec2(40.0 + 30.0 * i as f32, 80.0 + 30.0 * i as f32);
        Rect::from_min_size(main.min + offset, content + chrome)
    }

    /// Show the detached panels' windows (call every frame).
    pub fn floating_panels(&mut self, ctx: &egui::Context) {
        let main = ctx
            .input(|i| i.viewport().outer_rect)
            .unwrap_or(Rect::from_min_size(pos2(100.0, 100.0), vec2(1200.0, 800.0)));
        for i in 0..=TOOL_OPTIONS {
            let shown = if i == TOOL_OPTIONS {
                self.floating.tool_options && self.brush_options_enabled()
            } else {
                self.ui_cfg.detached[i] && self.panel_shown(i)
            };
            if !shown || (!self.ui_cfg.show_all_panels && !self.ui_cfg.keep_floating_panels) {
                self.floating.opened[i] = None;
                self.floating.focused[i + 1] = false;
                self.floating.on_top[i] = None;
                continue;
            }
            let rect = match self.floating.opened[i] {
                Some(r) => r,
                None => {
                    let [x, y, w, h] = if i == TOOL_OPTIONS {
                        let rect = self.floating.options_rect.unwrap_or_else(|| {
                            Rect::from_min_size(
                                main.center(),
                                vec2(200.0, 198.0) * self.metrics.scale,
                            )
                        });
                        [rect.left(), rect.top(), rect.width(), rect.height()]
                    } else {
                        self.ui_cfg.float_rects[i]
                    };
                    let r = if w > 0.0 && h > 0.0 {
                        Rect::from_min_size(pos2(x, y), vec2(w, h))
                    } else {
                        self.default_float_rect(i, main)
                    };
                    self.floating.opened[i] = Some(r);
                    r
                }
            };
            let mut builder = ViewportBuilder::default()
                .with_title(title(i))
                .with_decorations(false)
                .with_taskbar(false)
                .with_resizable(true)
                .with_position(rect.min)
                .with_inner_size(rect.size());
            if i == 0 {
                let max = vec2(
                    self.ui_cfg.navigator_max_width.clamp(512.0, 4096.0),
                    self.ui_cfg.navigator_max_height.clamp(512.0, 4096.0),
                ) * self.metrics.scale;
                builder = builder
                    .with_max_inner_size(max)
                    .with_inner_size(rect.size().min(max));
            }
            let id = ViewportId::from_hash_of(("sumi-float", i));
            let redock =
                ctx.show_viewport_immediate(id, builder, |ui, _class| self.float_window(ui, i));
            if redock && i == TOOL_OPTIONS {
                self.floating.tool_options = false;
            } else if redock {
                self.ui_cfg.detached[i] = false;
            }
        }
        // The floating windows stay above the main window while sumi is in
        // front (egui has no owner windows; setting one through Win32
        // hangs its multi-window loop), and drop to normal when another
        // program is.
        self.floating.focused[0] = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        let front = self.floating.focused.iter().any(|f| *f);
        let level = if front {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        for i in 0..=TOOL_OPTIONS {
            if self.floating.opened[i].is_some() && self.floating.on_top[i] != Some(front) {
                self.floating.on_top[i] = Some(front);
                ctx.send_viewport_cmd_to(
                    ViewportId::from_hash_of(("sumi-float", i)),
                    ViewportCommand::WindowLevel(level),
                );
            }
        }
    }

    // SAI 2 groups these controls in its class-1 “other” panel. Sumi applies
    // each setting to the active brush, including custom and selection tools.
    fn tool_option_controls(&mut self, ui: &mut egui::Ui, area: Rect) {
        use crate::ui::widgets;
        let m = self.metrics;
        let s = m.scale;
        let mut y = area.top();
        let b = self.brush_mut();
        for (label, id, value) in [
            (tr("锐化"), "pref-sharp", &mut b.sharpness),
            (tr("浓度增幅"), "pref-amp", &mut b.amplify),
        ] {
            paint::text_at(
                ui.painter(),
                area.left(),
                y + 8.0 * s,
                label,
                m.font,
                t::TEXT,
            );
            let bar = r(
                area.left() + 58.0 * s,
                y,
                (area.width() - 58.0 * s).max(1.0),
                16.0 * s,
            );
            if let Some(f) = widgets::value_bar(
                ui,
                bar,
                Id::unique(id),
                *value,
                &format!("{:.0}%", *value * 100.0),
                true,
                &m,
            ) {
                *value = (f * 100.0).round() / 100.0;
            }
            y += 18.0 * s;
        }
        let (resp, _) = widgets::check_box(
            ui,
            pos2(area.left(), y),
            tr("禁用笔压浓度辅助"),
            b.ver1_density,
            true,
            Id::unique("pref-density-assist"),
            &m,
        );
        if resp
            .on_hover_text(tr("禁用根据笔压调节浓度的辅助功能"))
            .clicked()
        {
            b.ver1_density = !b.ver1_density;
        }
        y += 19.0 * s;
        if widgets::check_box(
            ui,
            pos2(area.left(), y),
            tr("降低扁平画笔的波纹"),
            b.details.flatten,
            !b.tool.binary(),
            Id::unique("pref-flatten"),
            &m,
        )
        .0
        .clicked()
        {
            b.details.flatten = !b.details.flatten;
        }
        y += 22.0 * s;
        paint::text_at(
            ui.painter(),
            area.left(),
            y + 6.0 * s,
            tr("笔压感应"),
            m.font,
            t::TEXT,
        );
        y += 16.0 * s;
        let mixing = b.tool.mixes();
        let blur = b.tool == sumi_core::ToolKind::Blur;
        let d = &mut *b.details;
        for (label, sensitivity, visible) in [
            (tr("画笔大小"), &mut d.size_sensitivity, true),
            (tr("画笔浓度"), &mut d.density_sensitivity, true),
            (tr("混色"), &mut d.blend_sensitivity, mixing),
            (tr("模糊宽度"), &mut d.blur_sensitivity, blur),
        ] {
            if !visible {
                continue;
            }
            paint::text_at(
                ui.painter(),
                area.left(),
                y + 7.0 * s,
                label,
                m.font,
                t::TEXT,
            );
            if let Some(f) = widgets::value_bar(
                ui,
                r(
                    area.left() + 58.0 * s,
                    y,
                    (area.width() - 58.0 * s).max(1.0),
                    14.0 * s,
                ),
                Id::unique(("pref-pressure", label)),
                f32::from(*sensitivity) / 200.0,
                &sensitivity.to_string(),
                true,
                &m,
            ) {
                *sensitivity = (f * 200.0).round() as u16;
            }
            y += 16.0 * s;
        }
    }

    /// One floating window; returns true when it was closed (Alt+F4),
    /// which docks the panel again.
    fn float_window(&mut self, ui: &mut egui::Ui, i: usize) -> bool {
        let ctx = ui.ctx().clone();
        if self.modal_open() {
            // This native viewport has its own input state. Panel drags, scrolling
            // and context menus also read it directly, outside widget responses.
            ctx.input_mut(|input| {
                input.pointer = Default::default();
                input.events.clear();
                input.keys_down.clear();
                input.modifiers = egui::Modifiers::NONE;
                input.smooth_scroll_delta = egui::Vec2::ZERO;
            });
            ui.disable();
        }
        if self.mcp_running()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.stop_mcp();
        }
        let m = self.metrics;
        let full = ui.max_rect();
        let p = ui.painter().clone();
        paint::fill(&p, full, t::FRAME);
        let bar = r(full.min.x, full.min.y, full.width(), m.title_h);
        let th = p
            .layout_no_wrap("国".into(), paint::font(m.font), t::TITLE_TEXT) // i18n: keep
            .size()
            .y;
        paint::bold_text(
            &p,
            pos2(
                full.min.x + (6.0 * m.scale).round(),
                (bar.center().y - th / 2.0).round(),
            ),
            title(i),
            m.font,
            t::TITLE_TEXT,
        );
        let b = m.border;
        let content = Rect::from_min_max(
            pos2(full.min.x + b, bar.max.y),
            pos2(full.max.x - b, full.max.y - b),
        );
        paint::fill(&p, content, t::PANEL);

        // moving and resizing
        let mut resizing = false;
        if let Some(pos) = ctx.pointer_hover_pos() {
            let g = 6.0;
            let (rt, bt, lf) = (
                pos.x > full.max.x - g,
                pos.y > full.max.y - g,
                pos.x < full.min.x + g,
            );
            let dir = match (lf, rt, bt) {
                (_, true, true) => Some(ResizeDirection::SouthEast),
                (true, _, true) => Some(ResizeDirection::SouthWest),
                (_, true, false) => Some(ResizeDirection::East),
                (true, _, false) => Some(ResizeDirection::West),
                (_, _, true) => Some(ResizeDirection::South),
                _ => None,
            };
            if let Some(d) = dir
                && full.contains(pos)
            {
                resizing = true;
                ctx.set_cursor_icon(match d {
                    ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
                    ResizeDirection::South => CursorIcon::ResizeVertical,
                    ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
                    _ => CursorIcon::ResizeNwSe,
                });
                if ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
                }
            }
        }
        let drag = ui.interact(
            bar,
            Id::unique(("sumi-float-bar", i)),
            Sense::click_and_drag(),
        );
        if drag.drag_started() && !resizing {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        // the panel
        let inner = content.shrink(m.pad);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .id_salt(("sumi-float-ui", i)),
        );
        child.set_clip_rect(inner);
        match i {
            0 => {
                let rows = (60.0 * m.scale).round();
                let nav_h = (inner.height() - rows).max(40.0);
                self.navigator(&mut child, inner.min.x, inner.min.y, inner.width(), nav_h);
            }
            TOOL_OPTIONS => {
                if self.mcp_running() {
                    child.disable();
                }
                self.tool_option_controls(&mut child, inner);
            }
            1 => layers::layer_panel(self, &mut child, inner),
            2 => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        let top = ui.cursor().min;
                        let bottom = self.color_panel(ui, top.x, top.y, ui.available_width());
                        ui.set_min_height(bottom - top.y);
                    });
            }
            _ => {
                self.tool_panel_sai(
                    &mut child,
                    inner.min.x,
                    inner.min.y - (6.0 * m.scale).round(),
                    inner.width(),
                    inner.max.y,
                );
            }
        }

        self.floating.focused[i + 1] = ctx.input(|inp| inp.viewport().focused.unwrap_or(false));
        // remember where the window is (physical pixels, as SAI keeps it)
        if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
            let v = [outer.min.x, outer.min.y, outer.width(), outer.height()];
            if i == TOOL_OPTIONS {
                self.floating.options_rect = Some(outer);
            } else if self.ui_cfg.float_rects[i] != v {
                self.ui_cfg.float_rects[i] = v;
            }
        }
        ctx.input(|i| i.viewport().close_requested())
    }
}
