//! Window frame, title and menu bars, quick bar, canvas scroll bars,
//! view tabs and status bar.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, CursorIcon, Id, Rect, ResizeDirection, Sense, Ui, ViewportCommand, pos2, vec2,
};

use super::App;
use super::menus::ZOOM_STEPS;
use crate::i18n::{tr, trf};
use crate::ui::icons::Icon;
use crate::ui::paint::{self, px, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem, Glyph};
use sumi_core::stabilizer::Level;

/// The SAI angle list of the quick bar.
const ANGLES: [f32; 9] = [-180.0, -135.0, -90.0, -45.0, 0.0, 45.0, 90.0, 135.0, 180.0];

fn first_visible_tab(first: usize, count: usize, visible: usize, reveal: Option<usize>) -> usize {
    let first = first.min(count.saturating_sub(visible));
    match reveal {
        Some(index) => first.clamp((index + 1).saturating_sub(visible), index),
        None => first,
    }
}

impl App {
    /// Frame and title bar; returns the client rectangle.
    pub fn window_chrome(&mut self, ui: &mut Ui, full: Rect) -> Rect {
        if self.fullscreen {
            return full;
        }
        let ctx = ui.ctx().clone();
        let m = self.metrics;
        let (maxed, focused) = ctx.input(|i| {
            (
                i.viewport().maximized.unwrap_or(false),
                i.viewport().focused.unwrap_or(true),
            )
        });
        let b = if maxed { 0.0 } else { m.border };
        // on Windows the window's first pixel row is a strip Windows draws
        // (coloured like the frame, see ui::dwm) and the client area hangs
        // 1 px below the window: lay out as if the window started 1 px
        // higher, so everything lands where SAI has it
        let strip = if crate::ui::dwm::TOP_STRIP && !maxed {
            1.0
        } else {
            0.0
        };
        let full = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - strip));
        let frame = if focused { t::FRAME } else { t::FRAME_INACTIVE };
        let p = ui.painter().clone();
        paint::fill(&p, full, frame);
        let client = Rect::from_min_max(
            pos2(full.min.x + b, full.min.y + m.title_h - strip),
            pos2(full.max.x - b, full.max.y - b),
        );

        // resizing at the edges (not when maximized)
        let mut resizing = false;
        if !maxed && let Some(pos) = ctx.pointer_hover_pos() {
            let grab = b.max(6.0);
            let (l, rgt) = (pos.x < full.min.x + grab, pos.x > full.max.x - grab);
            let (top, bot) = (
                pos.y < full.min.y + grab.min(4.0),
                pos.y > full.max.y - grab,
            );
            let corner = 16.0;
            let (l2, r2) = (pos.x < full.min.x + corner, pos.x > full.max.x - corner);
            let (t2, b2) = (pos.y < full.min.y + corner, pos.y > full.max.y - corner);
            let dir = if (top && l2) || (l && t2) {
                Some(ResizeDirection::NorthWest)
            } else if (top && r2) || (rgt && t2) {
                Some(ResizeDirection::NorthEast)
            } else if (bot && l2) || (l && b2) {
                Some(ResizeDirection::SouthWest)
            } else if (bot && r2) || (rgt && b2) {
                Some(ResizeDirection::SouthEast)
            } else if l {
                Some(ResizeDirection::West)
            } else if rgt {
                Some(ResizeDirection::East)
            } else if top {
                Some(ResizeDirection::North)
            } else if bot {
                Some(ResizeDirection::South)
            } else {
                None
            };
            if let Some(d) = dir
                && full.contains(pos)
            {
                resizing = true;
                ctx.set_cursor_icon(match d {
                    ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
                    ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
                    ResizeDirection::NorthWest | ResizeDirection::SouthEast => {
                        CursorIcon::ResizeNwSe
                    }
                    ResizeDirection::NorthEast | ResizeDirection::SouthWest => {
                        CursorIcon::ResizeNeSw
                    }
                });
                if ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
                }
            }
        }

        // title bar: icon, bold title, three buttons (16×16, 3 apart, the
        // last 2 px in from the frame)
        let bar = r(full.min.x, full.min.y - strip, full.width(), m.title_h);
        let icon_y = (bar.min.y + (m.title_h - 16.0) / 2.0).round();
        if let Some(icons) = &self.icons {
            icons.draw(
                &p,
                Icon::App,
                pos2(bar.min.x + (5.0 * m.scale).round(), icon_y),
                Color32::WHITE,
            );
        }
        let title = self.title_text();
        let th = p
            .layout_no_wrap("国".into(), paint::font(m.font), t::TITLE_TEXT) // i18n: keep
            .size()
            .y;
        let ty = (bar.center().y - th / 2.0).round();
        let btn = m.caption_btn;
        let gap = m.caption_gap;
        let close_x = full.max.x - b - 2.0 * m.scale.round() - btn;
        let btn_y = (bar.min.y + (m.title_h - btn) / 2.0).round();
        let buttons = [
            (close_x - 2.0 * (btn + gap), 0u8),
            (close_x - (btn + gap), 1),
            (close_x, 2),
        ];
        let clip = p.with_clip_rect(Rect::from_min_max(
            bar.min,
            pos2(buttons[0].0 - 4.0, bar.max.y),
        ));
        paint::bold_text(
            &clip,
            pos2(bar.min.x + (26.0 * m.scale).round(), ty),
            &title,
            m.font,
            t::TITLE_TEXT,
        );
        for (x, kind) in buttons {
            let rect = r(x, btn_y, btn, btn);
            let resp = ui.interact(rect, Id::unique(("sumi-caption", kind)), Sense::click());
            let fill = match (kind, focused) {
                (2, true) => t::CAPTION_CLOSE,
                (_, true) => t::CAPTION_BTN,
                _ => t::CAPTION_BTN_INACTIVE,
            };
            let fill = if resp.hovered() {
                fill.gamma_multiply(1.15)
            } else {
                fill
            };
            paint::fill(&p, rect, fill);
            let gc = if focused {
                Color32::WHITE
            } else {
                Color32::from_gray(0xe0)
            };
            caption_glyph(&p, rect, kind, maxed, gc);
            if resp.clicked() {
                match kind {
                    0 => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                    1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed)),
                    _ => ctx.send_viewport_cmd(ViewportCommand::Close),
                }
            }
        }
        // dragging the bar moves the window; a double click maximizes
        let drag_area = Rect::from_min_max(bar.min, pos2(buttons[0].0 - 1.0, bar.max.y));
        let resp = ui.interact(
            drag_area,
            Id::unique("sumi-title-drag"),
            Sense::click_and_drag(),
        );
        if !resizing {
            if resp.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed));
            } else if resp.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }
        client
    }

    /// `sumi 0.1.0 - 文件名 (*)`, as SAI writes its title.
    fn title_text(&self) -> String {
        let star = if self.modified() { " (*)" } else { "" };
        format!(
            "sumi {} - {}{star}",
            env!("CARGO_PKG_VERSION"),
            self.doc_name()
        )
    }

    /// The menu bar and the 1-px line below it; returns its height with the
    /// line.
    pub fn menu_bar_sai(&mut self, ui: &mut Ui, client: Rect) -> f32 {
        let ctx = ui.ctx().clone();
        let m = self.metrics;
        let bar = r(client.min.x, client.min.y, client.width(), m.menubar_h);
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        // Even a title press only opens the popup for the next pass. Build
        // fresh actions once open, after shortcuts may have edited the document.
        let menus = super::frame::bar_menus(&ctx, self.menu.is_open(), || self.menus());
        let chosen = crate::ui::menu::bar(ui, bar, &menus, &mut self.menu, &m, focused);
        drop(menus);
        if self.menu.is_open() {
            self.finish_text(true);
        }
        px(
            ui.painter(),
            client.min.x,
            bar.max.y,
            client.width(),
            1.0,
            t::SEPARATOR,
        );
        // SAI's buttons of the maximized view at the right end of the menu
        // bar (MDI): hide it, restore the views to windows, close it.
        // Restored views carry their own (`restored_views`).
        if self.views_maximized {
            let s = m.caption_btn;
            let y = (bar.min.y + (bar.height() - s) / 2.0).round();
            let x2 = client.max.x - 3.0 - s;
            let mut pressed = None;
            for (i, x) in [x2 - 2.0 * (s + 3.0), x2 - (s + 3.0), x2]
                .into_iter()
                .enumerate()
            {
                let rect = r(x, y, s, s);
                let p = ui.painter();
                paint::fill(p, rect, t::CAPTION_BTN);
                caption_glyph(p, rect, [0, 3, 2][i], false, Color32::WHITE);
                if ui
                    .interact(rect, Id::unique(("view-mdi", i)), Sense::click())
                    .clicked()
                {
                    pressed = Some(i);
                }
            }
            match pressed {
                Some(0) => self.hide_view(self.active),
                Some(1) => self.restore_views(),
                Some(_) => self.request_close_doc(self.active),
                None => {}
            }
        }
        if let Some(act) = chosen {
            self.run_act(act, &ctx);
        }
        m.menubar_h + 1.0
    }

    /// The quick bar (only over the canvas column).
    pub fn quick_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let m = self.metrics;
        paint::fill(ui.painter(), bar, t::PANEL);
        let Some(icons) = self.icons.take() else {
            return;
        };
        let y = (bar.min.y + (bar.height() - m.ctrl_h) / 2.0).round();
        let h = m.ctrl_h;
        let (in_group, between) = (2.0, (8.0 * m.scale).round());
        let mut x = bar.min.x;
        let id = |n: &str| Id::unique(("sumi-quick", n.to_owned()));
        let has_sel = self.has_selection() && !self.mcp_running();
        let area = self.canvas_area;

        let b = r(x, y, m.btn_w, h);
        if widgets::dark_icon_button(
            ui,
            &icons,
            b,
            Icon::Undo,
            self.doc.editor.undo_label().is_some() || self.doc.transform.is_some(),
            id("undo"),
        )
        .clicked()
        {
            self.undo();
        }
        x += m.btn_w + in_group;
        let b = r(x, y, m.btn_w, h);
        if widgets::dark_icon_button(
            ui,
            &icons,
            b,
            Icon::Redo,
            self.doc.editor.redo_label().is_some(),
            id("redo"),
        )
        .clicked()
        {
            self.redo();
        }
        x += m.btn_w + between;
        let b = r(x, y, m.btn_w, h);
        if widgets::dark_icon_button(ui, &icons, b, Icon::Deselect, has_sel, id("deselect"))
            .clicked()
        {
            self.deselect();
        }
        x += m.btn_w + in_group;
        let b = r(x, y, m.btn_w, h);
        if widgets::dark_icon_button(ui, &icons, b, Icon::Invert, has_sel, id("invert")).clicked() {
            self.invert_selection();
        }
        x += m.btn_w + (4.0 * m.scale).round();
        // 选择: show the selection edge (white box with an eye)
        let tb = r(x, y + 1.0, h, h - 2.0);
        let resp = ui.interact(tb, id("show-sel"), Sense::click());
        paint::sai_box(ui.painter(), tb, &paint::SUNKEN);
        if self.show_selection {
            icons.draw_in(ui.painter(), Icon::Eye, tb, Color32::BLACK);
        }
        if resp.clicked() {
            self.show_selection = !self.show_selection;
        }
        x += h + (3.0 * m.scale).round();
        let w = paint::text_at(ui.painter(), x, bar.center().y, tr("选择"), m.font, t::TEXT);
        x += w + between;

        // zoom: combo, −, +, reset
        let zoom = self.view.zoom;
        let zoom_text = format!("{}%", fmt_percent(zoom * 100.0));
        let mut items = vec![DropItem::Text(zoom_text.clone()), DropItem::Sep];
        items.extend(
            ZOOM_STEPS
                .iter()
                .map(|z| DropItem::Text(format!("{}%", fmt_percent(z * 100.0)))),
        );
        let sel = ZOOM_STEPS
            .iter()
            .position(|z| (z - zoom).abs() < 1e-4)
            .map(|i| i + 2);
        let cw = (65.0 * m.scale).round();
        if let Some(i) = widgets::combo(
            ui,
            r(x, y, cw, h),
            id("zoom"),
            &zoom_text,
            &items,
            sel,
            true,
            &m,
        ) && i >= 2
        {
            self.zoom_to(ZOOM_STEPS[i - 2]);
        }
        x += cw + in_group;
        let sq = m.btn_sq;
        if widgets::dark_glyph_button(ui, r(x, y, sq, h), Glyph::Minus, true, id("zoom-out"))
            .clicked()
        {
            self.zoom_step(false);
        }
        x += sq + in_group;
        if widgets::dark_glyph_button(ui, r(x, y, sq, h), Glyph::Plus, true, id("zoom-in"))
            .clicked()
        {
            self.zoom_step(true);
        }
        x += sq + in_group;
        if widgets::dark_glyph_button(ui, r(x, y, sq, h), Glyph::Square, true, id("zoom-reset"))
            .clicked()
        {
            self.zoom_to(1.0);
        }
        x += sq + between;

        // angle: combo, ccw, cw, reset
        let deg = self.view.angle.to_degrees();
        let angle_text = format!("{deg:.1}°");
        let mut items: Vec<DropItem> = Vec::new();
        for (i, a) in ANGLES.iter().enumerate() {
            if i == 4 || i == 5 {
                items.push(DropItem::Sep);
            }
            items.push(DropItem::Text(
                format!("{:03}°", *a as i32).replace("0-", "-0"),
            ));
        }
        let aw = (67.0 * m.scale).round();
        if let Some(i) = widgets::combo(
            ui,
            r(x, y, aw, h),
            id("angle"),
            &angle_text,
            &items,
            None,
            true,
            &m,
        ) {
            // map list rows (with the two separators) back to angles
            let idx = match i {
                0..=3 => i,
                5 => 4,
                _ => i - 2,
            };
            if let Some(a) = ANGLES.get(idx) {
                self.view.set_angle(area, a.to_radians());
                self.auto_fit = false;
            }
        }
        x += aw + in_group;
        let step = std::f32::consts::PI / 12.0;
        if widgets::dark_icon_button(ui, &icons, r(x, y, sq, h), Icon::RotateCcw, true, id("ccw"))
            .clicked()
        {
            self.view.rotate_at(area, area.center(), -step);
            self.auto_fit = false;
        }
        x += sq + in_group;
        if widgets::dark_icon_button(ui, &icons, r(x, y, sq, h), Icon::RotateCw, true, id("cw"))
            .clicked()
        {
            self.view.rotate_at(area, area.center(), step);
            self.auto_fit = false;
        }
        x += sq + in_group;
        if widgets::dark_glyph_button(ui, r(x, y, sq, h), Glyph::Square, true, id("angle-reset"))
            .clicked()
        {
            self.view.set_angle(area, 0.0);
        }
        x += sq + between;

        // mirror the view
        let fw = (23.0 * m.scale).round();
        let fb = r(x, y, fw, h);
        if widgets::flat_button(ui, fb, self.view.mirror, id("mirror")).clicked() {
            self.view.toggle_mirror(area);
        }
        icons.draw_in(ui.painter(), Icon::Flip, fb, Color32::BLACK);
        x += fw + between;

        // 手抖修正
        let w = paint::text_at(
            ui.painter(),
            x,
            bar.center().y,
            tr("手抖修正"),
            m.font,
            t::TEXT,
        );
        x += w + (3.0 * m.scale).round();
        let levels = Level::all();
        let mut items: Vec<DropItem> = Vec::new();
        for (i, l) in levels.iter().enumerate() {
            if i == 16 {
                items.push(DropItem::Sep);
            }
            items.push(DropItem::Text(l.to_string()));
        }
        let cur = levels
            .iter()
            .position(|l| *l == self.stabilizer)
            .map(|i| if i >= 16 { i + 1 } else { i });
        let sw = (45.0 * m.scale).round();
        if let Some(i) = widgets::combo(
            ui,
            r(x, y, sw, h),
            id("stabilizer"),
            &self.stabilizer.to_string(),
            &items,
            cur,
            true,
            &m,
        ) {
            let idx = if i > 16 { i - 1 } else { i };
            if let Some(l) = levels.get(idx) {
                self.stabilizer = *l;
            }
        }
        x += sw + between;
        // the last quick-bar button (a "\" in a flat box): straight
        // line mode, the same switch as the 切换为直线绘图模式 shortcut
        let lb = r(x, y, m.btn_w, h);
        if widgets::flat_button(ui, lb, self.shortcut_line_mode(), id("line")).clicked() {
            self.toggle_shortcut_line_mode();
        }
        let (lx, ly) = ((lb.center().x - 6.0).round(), (lb.center().y - 6.0).round());
        for i in 0..13 {
            let f = i as f32;
            px(ui.painter(), lx + f, ly + f, 1.0, 1.0, Color32::BLACK);
        }
        self.icons = Some(icons);
    }

    /// The canvas frame with its scroll bars; paints and runs the canvas
    /// inside.
    pub fn canvas_frame(&mut self, ui: &mut Ui, frame: Rect) {
        let m = self.metrics;
        let p = ui.painter().clone();
        self.focus_hit.push((super::layout::Focus::Canvas, frame));
        paint::fill(&p, frame, t::PANEL);
        if self.focus == super::layout::Focus::Canvas {
            paint::focus_frame(&p, frame);
        } else {
            paint::frame(&p, frame, t::BOX_EDGE);
        }
        let inner = frame.shrink(2.0);
        let sbw = if self.ui_cfg.show_scroll_bars {
            m.scroll_w
        } else {
            0.0
        };
        let gap = if sbw > 0.0 { 1.0 } else { 0.0 };
        let view = Rect::from_min_max(
            inner.min,
            pos2(inner.max.x - sbw - gap, inner.max.y - sbw - gap),
        );
        paint::fill(&p, view, t::CANVAS_OUTSIDE);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(view));
        // inside a restored view window that the view area cuts off
        child.set_clip_rect(view.intersect(ui.clip_rect()));
        self.canvas(&mut child);
        if sbw > 0.0 {
            let bb = self.canvas_scroll_bounds(view);
            let vbar = r(view.max.x + gap, view.min.y, sbw, view.height());
            let hbar = r(view.min.x, view.max.y + gap, view.width(), sbw);
            if let Some(v) = widgets::scroll_bar(
                ui,
                vbar,
                Id::unique("sumi-vscroll"),
                true,
                bb.height(),
                view.height(),
                view.min.y - bb.min.y,
            ) {
                self.view.offset.y -= v - (view.min.y - bb.min.y);
                self.auto_fit = false;
            }
            if let Some(v) = widgets::scroll_bar(
                ui,
                hbar,
                Id::unique("sumi-hscroll"),
                false,
                bb.width(),
                view.width(),
                view.min.x - bb.min.x,
            ) {
                self.view.offset.x -= v - (view.min.x - bb.min.x);
                self.auto_fit = false;
            }
            paint::fill(
                &p,
                r(view.max.x, view.max.y, sbw + gap, sbw + gap),
                t::SCROLL_TRACK,
            );
        }
        self.notice(&p, view);
    }

    /// Right-clicking a view tab activates it before opening its menu, as in
    /// SAI 2. The choices are 取消, 关闭 (close the canvas) and 关闭视图.
    pub fn view_tab_menu(&mut self, ctx: &egui::Context) {
        use crate::ui::menu::Entry;
        #[derive(Clone, PartialEq)]
        enum A {
            None,
            CloseFile,
            CloseView,
        }
        let entries = vec![
            Entry::item(tr("取消(&X)"), "", true, A::None),
            Entry::Sep,
            Entry::item(tr("关闭(&C)"), "", true, A::CloseFile),
            Entry::Sep,
            Entry::item(tr("关闭视图(&C)"), "", true, A::CloseView),
        ];
        let m = self.metrics;
        let Some(action) = crate::ui::menu::context(ctx, entries, &mut self.view_tab_menu, &m)
        else {
            return;
        };
        let target = ctx.data(|d| d.get_temp::<u64>(Id::unique("view-tab-menu-target")));
        let Some(index) = target.and_then(|id| self.tabs.index_of(id)) else {
            return;
        };
        match action {
            A::CloseFile if !self.busy() && !self.modal_open() && !self.mcp_running() => {
                self.activate_doc(index);
                self.request_close_file();
            }
            A::CloseView => self.request_close_doc(index),
            _ => {}
        }
    }

    /// The view tab bar under the canvas.
    pub fn view_tabs(&mut self, ui: &mut Ui, bar: Rect) {
        let m = self.metrics;
        let p = ui.painter().clone();
        paint::fill(&p, bar, t::PANEL);
        if let Some(reason) = self.gpu_display.status() {
            let clip = p.with_clip_rect(egui::Rect::from_min_max(
                bar.min,
                pos2(bar.max.x - 430.0 * m.scale, bar.max.y),
            ));
            paint::text_at(
                &clip,
                bar.min.x + 6.0 * m.scale,
                bar.center().y,
                reason,
                m.font,
                t::TEXT,
            );
            ui.ctx().request_repaint_after(Duration::from_secs(8));
        }
        // SAI 2 lists all views in creation order. Sumi lists them all too,
        // with floating views after the docked ones.
        let docked = self.doc_count();
        let count = docked + self.reference_views.len();
        let bw = m.scroll_w;
        let available = (bar.width() - bw).max(1.0);
        let visible = ((available / m.tab_w).floor() as usize).max(1);
        let active_id = self.tabs.0[self.active].id;
        let changed = ui.ctx().data_mut(|d| {
            let key = Id::unique("view-tabs-last-active");
            if d.get_temp::<u64>(key) == Some(active_id) {
                return false;
            }
            d.insert_temp(key, active_id);
            true
        });
        self.tab_first = first_visible_tab(
            self.tab_first,
            count,
            visible,
            changed.then_some(self.active),
        );
        let mut focus_floating = None;
        let mut close_floating = None;
        let mut clicked = None;
        let mut menu_on = None;
        let mut placed: Vec<(usize, Rect)> = Vec::new();
        let mut drag_end = None;
        let width = m.tab_w.min(available);
        let mut close = None;
        for (slot, index) in (self.tab_first..count).take(visible).enumerate() {
            let tab = r(
                bar.min.x + slot as f32 * width,
                bar.min.y + 2.0,
                width,
                m.tab_h,
            );
            paint::sai_box(
                &p,
                tab,
                if index == self.active {
                    &paint::SELECTED
                } else {
                    &paint::DARK_OFF
                },
            );
            let (name, modified, zoom) = match index.checked_sub(docked) {
                None => self.view_info(index),
                Some(f) => {
                    let r = &self.reference_views[f];
                    let (name, modified) = self.doc_status(r.document);
                    (name, modified, r.view.zoom)
                }
            };
            let label = format!("{name}{}", if modified { " (*)" } else { "" });
            let pct = format!("{}%", fmt_percent(zoom * 100.0));
            let pw = paint::text_width(ui.ctx(), &pct, m.font_small);
            let close_rect = r(
                tab.max.x - 18.0 * m.scale,
                tab.min.y,
                18.0 * m.scale,
                tab.height(),
            );
            let right = close_rect.min.x - 4.0;
            let clip = p.with_clip_rect(Rect::from_min_max(
                tab.min,
                pos2((right - pw - 4.0).max(tab.min.x), tab.max.y),
            ));
            // Grey out a hidden view's tab. SAI 2 tracks visibility per view.
            let hidden = index < docked && self.tabs.hidden(index);
            paint::text_at(
                &clip,
                tab.min.x + 5.0 * m.scale,
                tab.center().y,
                &label,
                m.font,
                if hidden { t::TEXT_DISABLED } else { t::TEXT },
            );
            paint::text_at(&p, right - pw, tab.center().y, &pct, m.font_small, t::TEXT);
            paint::text_at(
                &p,
                close_rect.min.x + 3.0 * m.scale,
                tab.center().y,
                "×",
                m.font,
                t::TEXT,
            );
            let body = Rect::from_min_max(tab.min, pos2(close_rect.min.x, tab.max.y));
            if index < docked {
                placed.push((index, tab));
            }
            let response = ui
                .interact(
                    body,
                    Id::unique(("view-tab", index)),
                    Sense::click_and_drag(),
                )
                .on_hover_text(&label);
            if index < docked {
                if response.drag_started()
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    self.view_tab_drag = Some((index, pos));
                }
                if response.drag_stopped() {
                    drag_end = ui.input(|i| i.pointer.interact_pos());
                }
                if response.secondary_clicked() {
                    menu_on = response.interact_pointer_pos().map(|p| (index, p));
                }
            }
            let cross = ui.interact(
                close_rect,
                Id::unique(("close-view", index)),
                Sense::click(),
            );
            let closing = response.middle_clicked() || cross.clicked() || cross.middle_clicked();
            match index.checked_sub(docked) {
                None if closing => close = Some(index),
                None if response.clicked() => clicked = Some(index),
                Some(f) if closing => close_floating = Some(f),
                Some(f) if response.clicked() => focus_floating = Some(f),
                _ => {}
            }
        }
        // a tab dragged to another place: a mark where it would go
        let slot_at = |p: egui::Pos2| {
            placed
                .iter()
                .find(|(_, r)| p.x >= r.min.x && p.x < r.max.x)
                .map(|(i, _)| *i)
        };
        if let Some((from, _)) = self.view_tab_drag {
            let pointer = ui.input(|i| i.pointer.interact_pos());
            if let Some(to) = pointer.and_then(slot_at)
                && to != from
                && let Some((_, slot)) = placed.iter().find(|(i, _)| *i == to)
            {
                let x = if to > from {
                    slot.max.x - 2.0
                } else {
                    slot.min.x
                };
                paint::fill(&p, r(x, slot.min.y, 2.0, slot.height()), t::SEL_EDGE);
            }
            if let Some(end) = drag_end {
                self.view_tab_drag = None;
                if let Some(to) = slot_at(end) {
                    self.move_view(from, to);
                }
                return;
            } else if !ui.input(|i| i.pointer.any_down()) {
                self.view_tab_drag = None;
            }
        }
        // a layer dragged out of the layer panel onto another view's tab
        let frame = ui.ctx().cumulative_frame_nr();
        if let Some((layer, at, when)) = self.layer_dropped.take()
            && when + 1 >= frame
            && bar.contains(at)
            && let Some(target) = slot_at(at)
        {
            self.copy_layer_to_view(layer, target);
            return;
        }
        if let Some((index, at)) = menu_on {
            // the view becomes active first, then the menu
            self.show_view(index);
            ui.ctx().data_mut(|d| {
                d.insert_temp(Id::unique("view-tab-menu-target"), self.tabs.0[index].id)
            });
            self.view_tab_menu.open_at(at);
            return;
        }
        // Scroll the strip independently of the active document.
        let bh = ((m.tab_h - 2.0) / 2.0).floor();
        for (i, by) in [bar.min.y + 2.0, bar.min.y + 2.0 + m.tab_h - bh]
            .into_iter()
            .enumerate()
        {
            let b = r(bar.max.x - bw, by, bw, bh);
            paint::sai_box(&p, b, &paint::DARK_OFF);
            let center = pos2(b.center().x.floor() + 0.5, b.center().y.floor() + 0.5);
            if i == 0 {
                paint::tri_up(&p, center, 5.0, t::TEXT);
            } else {
                paint::tri_down(&p, center, 5.0, t::TEXT);
            }
            if ui
                .interact(b, Id::unique(("view-cycle", i)), Sense::click())
                .clicked()
            {
                self.tab_first = if i == 0 {
                    self.tab_first.saturating_sub(1)
                } else {
                    (self.tab_first + 1).min(count.saturating_sub(visible))
                };
            }
        }
        if let Some(index) = close {
            self.request_close_doc(index);
        } else if let Some(index) = clicked {
            // the active view's tab hides it; any other tab shows its view
            if index == self.active && !self.active_view_hidden() {
                self.hide_view(index);
            } else {
                self.show_view(index);
            }
        } else if let Some(f) = close_floating {
            self.close_reference_view(f);
        } else if let Some(f) = focus_floating {
            // the floating window comes to the front, restored if minimized
            let id = self.reference_views[f].viewport_id();
            ui.ctx()
                .send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
            ui.ctx()
                .send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
    }

    /// The status bar: memory and disk use, right-aligned, and the resize
    /// grip.
    pub fn status_bar_sai(&mut self, ui: &mut Ui, bar: Rect, grip: bool) {
        let m = self.metrics;
        let p = ui.painter().clone();
        paint::fill(&p, bar, t::PANEL);
        let u = self.usage.get(&self.history_root);
        let bw = (124.0 * m.scale).round();
        let bh = m.ctrl_h;
        let y = (bar.min.y + (bar.height() - bh) / 2.0).round();
        let gap = (3.0 * m.scale).round();
        let between = (8.0 * m.scale).round();
        let mut x = bar.max.x - (20.0 * m.scale).round();
        let items = [
            (
                tr("磁盘使用量"),
                format!("{:.0}%", u.disk),
                u.disk,
                t::DISK_BAR,
            ),
            (
                tr("内存使用量"),
                format!(
                    "{:.0}% ({:.0}%)",
                    u.process_memory.max(1.0),
                    u.system_memory
                ),
                u.process_memory,
                t::MEMORY_BAR,
            ),
        ];
        for (label, text, frac, color) in items {
            // Stop/Continue and progress take precedence in a narrow window.
            if (self.mcp_running() || self.mcp.paused) && bar.width() < 900.0 * m.scale {
                break;
            }
            x -= bw;
            let bx = r(x, y, bw, bh);
            paint::sai_box(
                &p,
                bx,
                &paint::BoxStyle {
                    fill: t::PANEL,
                    ..paint::SUNKEN
                },
            );
            let fill_w = ((bw - 4.0) * (frac / 100.0).clamp(0.0, 1.0)).round();
            px(&p, x + 2.0, y + 2.0, fill_w, bh - 4.0, color);
            paint::text_at(
                &p,
                x + (4.0 * m.scale).round(),
                bx.center().y,
                &text,
                m.font,
                t::TEXT,
            );
            let lw = paint::text_width(ui.ctx(), label, m.font);
            x -= gap + lw;
            paint::text_at(&p, x, bar.center().y, label, m.font, t::TEXT);
            x -= between;
        }
        if self.mcp_running() || (self.mcp.paused && self.mcp.host.is_some()) {
            x -= 64.0 * m.scale;
            let button = r(x, y, 60.0 * m.scale, bh);
            let running = self.mcp_running();
            if crate::ui::dialog::text_button(
                ui,
                button,
                if running { tr("停止") } else { tr("继续") },
                true,
                Id::unique("sumi-mcp-control"),
                &m,
            ) {
                if running {
                    self.stop_mcp();
                } else {
                    self.resume_mcp();
                }
            }
        }
        {
            let mut status = if self.mcp_running() || self.mcp.paused {
                self.mcp_status()
            } else {
                self.tablet.status()
            };
            if !self.mcp_running()
                && !self.mcp.paused
                && (self.ui_cfg.mcp_enabled || self.mcp.last.is_some())
            {
                status.push_str("  |  ");
                status.push_str(&self.mcp_status());
            }
            // Line mode turns every stroke straight; nothing else shows it.
            if self.shortcut_line_mode() {
                status = trf("直线模式  |  {status}", &[("status", &status)]);
            }
            let clip = Rect::from_min_max(bar.min, pos2(x.max(bar.min.x), bar.max.y));
            paint::text_at(
                &p.with_clip_rect(clip),
                bar.min.x + 6.0 * m.scale,
                bar.center().y,
                &status,
                m.font,
                t::TEXT,
            );
            ui.interact(
                clip,
                egui::Id::unique("tablet-status"),
                egui::Sense::hover(),
            )
            .on_hover_text(status);
        }
        if grip {
            // 4 dots of 2×2 in a triangle at the bottom right
            let g = pos2(
                bar.max.x - (11.0 * m.scale).round(),
                bar.max.y - (10.0 * m.scale).round(),
            );
            for (dx, dy) in [(6.0, 0.0), (3.0, 3.0), (0.0, 6.0), (6.0, 6.0)] {
                px(&p, g.x + dx, g.y + dy, 2.0, 2.0, t::GRIP_DOT);
            }
        }
    }

    /// Messages (the old status line) as SAI's notice bubble in the middle
    /// of the canvas for a few seconds; errors (⚠) in SAI's red.
    fn notice(&mut self, p: &egui::Painter, view: Rect) {
        if self.status != self.notice_text {
            self.notice_text = self.status.clone();
            self.notice_since = Some(Instant::now());
        }
        let Some(since) = self.notice_since else {
            return;
        };
        let shown = Duration::from_millis(2500);
        if since.elapsed() > shown || self.notice_text.is_empty() {
            self.notice_since = None;
            // Forget the message, so that the same one shows again the next
            // time: painting on a locked layer must not seem to do nothing.
            // The self-test reads `status` later than a person would.
            if self.selftest.is_none() {
                self.status.clear();
                self.notice_text.clear();
            }
            return;
        }
        p.ctx()
            .request_repaint_after(shown.saturating_sub(since.elapsed()));
        let m = self.metrics;
        let error = self.notice_text.starts_with('⚠');
        let text = self.notice_text.trim_start_matches('⚠').trim();
        let color = if error { t::NOTICE_TEXT } else { t::TEXT };
        let g = p.layout_no_wrap(text.to_owned(), paint::font(m.font), color);
        let pad = (10.0 * m.scale).round();
        let icon = if error { (10.0 * m.scale).round() } else { 0.0 };
        let w = (pad + icon + if error { pad } else { 0.0 } + g.size().x + pad * 1.6).round();
        let h = (23.0 * m.scale).round().max(g.size().y + 6.0);
        let rect = Rect::from_center_size(view.center(), vec2(w, h)).round_rect();
        paint::shadow(p, rect);
        paint::fill(p, rect, Color32::WHITE);
        paint::frame(p, rect, Color32::BLACK);
        let mut x = rect.min.x + pad;
        if error {
            let c = pos2(x + icon / 2.0, rect.center().y);
            p.circle_filled(c, icon / 2.0, t::NOTICE_ICON);
            let d = icon * 0.22;
            let s = egui::Stroke::new(1.5, Color32::WHITE);
            p.line_segment([c + vec2(-d, -d), c + vec2(d, d)], s);
            p.line_segment([c + vec2(-d, d), c + vec2(d, -d)], s);
            x += icon + pad;
        }
        p.galley(
            pos2(x, (rect.center().y - g.size().y / 2.0).round()),
            g,
            color,
        );
    }
}

trait RoundRect {
    fn round_rect(self) -> Rect;
}

impl RoundRect for Rect {
    fn round_rect(self) -> Rect {
        Rect::from_min_max(self.min.round(), self.max.round())
    }
}

/// `100`, `12.5`, `0.78` — SAI's zoom texts.
pub(super) fn fmt_percent(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// White glyphs of the title-bar buttons: 0 minimize, 1 maximize /
/// restore, 2 close, 3 restore.
pub(super) fn caption_glyph(p: &egui::Painter, b: Rect, kind: u8, maxed: bool, c: Color32) {
    let s = b.width() / 16.0;
    let o = b.min;
    let q = |v: f32| (v * s).round();
    match (kind, maxed) {
        (0, _) => px(p, o.x + q(5.0), o.y + q(10.0), q(6.0), q(2.0), c),
        (1, false) => {
            // 8×8 box, 2-px top edge
            let (x, y, w) = (o.x + q(4.0), o.y + q(4.0), q(8.0));
            px(p, x, y, w, q(2.0), c);
            px(p, x, y + w - 1.0, w, 1.0, c);
            px(p, x, y, 1.0, w, c);
            px(p, x + w - 1.0, y, 1.0, w, c);
        }
        (1, true) | (3, _) => {
            // two overlapping boxes
            let (x, y) = (o.x + q(6.0), o.y + q(4.0));
            px(p, x, y, q(6.0), 1.0, c);
            px(p, x + q(6.0) - 1.0, y, 1.0, q(6.0), c);
            let (x, y) = (o.x + q(4.0), o.y + q(8.0) - q(1.0));
            let (w, h) = (q(6.0), q(5.0));
            px(p, x, y, w, 1.0, c);
            px(p, x, y + h - 1.0, w, 1.0, c);
            px(p, x, y, 1.0, h, c);
            px(p, x + w - 1.0, y, 1.0, h, c);
        }
        _ => {
            // 8×8 X with 2-px strokes
            let (x, y) = (o.x + q(4.0), o.y + q(4.0));
            for i in 0..8 {
                let f = q(i as f32);
                px(
                    p,
                    x + f,
                    y + f,
                    q(2.0).max(2.0).min(2.0 * s.ceil()),
                    q(1.0).max(1.0),
                    c,
                );
                px(
                    p,
                    x + q(7.0) - f - q(1.0),
                    y + f,
                    q(2.0).max(2.0).min(2.0 * s.ceil()),
                    q(1.0).max(1.0),
                    c,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_texts() {
        assert_eq!(fmt_percent(100.0), "100");
        assert_eq!(fmt_percent(12.5), "12.5");
        assert_eq!(fmt_percent(0.78), "0.78");
    }
}

#[cfg(test)]
mod tab_tests {
    use super::first_visible_tab;

    #[test]
    fn overflow_keeps_the_floating_end_visible_until_a_view_switch() {
        assert_eq!(first_visible_tab(3, 5, 2, None), 3);
        assert_eq!(first_visible_tab(3, 5, 2, Some(0)), 0);
        assert_eq!(first_visible_tab(0, 5, 2, Some(2)), 1);
        assert_eq!(first_visible_tab(3, 4, 2, None), 2);
        assert_eq!(first_visible_tab(3, 2, 2, None), 0);
    }
}
