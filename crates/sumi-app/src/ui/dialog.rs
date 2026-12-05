//! SAI 2's dialogs: a dark frame (24-px title bar with a bold title and,
//! except for the filter-style dialogs, a red close button), the content on
//! the panel colour, and a footer with a 1-px line and 80×21 OK / 取消
//! buttons. Dialogs are modal and centred on the window; sumi draws them
//! inside the main window (decided with the user).
//!
//! Controls (100 %): text boxes 21 tall with a 1-px #b1b1b1 frame, a 1-px
//! #f8f8f8 ring and a white inside, blue (#5488d7) when focused; right-
//! aligned numbers; grey buttons with bold white text; 17-px radio circles;
//! brown section titles with a line; the filter slider (track, triangle,
//! range text above).

use eframe::egui::{
    self, Align2, Color32, Context, Id, Key, Order, Pos2, Rect, Sense, TextEdit, Ui, Vec2, pos2,
    vec2,
};

use super::paint::{self, BoxStyle, px, r};
use super::theme::{self as t, Metrics};
use crate::i18n::tr;

pub const FOCUS_EDGE: Color32 = Color32::from_rgb(0x54, 0x88, 0xd7);
pub const FOCUS_RING: Color32 = Color32::from_rgb(0xd9, 0xe8, 0xf8);
/// Explanatory text under options (used by the settings pages to come).
#[allow(dead_code)]
pub const NOTE: Color32 = Color32::from_rgb(0x70, 0x90, 0x90);
pub const SECTION: Color32 = Color32::from_rgb(0x80, 0x40, 0x20);

/// How a dialog was answered this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok,
    Cancel,
}

pub(crate) fn fresh_key_press(event: &egui::Event) -> Option<(Key, egui::Modifiers)> {
    match event {
        egui::Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } => Some((*key, *modifiers)),
        _ => None,
    }
}

/// Show a modal dialog of `size` (outer size at 100 %); `body` lays out
/// the content (its rect is passed) and returns an answer when a button
/// was pressed. The close button and Esc answer [`Answer::Cancel`], Enter
/// answers [`Answer::Ok`].
pub fn show(
    ctx: &Context,
    id: &str,
    title: &str,
    size: egui::Vec2,
    close_button: bool,
    m: &Metrics,
    body: impl FnOnce(&mut Ui, Rect) -> Option<Answer>,
) -> Option<Answer> {
    let s = m.scale;
    let screen = ctx.content_rect();
    let (b, th) = (m.border, m.title_h);
    let content_size = vec2(((size.x - 8.0) * s).round(), ((size.y - 28.0) * s).round());
    let outer_size = content_size + vec2(2.0 * b, th + b);
    let outer = Rect::from_center_size(screen.center(), outer_size);
    let outer = Rect::from_min_size(outer.min.round(), outer_size);
    // A focused egui button also treats Enter as a click. Remove auto-repeat
    // before drawing the controls, so that path also requires a fresh press.
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(
                e,
                egui::Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    repeat: true,
                    ..
                }
            )
        })
    });
    // everything behind the dialog ignores the pointer
    egui::Area::new(Id::unique((id, "blocker")))
        .order(Order::Middle)
        .fade_in(false)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.allocate_rect(screen, Sense::click_and_drag());
        });
    let mut answer = None;
    // SAI's dialogs appear at once (no fade)
    egui::Area::new(Id::unique((id, "dialog")))
        .order(Order::Foreground)
        .fade_in(false)
        .fixed_pos(outer.min)
        .show(ctx, |ui| {
            ui.allocate_rect(outer, Sense::click_and_drag());
            let p = ui.painter().clone();
            paint::fill(&p, outer, t::FRAME);
            let content =
                Rect::from_min_size(pos2(outer.min.x + b, outer.min.y + th), content_size);
            paint::fill(&p, content, t::PANEL);
            paint::drawn_dialog(&p, outer, content);
            let ty = (outer.min.y + th / 2.0
                - p.layout_no_wrap("国".into(), paint::font(m.font), Color32::WHITE) // i18n: keep
                    .size()
                    .y
                    / 2.0)
                .round();
            paint::bold_text(
                &p,
                pos2(outer.min.x + (6.0 * s).round(), ty),
                title,
                m.font,
                Color32::WHITE,
            );
            if close_button {
                let cb = r(
                    outer.max.x - 6.0 * s.round() - m.caption_btn,
                    outer.min.y + ((th - m.caption_btn) / 2.0).round(),
                    m.caption_btn,
                    m.caption_btn,
                );
                let resp = ui.interact(cb, Id::unique((id, "close")), Sense::click());
                paint::fill(&p, cb, t::CAPTION_CLOSE);
                // the 8×8 cross of SAI's dialogs (not scaled)
                let o = pos2((cb.center().x - 4.0).floor(), (cb.center().y - 4.0).floor());
                for (y, row) in [
                    "##....##", "###..###", ".######.", "..####..", "..####..", ".######.",
                    "###..###", "##....##",
                ]
                .iter()
                .enumerate()
                {
                    for (x, c) in row.chars().enumerate() {
                        if c == '#' {
                            px(&p, o.x + x as f32, o.y + y as f32, 1.0, 1.0, Color32::WHITE);
                        }
                    }
                }
                if resp.clicked() {
                    answer = Some(Answer::Cancel);
                }
            }
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content).id_salt(id));
            child.set_clip_rect(content);
            if let Some(a) = body(&mut child, content) {
                answer = Some(a);
            }
        });
    let enter = |e: &egui::Event| fresh_key_press(e).is_some_and(|(key, _)| key == Key::Enter);
    let (pressed_enter, esc) =
        ctx.input(|i| (i.events.iter().any(enter), i.key_pressed(Key::Escape)));
    if answer.is_none() && esc {
        answer = Some(Answer::Cancel);
    }
    if pressed_enter {
        // A second dialog opened by this answer must wait for its own press.
        ctx.input_mut(|i| i.events.retain(|e| !enter(e)));
        answer.get_or_insert(Answer::Ok);
    }
    answer
}

/// The footer: line, optional 预览 check box on the left, and the buttons
/// (right to left: the last label is the rightmost). Returns the index of
/// the pressed button.
pub fn footer(ui: &mut Ui, content: Rect, m: &Metrics, buttons: &[(&str, bool)]) -> Option<usize> {
    let s = m.scale;
    let h = (34.0 * s).round();
    let line_y = content.max.y - h;
    px(
        ui.painter(),
        content.min.x,
        line_y,
        content.width(),
        1.0,
        t::SEPARATOR,
    );
    // SAI's 80 px, or wider for a longer label (all buttons alike)
    let widest = buttons
        .iter()
        .map(|(label, _)| paint::text_width(ui.ctx(), label, m.font) + 1.0)
        .fold(0.0, f32::max);
    let bw = (80.0 * s).max(widest + 14.0 * s).round();
    let bh = (21.0 * s).round();
    let gap = (8.0 * s).round();
    let y = line_y + 1.0 + (6.0 * s).round();
    let mut x = content.max.x - (6.0 * s).round() - bw;
    let mut pressed = None;
    for (i, (label, enabled)) in buttons.iter().enumerate().rev() {
        if text_button(
            ui,
            r(x, y, bw, bh),
            label,
            *enabled,
            Id::unique(("sumi-dlg-btn", content.min.x as i32, i)),
            m,
        ) {
            pressed = Some(i);
        }
        x -= bw + gap;
    }
    pressed
}

/// OK / 取消 footer; returns the answer when pressed.
pub fn ok_cancel(ui: &mut Ui, content: Rect, m: &Metrics) -> Option<Answer> {
    match footer(ui, content, m, &[("OK", true), (tr("取消"), true)]) {
        Some(0) => Some(Answer::Ok),
        Some(_) => Some(Answer::Cancel),
        None => None,
    }
}

/// A grey button with bold white text.
pub fn text_button(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    enabled: bool,
    id: Id,
    m: &Metrics,
) -> bool {
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let style = if !enabled {
        paint::DARK_OFF
    } else if resp.is_pointer_button_down_on() {
        BoxStyle {
            edge: Color32::from_rgb(0x61, 0x61, 0xff),
            fill: Color32::from_rgb(0xb5, 0xb5, 0xff),
            ..paint::DARK
        }
    } else {
        paint::DARK
    };
    paint::sai_box(ui.painter(), rect, &style);
    paint::bold_text_in(ui.painter(), rect, label, m.font, Color32::WHITE);
    resp.clicked()
}

/// How many unscaled pixels a dialog laid out for Chinese (SAI's sizes)
/// must grow so the widest of `labels` fits in `room` unscaled pixels: 0
/// when they fit. Callers widen the dialog by it and move everything right
/// of the label column with it, so longer languages never run into the
/// controls or past the window's edge.
pub fn label_room(ctx: &Context, labels: &[&str], room: f32, m: &Metrics) -> f32 {
    let widest = labels
        .iter()
        .map(|l| paint::text_width(ctx, l, m.font))
        .fold(0.0, f32::max);
    (widest / m.scale - room).max(0.0).ceil()
}

/// [`label_room`] for a right-aligned label column whose right edge is
/// `right` unscaled pixels from the window's left border: the widest label
/// keeps at least one letter's room to that border.
pub fn left_labels(ctx: &Context, labels: &[&str], right: f32, m: &Metrics) -> f32 {
    label_room(ctx, labels, right - letter(ctx, m), m)
}

/// One letter's width in unscaled pixels: the least room text keeps to a
/// window's border.
pub fn letter(ctx: &Context, m: &Metrics) -> f32 {
    (paint::text_width(ctx, "n", m.font) / m.scale).ceil() + 1.0
}

/// A right-aligned label ending at `right`, vertically centred on `cy`.
pub fn label_right(ui: &Ui, right: f32, cy: f32, text: &str, m: &Metrics) {
    let w = paint::text_width(ui.ctx(), text, m.font);
    paint::text_at(ui.painter(), right - w, cy, text, m.font, t::TEXT);
}

/// A SAI text box over an egui `TextEdit`. `select_all` selects the text
/// when the box first gets the focus (SAI opens dialogs that way).
pub fn text_box(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    text: &mut String,
    right_align: bool,
    m: &Metrics,
) -> egui::Response {
    let focused = ui.memory(|mem| mem.has_focus(id));
    let style = if focused {
        BoxStyle {
            edge: FOCUS_EDGE,
            inner: Some(FOCUS_RING),
            c00: Color32::from_rgb(0xd0, 0xdc, 0xee),
            c10: Color32::from_rgb(0x6e, 0x9c, 0xe0),
            c11: Color32::from_rgb(0xb6, 0xcb, 0xea),
            ..paint::SUNKEN
        }
    } else {
        paint::SUNKEN
    };
    paint::sai_box(ui.painter(), rect, &style);
    let inner = rect.shrink2(vec2((4.0 * m.scale).round(), 2.0));
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .font(paint::font(m.font))
        .text_color(t::TEXT)
        .align(if right_align {
            Align2::RIGHT_CENTER
        } else {
            Align2::LEFT_CENTER
        });
    ui.put(inner, edit)
}

/// Give a text box the focus with all its text selected, the first time
/// this is called for it (SAI opens dialogs with the first field so).
pub fn focus_once(ui: &Ui, id: Id, text_len: usize) {
    let done = id.with("focused-once");
    if ui.data(|d| d.get_temp::<bool>(done)).is_some() {
        return;
    }
    ui.memory_mut(|mem| mem.request_focus(id));
    let mut st = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    st.cursor
        .set_char_range(Some(egui::text_selection::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text_len),
        )));
    st.store(ui.ctx(), id);
    ui.data_mut(|d| d.insert_temp(done, true));
}

/// Forget [`focus_once`] for a dialog's fields when it closes.
pub fn reset_focus(ctx: &Context, ids: &[Id]) {
    ctx.data_mut(|d| {
        for id in ids {
            d.remove::<bool>(id.with("focused-once"));
        }
    });
}

/// A number box: shows `value`, returns a new value once the text parses.
pub fn number_box(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    value: f64,
    decimals: usize,
    m: &Metrics,
) -> Option<f64> {
    let buf_id = id.with("buf");
    let focused = ui.memory(|mem| mem.has_focus(id));
    let shown = format!("{value:.decimals$}");
    let mut text: String = ui
        .data(|d| d.get_temp(buf_id))
        .filter(|_| focused)
        .unwrap_or(shown);
    let resp = text_box(ui, rect, id, &mut text, false, m);
    let out = if resp.changed() {
        text.trim().parse::<f64>().ok()
    } else {
        None
    };
    ui.data_mut(|d| d.insert_temp(buf_id, text));
    out
}

/// A 17-px radio circle and its label; returns true when clicked.
pub fn radio(
    ui: &mut Ui,
    at: Pos2,
    label: &str,
    on: bool,
    enabled: bool,
    id: Id,
    m: &Metrics,
) -> (bool, f32) {
    let (clicked, size) = radio_lines(ui, at, label, on, enabled, id, m, f32::INFINITY, 1);
    (clicked, size.x)
}

/// [`radio`] whose label wraps onto up to `lines` lines within `max_w` (and
/// the clip edge) instead of being cut; returns the size taken.
#[allow(clippy::too_many_arguments)]
pub fn radio_lines(
    ui: &mut Ui,
    at: Pos2,
    label: &str,
    on: bool,
    enabled: bool,
    id: Id,
    m: &Metrics,
    max_w: f32,
    lines: usize,
) -> (bool, Vec2) {
    let d = (17.0 * m.scale).round();
    let gap = (4.0 * m.scale).round();
    let room = max_w.min(ui.clip_rect().max.x - (at.x + d + gap).round());
    // a label cut at `room` takes only `room` (see widgets::label_size)
    let ls = if lines <= 1 {
        let width = paint::text_width(ui.ctx(), label, m.font);
        vec2(width.min(room.max(0.0)), 0.0)
    } else {
        paint::wrapped_size(ui.ctx(), label, m.font, room, lines)
    };
    let rect = r(at.x, at.y, d + gap + ls.x, d.max(ls.y));
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    let c = pos2(at.x + d / 2.0, at.y + d / 2.0);
    p.circle_filled(c, d / 2.0 - 0.5, Color32::WHITE);
    let edge = if enabled {
        Color32::from_gray(0x92)
    } else {
        Color32::from_gray(0xcd)
    };
    p.circle_stroke(c, d / 2.0 - 0.5, egui::Stroke::new(1.0, edge));
    if on {
        p.circle_filled(
            c,
            (2.5 * m.scale).max(2.5),
            if enabled {
                Color32::BLACK
            } else {
                t::TEXT_DISABLED
            },
        );
    }
    let tc = if enabled { t::TEXT } else { t::TEXT_DISABLED };
    paint::text_wrap(p, at.x + d + gap, c.y, room, label, m.font, tc, lines);
    (resp.clicked(), rect.size())
}

/// A brown section title with a line under it, across `x0..x1`.
pub fn section(ui: &Ui, x0: f32, x1: f32, y: f32, text: &str, m: &Metrics) -> f32 {
    let s = m.scale;
    let p = ui.painter();
    let th = p
        .layout_no_wrap("国".into(), paint::font(m.font), SECTION) // i18n: keep
        .size()
        .y;
    paint::text_at(
        p,
        x0 + (3.0 * s).round(),
        y + th / 2.0,
        text,
        m.font,
        SECTION,
    );
    let ly = (y + th + (2.0 * s).round()).round();
    px(p, x0, ly, x1 - x0, 1.0, t::SEPARATOR);
    ly + 1.0
}

/// How far SAI's small slider dialogs (labels at 13 px, controls at 54 px,
/// measured for Chinese) move their controls right so the widest of
/// `labels` fits in front of them in a longer language: 0 in Chinese.
/// Callers shift the controls by it and narrow their tracks by as much.
pub fn label_shift(ui: &Ui, labels: &[&str], m: &Metrics) -> f32 {
    let q = |v: f32| (v * m.scale).round();
    paint::label_column(ui.ctx(), labels, m.font, q(41.0), q(5.0), q(150.0)) - q(41.0)
}

/// The filter slider: range text above the left end, the value above the
/// right end, a 2-px track and a hollow triangle under it. Returns the new
/// fraction when dragged.
pub fn filter_slider(
    ui: &mut Ui,
    track: Rect,
    id: Id,
    range_text: &str,
    value_text: &str,
    frac: f32,
    m: &Metrics,
) -> Option<f32> {
    let s = m.scale;
    let p = ui.painter().clone();
    let ty = track.min.y;
    let text_cy = ty - (6.0 * s).round();
    paint::text_at(&p, track.min.x, text_cy, range_text, m.font, t::TEXT);
    let vw = paint::text_width(ui.ctx(), value_text, m.font);
    paint::text_at(&p, track.max.x - vw, text_cy, value_text, m.font, t::TEXT);
    px(
        &p,
        track.min.x,
        ty,
        track.width(),
        2.0,
        Color32::from_gray(0x80),
    );
    let x = (track.min.x + frac.clamp(0.0, 1.0) * (track.width() - 1.0)).round();
    let h = (5.0 * s).round();
    for i in 0..h as i32 {
        let f = i as f32;
        let y = ty + 2.0 + f;
        if i == h as i32 - 1 {
            px(&p, x - f, y, 2.0 * f + 1.0, 1.0, Color32::from_gray(0xba));
        } else {
            px(&p, x - f, y, 1.0, 1.0, Color32::from_gray(0x3d));
            px(&p, x + f, y, 1.0, 1.0, Color32::from_gray(0x3d));
        }
    }
    let hit = Rect::from_min_max(
        pos2(track.min.x - 4.0, ty - (12.0 * s).round()),
        pos2(track.max.x + 4.0, ty + 2.0 + h),
    );
    let resp = ui.interact(hit, id, Sense::click_and_drag());
    if (resp.is_pointer_button_down_on() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((pos.x - track.min.x) / (track.width() - 1.0)).clamp(0.0, 1.0));
    }
    None
}

/// The 3×3 anchor grid of 画布大小; returns the clicked cell (0..9, row by
/// row) .
pub fn anchor_grid(ui: &mut Ui, rect: Rect, selected: usize, id: Id) -> Option<usize> {
    let p = ui.painter().clone();
    paint::sai_box(&p, rect, &paint::SUNKEN);
    let inner = rect.shrink(2.0);
    let cell = ((inner.width() - 2.0) / 3.0).floor();
    let mut clicked = None;
    for i in 0..9 {
        let (cx, cy) = ((i % 3) as f32, (i / 3) as f32);
        let c = r(
            inner.min.x + cx * (cell + 1.0),
            inner.min.y + cy * (cell + 1.0),
            cell,
            cell,
        );
        paint::fill(
            &p,
            c,
            if i == selected {
                Color32::WHITE
            } else {
                Color32::from_gray(0xef)
            },
        );
        // arrows pointing away from the anchor in its neighbours
        let (ax, ay) = ((selected % 3) as i32, (selected / 3) as i32);
        let (dx, dy) = (i as i32 % 3 - ax, i as i32 / 3 - ay);
        if (dx, dy) != (0, 0) && dx.abs() <= 1 && dy.abs() <= 1 {
            let ctr = c.center();
            let dir = vec2(dx as f32, dy as f32).normalized();
            let a = ctr - dir * cell * 0.2;
            let b = ctr + dir * cell * 0.2;
            p.line_segment([a, b], egui::Stroke::new(1.0, Color32::BLACK));
            let side = vec2(-dir.y, dir.x) * cell * 0.1;
            p.line_segment(
                [b, b - dir * cell * 0.12 + side],
                egui::Stroke::new(1.0, Color32::BLACK),
            );
            p.line_segment(
                [b, b - dir * cell * 0.12 - side],
                egui::Stroke::new(1.0, Color32::BLACK),
            );
        }
        if ui.interact(c, id.with(i), Sense::click()).clicked() {
            clicked = Some(i);
        }
        if cx < 2.0 {
            px(&p, c.max.x, c.min.y, 1.0, cell, t::SEPARATOR);
        }
        if cy < 2.0 {
            px(&p, c.min.x, c.max.y, cell, 1.0, t::SEPARATOR);
        }
    }
    clicked
}

/// Multi-line note text (#709090), wrapped to `width`; returns its height.
pub fn note(ui: &Ui, at: Pos2, width: f32, text: &str, color: Color32, m: &Metrics) -> f32 {
    let g = ui
        .painter()
        .layout(text.to_owned(), paint::font(m.font), color, width);
    let h = g.size().y;
    ui.painter().galley(at, g, color);
    h
}

#[cfg(test)]
mod enter_tests {
    use super::*;

    #[test]
    fn held_enter_cannot_confirm_a_second_dialog() {
        let ctx = Context::default();
        let key = |pressed, repeat| egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat,
            modifiers: egui::Modifiers::NONE,
        };
        let frame = |events, first, second| {
            ctx.run_pass(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let ask = |id| {
                        show(
                            ctx,
                            id,
                            "",
                            vec2(300., 160.),
                            false,
                            &Metrics::default(),
                            |_, _| None,
                        )
                    };
                    assert_eq!(ask("save"), first);
                    assert_eq!(ask("overwrite"), second);
                },
            )
            .drop_without_applying_deltas();
        };
        frame(vec![key(true, false)], Some(Answer::Ok), None);
        frame(vec![key(true, true)], None, None);
        frame(vec![key(false, false)], None, None);
        ctx.run_pass(
            egui::RawInput {
                events: vec![key(true, false)],
                ..Default::default()
            },
            |ctx| {
                assert_eq!(
                    show(
                        ctx,
                        "overwrite",
                        "",
                        vec2(300., 160.),
                        false,
                        &Metrics::default(),
                        |_, _| None
                    ),
                    Some(Answer::Ok)
                );
            },
        )
        .drop_without_applying_deltas();
    }
}
