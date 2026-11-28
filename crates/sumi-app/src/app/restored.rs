//! As in SAI 2, restoring a maximized view shows the views as windows
//! inside the view area. A new window spans 87.5% of the area's width and
//! height. The nth window starts (n mod 10) × 26 px in from the corner.
//! The active window sits on top and has the usual canvas tools and scroll
//! bars. Other windows show only their picture until clicked. Minimized
//! views stay hidden. Maximizing a view makes it fill the area again.
//!
//! sumi draws the windows itself, in sumi's dialog style, and shows restored
//! views from the CPU tiles only (the GPU display serves one view).

use super::App;
use crate::canvas::ViewRegion;
use crate::ui::paint::{self, px, r};
use crate::ui::theme as t;
use eframe::egui::{self, Id, Pos2, Rect, Sense, Ui, pos2, vec2};

/// What a press on a window grabbed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Move,
    /// Which edges follow the pointer (left, top, right, bottom).
    Edges([bool; 4]),
}

/// A view window being moved or resized.
#[derive(Clone, Copy, Debug)]
pub(super) struct WindowDrag {
    index: usize,
    grab: Grab,
    start: Pos2,
    rect: Rect,
}

/// The window's parts in screen space.
struct Parts {
    outer: Rect,
    caption: Rect,
    /// The canvas frame (scroll bars inside).
    body: Rect,
    /// Minimize, maximize, close.
    buttons: [Rect; 3],
}

impl App {
    fn window_parts(&self, outer: Rect) -> Parts {
        let m = self.metrics;
        let b = m.border;
        let th = m.title_h;
        let caption = Rect::from_min_max(
            pos2(outer.min.x + b, outer.min.y + b),
            pos2(outer.max.x - b, outer.min.y + th),
        );
        let body = Rect::from_min_max(
            pos2(outer.min.x + b, caption.max.y),
            pos2(outer.max.x - b, outer.max.y - b),
        );
        let s = m.caption_btn;
        let y = (caption.center().y - s / 2.0).round();
        let x2 = caption.max.x - 3.0 - s;
        let buttons = [x2 - 2.0 * (s + 2.0), x2 - (s + 2.0), x2].map(|x| r(x, y, s, s));
        Parts {
            outer,
            caption,
            body,
            buttons,
        }
    }

    /// Where view `index`'s window is (made on its first show).
    fn window_rect(&mut self, index: usize, area: Rect) -> Rect {
        let s = self.metrics.scale;
        let tab = &mut self.tabs.0[index];
        let rel = *tab.frame.get_or_insert_with(|| {
            let size = area.size() * (224.0 / 256.0);
            let step = (tab.cascade % 10) as f32 * (26.0 * s).round();
            Rect::from_min_size(pos2(step, step), size)
        });
        let rect = rel.translate(area.min.to_vec2());
        // the caption stays reachable inside the area
        let th = self.metrics.title_h;
        let dx = (area.max.x - th * 3.0 - rect.min.x).min(0.0) + (area.min.x - rect.min.x).max(0.0);
        let dy = (area.max.y - th - rect.min.y).min(0.0) + (area.min.y - rect.min.y).max(0.0);
        rect.translate(vec2(dx, dy))
    }

    /// The view area with restored view windows (instead of `canvas_frame`).
    pub(super) fn restored_views(&mut self, outer_ui: &mut Ui, frame: Rect) {
        let m = self.metrics;
        paint::fill(outer_ui.painter(), frame, t::PANEL);
        paint::frame(outer_ui.painter(), frame, t::BOX_EDGE);
        let area = frame.shrink(2.0);
        // windows reaching past the area are cut off there, drawing and
        // clicks alike (as an MDI client clips its child windows)
        let mut clipped = outer_ui.new_child(egui::UiBuilder::new().max_rect(area));
        clipped.set_clip_rect(area.intersect(outer_ui.clip_rect()));
        let ui = &mut clipped;
        let p = ui.painter().clone();
        paint::fill(&p, area, t::CANVAS_OUTSIDE);
        let ppp = ui.ctx().pixels_per_point();
        // oldest first, the active view last (on top)
        let mut order: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| !self.tabs.hidden(i))
            .collect();
        order.sort_by_key(|&i| (i == self.active, self.tabs.0[i].used));
        let rects: Vec<(usize, Rect)> = order
            .iter()
            .map(|&i| (i, self.window_rect(i, area)))
            .collect();
        let active_doc = self.active_doc();

        // tiles: each canvas once, for all of its windows together
        self.extra_regions.clear();
        let mut parked = std::collections::BTreeMap::<usize, Vec<ViewRegion>>::new();
        for &(i, outer) in &rects {
            if i == self.active {
                continue;
            }
            let body = self.window_parts(outer).body.shrink(2.0);
            let document = self.tabs.document(i);
            let (w, h) = {
                let doc = self.doc_render_source(document).0;
                (doc.width, doc.height)
            };
            let tab = &mut self.tabs.0[i];
            if tab.needs_fit && body.is_positive() {
                // Fit a new view to its window, with zoom capped at 100%.
                tab.view.fit_with_margin(body, w, h, 0.0);
                if tab.view.zoom > 1.0 {
                    tab.view.set_zoom(body, 1.0);
                }
                tab.needs_fit = false;
            }
            let view = tab.view;
            let region = ViewRegion::clipped(
                self.doc_render_source(document).0,
                body,
                ui.clip_rect(),
                &view,
                ppp,
            );
            if document == active_doc {
                self.extra_regions.push(region);
            } else {
                parked.entry(document).or_default().push(region);
            }
        }
        for (document, regions) in parked {
            if let Some(parts) = &mut self.docs[document] {
                parts.sync_parked_regions(ui.ctx(), &regions);
            }
        }

        // the inactive windows: their picture, a press activates them
        let mut activate = None;
        for &(i, outer) in &rects {
            if i == self.active {
                continue;
            }
            let parts = self.window_parts(outer);
            self.view_window_chrome(&p, i, &parts, false);
            let body = parts.body.shrink(2.0);
            paint::frame(&p, parts.body, t::BOX_EDGE);
            let painter = p.with_clip_rect(body.intersect(p.clip_rect()));
            painter.rect_filled(body, 0.0, t::CANVAS_OUTSIDE);
            let document = self.tabs.document(i);
            let view = self.tabs.0[i].view;
            let (doc, tiles) = self.doc_render_source(document);
            tiles.paint(&painter, body, &view, doc);
            let resp = ui.interact(
                outer,
                Id::unique(("view-window", i)),
                Sense::click_and_drag(),
            );
            if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                activate = Some((i, outer, parts));
            }
        }

        // the active window on top: its chrome, then the canvas as usual
        let active = rects.iter().find(|(i, _)| *i == self.active).copied();
        if let Some((i, outer)) = active {
            let parts = self.window_parts(outer);
            self.view_window_chrome(&p, i, &parts, true);
            self.window_input(ui, i, &parts);
            self.canvas_frame(ui, parts.body);
        } else {
            // every view hidden: nothing in the area
            self.canvas_area = Rect::NOTHING;
        }
        if let Some((i, outer, parts)) = activate {
            self.show_view(i);
            // the same press may move or resize it
            if let Some(start) = ui.input(|i| i.pointer.press_origin()) {
                let grab = self.grab_at(&parts, start);
                if let Some(grab) = grab {
                    self.view_window_drag = Some(WindowDrag {
                        index: i,
                        grab,
                        start,
                        rect: outer,
                    });
                }
            }
        }
        self.drag_window(ui, area);
        let _ = m;
    }

    /// What a press at `at` grabs: an edge or corner (resize), the caption
    /// outside its buttons (move), or nothing.
    fn grab_at(&self, parts: &Parts, at: Pos2) -> Option<Grab> {
        let b = self.metrics.border.max(4.0);
        let o = parts.outer;
        let edges = [
            at.x < o.min.x + b,
            at.y < o.min.y + b,
            at.x > o.max.x - b,
            at.y > o.max.y - b,
        ];
        if edges.iter().any(|&e| e) {
            return Some(Grab::Edges(edges));
        }
        (parts.caption.contains(at) && !parts.buttons.iter().any(|r| r.contains(at)))
            .then_some(Grab::Move)
    }

    fn view_window_chrome(&self, p: &egui::Painter, index: usize, parts: &Parts, active: bool) {
        let m = self.metrics;
        paint::fill(
            p,
            parts.outer,
            if active { t::FRAME } else { t::FRAME_INACTIVE },
        );
        let (name, modified, _) = self.view_info(index);
        let title = format!("{name}{}", if modified { " (*)" } else { "" });
        let text = if active {
            egui::Color32::WHITE
        } else {
            t::TEXT
        };
        let clip = p.with_clip_rect(
            Rect::from_min_max(
                parts.caption.min,
                pos2(parts.buttons[0].min.x - 4.0, parts.caption.max.y),
            )
            .intersect(p.clip_rect()),
        );
        paint::bold_text(
            &clip,
            pos2(
                parts.caption.min.x + (4.0 * m.scale).round(),
                (parts.caption.center().y - m.font * 0.6).round(),
            ),
            &title,
            m.font,
            text,
        );
        for (k, b) in parts.buttons.iter().enumerate() {
            paint::fill(
                p,
                *b,
                match (k, active) {
                    (2, true) => t::CAPTION_CLOSE,
                    (_, true) => t::CAPTION_BTN,
                    _ => t::CAPTION_BTN_INACTIVE,
                },
            );
            super::chrome::caption_glyph(p, *b, k as u8, false, egui::Color32::WHITE);
        }
        px(
            p,
            parts.body.min.x,
            parts.body.min.y - 1.0,
            parts.body.width(),
            1.0,
            t::BOX_EDGE,
        );
    }

    /// The active window's caption, buttons and edges.
    fn window_input(&mut self, ui: &mut Ui, index: usize, parts: &Parts) {
        let caption = ui.interact(
            parts.caption,
            Id::unique(("view-caption", index)),
            Sense::click_and_drag(),
        );
        let maximize = caption.double_clicked();
        for (k, b) in parts.buttons.iter().enumerate() {
            if ui
                .interact(
                    *b,
                    Id::unique(("view-caption-btn", index, k)),
                    Sense::click(),
                )
                .clicked()
            {
                match k {
                    0 => self.hide_view(index),
                    1 => self.views_maximized = true,
                    _ => self.request_close_doc(index),
                }
                return;
            }
        }
        if maximize {
            self.views_maximized = true;
            return;
        }
        // edges: a ring around the window
        let o = parts.outer;
        let b = self.metrics.border.max(4.0);
        for (k, edge) in [
            r(o.min.x, o.min.y, o.width(), b),
            r(o.min.x, o.max.y - b, o.width(), b),
            r(o.min.x, o.min.y, b, o.height()),
            r(o.max.x - b, o.min.y, b, o.height()),
        ]
        .into_iter()
        .enumerate()
        {
            let resp = ui.interact(edge, Id::unique(("view-edge", index, k)), Sense::drag());
            if resp.hovered() || resp.dragged() {
                let at = ui.input(|i| i.pointer.hover_pos()).unwrap_or(o.center());
                if let Some(Grab::Edges(e)) = self.grab_at(parts, at) {
                    let icon = match e {
                        [true, true, _, _] | [_, _, true, true] => egui::CursorIcon::ResizeNwSe,
                        [true, _, _, true] | [_, true, true, _] => egui::CursorIcon::ResizeNeSw,
                        [true, _, _, _] | [_, _, true, _] => egui::CursorIcon::ResizeHorizontal,
                        _ => egui::CursorIcon::ResizeVertical,
                    };
                    ui.ctx().set_cursor_icon(icon);
                }
            }
            if resp.drag_started()
                && let Some(start) = ui.input(|i| i.pointer.press_origin())
                && let Some(grab) = self.grab_at(parts, start)
            {
                self.view_window_drag = Some(WindowDrag {
                    index,
                    grab,
                    start,
                    rect: o,
                });
            }
        }
        if caption.drag_started()
            && let Some(start) = ui.input(|i| i.pointer.press_origin())
        {
            self.view_window_drag = Some(WindowDrag {
                index,
                grab: Grab::Move,
                start,
                rect: o,
            });
        }
    }

    /// Follow the pointer while a window is moved or resized.
    fn drag_window(&mut self, ui: &Ui, area: Rect) {
        let Some(d) = self.view_window_drag else {
            return;
        };
        if !ui.input(|i| i.pointer.primary_down()) || d.index >= self.tabs.len() {
            self.view_window_drag = None;
            return;
        }
        let Some(now) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        let delta = now - d.start;
        let min = vec2(self.metrics.title_h * 4.0, self.metrics.title_h * 3.0);
        let mut rect = d.rect;
        match d.grab {
            Grab::Move => rect = rect.translate(delta),
            Grab::Edges([l, t, rr, b]) => {
                if l {
                    rect.min.x = (rect.min.x + delta.x).min(rect.max.x - min.x);
                }
                if t {
                    rect.min.y = (rect.min.y + delta.y).min(rect.max.y - min.y);
                }
                if rr {
                    rect.max.x = (rect.max.x + delta.x).max(rect.min.x + min.x);
                }
                if b {
                    rect.max.y = (rect.max.y + delta.y).max(rect.min.y + min.y);
                }
            }
        }
        self.tabs.0[d.index].frame = Some(rect.translate(-area.min.to_vec2()));
        ui.ctx().request_repaint();
    }

    /// Restore the views to windows (SC_RESTORE; the menu bar's middle
    /// button while they are maximized).
    pub(crate) fn restore_views(&mut self) {
        self.views_maximized = false;
    }
}
