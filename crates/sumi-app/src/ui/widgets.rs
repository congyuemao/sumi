//! SAI's small controls: buttons, combo boxes with their drop-down lists,
//! scroll bars and splitter grips.

use eframe::egui::{
    self, Color32, Context, CursorIcon, Id, Order, Pos2, Rect, Response, Sense, Ui, Vec2, pos2,
    vec2,
};

use super::icons::{Icon, Icons};
use super::paint::{self, BoxStyle, px, r};
use super::theme::{self as t, Metrics};

/// A dark grey button (white glyph); greyed out when disabled.
pub fn dark_button(ui: &mut Ui, rect: Rect, enabled: bool, id: Id) -> (Response, Color32) {
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let style = if enabled {
        paint::DARK
    } else {
        paint::DARK_OFF
    };
    let style = if enabled && resp.is_pointer_button_down_on() {
        // pressed (not in the reference screenshots): the drop-down
        // button's pressed colours
        BoxStyle {
            edge: Color32::from_rgb(0x61, 0x61, 0xff),
            fill: Color32::from_rgb(0xb5, 0xb5, 0xff),
            ..style
        }
    } else {
        style
    };
    paint::sai_box(ui.painter(), rect, &style);
    (resp, if enabled { t::DARK_GLYPH } else { t::OFF_GLYPH })
}

/// A flat light button (black glyph); `selected` draws it pressed.
pub fn flat_button(ui: &mut Ui, rect: Rect, selected: bool, id: Id) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    let style = if selected || resp.is_pointer_button_down_on() {
        paint::SELECTED
    } else {
        paint::FLAT
    };
    paint::sai_box(ui.painter(), rect, &style);
    resp
}

/// An icon on a dark button.
pub fn dark_icon_button(
    ui: &mut Ui,
    icons: &Icons,
    rect: Rect,
    icon: Icon,
    enabled: bool,
    id: Id,
) -> Response {
    let (resp, glyph) = dark_button(ui, rect, enabled, id);
    icons.draw_in(ui.painter(), icon, rect, glyph);
    resp
}

/// Dark-button glyphs drawn in code.
#[derive(Clone, Copy)]
pub enum Glyph {
    Minus,
    Plus,
    Square,
}

pub fn dark_glyph_button(ui: &mut Ui, rect: Rect, glyph: Glyph, enabled: bool, id: Id) -> Response {
    let (resp, c) = dark_button(ui, rect, enabled, id);
    let p = ui.painter();
    let ctr = rect.center();
    let (cx, cy) = (ctr.x.floor(), ctr.y.floor());
    match glyph {
        // 11×3 bar, 11×11 plus with 3-px strokes, 7×7 square (SAI 100 %)
        Glyph::Minus => px(p, cx - 5.0, cy - 1.0, 11.0, 3.0, c),
        Glyph::Plus => {
            px(p, cx - 5.0, cy - 1.0, 11.0, 3.0, c);
            px(p, cx - 1.0, cy - 5.0, 3.0, 11.0, c);
        }
        Glyph::Square => px(p, cx - 3.0, cy - 3.0, 7.0, 7.0, c),
    }
    resp
}

/// One entry of a drop-down list.
#[derive(Clone, Debug, PartialEq)]
pub enum DropItem {
    Text(String),
    Disabled(String),
    Sep,
}

/// A combo box showing `text`; clicking it opens the drop-down list of
/// `items` under it. Returns the index of a chosen item.
#[allow(clippy::too_many_arguments)]
pub fn combo(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    text: &str,
    items: &[DropItem],
    selected: Option<usize>,
    enabled: bool,
    m: &Metrics,
) -> Option<usize> {
    combo_lazy(ui, rect, id, text, || (items, selected), enabled, m).map(|(row, _)| row)
}

/// The label is independent of the open list. Build the rows and resolve
/// the current index together, only when the popup actually needs them.
/// Return the same list with the chosen index so an asset's kind and name
/// are looked up against exactly the rows the user saw.
pub(crate) fn combo_lazy<I: AsRef<[DropItem]>>(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    text: &str,
    list: impl FnOnce() -> (I, Option<usize>),
    enabled: bool,
    m: &Metrics,
) -> Option<(usize, I)> {
    let ctx = ui.ctx().clone();
    let open_id = id.with("open");
    let open: bool = ctx.data(|d| d.get_temp(open_id)).unwrap_or(false);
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
    paint::sai_box(p, rect, &paint::SUNKEN);
    if open {
        paint::focus_frame(p, rect);
    }
    // drop button: 15×15 at 100 %, 1 px in from the box's inner ring
    let bs = (rect.height() - 4.0).round();
    let b = r(rect.max.x - 2.0 - bs, rect.min.y + 2.0, bs, bs);
    let style = if !enabled {
        paint::DARK_OFF
    } else if open {
        BoxStyle {
            edge: Color32::from_rgb(0x61, 0x61, 0xff),
            fill: Color32::from_rgb(0xb5, 0xb5, 0xff),
            ..paint::DARK
        }
    } else {
        paint::DARK
    };
    paint::sai_box(p, b, &style);
    paint::tri_down(
        p,
        b.center(),
        5.0,
        if enabled { Color32::WHITE } else { t::PANEL },
    );
    let tc = if !enabled {
        t::TEXT_DISABLED
    } else if open {
        Color32::from_rgb(0x40, 0x20, 0xc0)
    } else {
        t::TEXT
    };
    let clip = p.with_clip_rect(Rect::from_min_max(
        rect.min,
        pos2(b.min.x - 1.0, rect.max.y),
    ));
    paint::text_at(
        &clip,
        rect.min.x + 5.0 * m.scale.min(1.25),
        rect.center().y,
        text,
        m.font,
        tc,
    );
    if resp.clicked() {
        ctx.data_mut(|d| d.insert_temp(open_id, !open));
    }
    if !open {
        return None;
    }
    let (items, selected) = list();
    let chosen = drop_list(&ctx, id, rect, items.as_ref(), selected, m);
    if chosen.is_some() {
        ctx.data_mut(|d| d.insert_temp(open_id, false));
    }
    chosen.map(|row| (row, items))
}

#[test]
fn closed_combo_never_builds_the_popup() {
    let ctx = Context::default();
    let id = Id::unique("lazy-combo-test");
    let mut builds = 0;
    for open in [false, false, true, false] {
        ctx.data_mut(|d| d.insert_temp(id.with("open"), open));
        ctx.run_ui(Default::default(), |ui| {
            let _ = combo_lazy(
                ui,
                r(0., 0., 110., 20.),
                id,
                "a",
                || {
                    builds += 1;
                    ([DropItem::Text("a".into())], Some(0))
                },
                true,
                &Metrics::default(),
            );
        })
        .drop_without_applying_deltas();
    }
    assert_eq!(builds, 1);
}

/// The open drop-down list under `anchor`; closes on a click outside.
pub(crate) fn drop_list(
    ctx: &Context,
    id: Id,
    anchor: Rect,
    items: &[DropItem],
    selected: Option<usize>,
    m: &Metrics,
) -> Option<usize> {
    let open_id = id.with("open");
    let item_h = (20.0 * m.scale).round();
    let sep_h = (9.0 * m.scale).round();
    let total: f32 = items
        .iter()
        .map(|i| if *i == DropItem::Sep { sep_h } else { item_h })
        .sum::<f32>();
    // long lists (SAI's texture folders hold hundreds of files) scroll:
    // at most 20 rows show at a time
    let screen = ctx.content_rect();
    let page = total
        .min(item_h * 20.0)
        .min(screen.height() - 8.0)
        .max(item_h);
    let h = page + 4.0;
    let scroll_id = id.with("scroll");
    let mut offset: f32 = ctx.data(|d| d.get_temp(scroll_id)).unwrap_or_else(|| {
        // first frame of the list: show the selected item
        let at: f32 = items
            .iter()
            .take(selected.unwrap_or(0))
            .map(|i| if *i == DropItem::Sep { sep_h } else { item_h })
            .sum();
        at - page / 2.0
    });
    let max_offset = (total - page).max(0.0);
    offset = offset.clamp(0.0, max_offset);
    let mut top = anchor.max.y - 1.0;
    if top + h > screen.max.y {
        top = (anchor.min.y - h + 1.0).max(screen.min.y);
    }
    let rect = r(anchor.min.x, top, anchor.width(), h);
    let sb_w = m.scroll_w;
    let pointer = ctx.pointer_hover_pos();
    let released = ctx.input(|i| i.pointer.primary_released());
    let pressed = ctx.input(|i| i.pointer.primary_pressed());
    let mut chosen = None;
    egui::Area::new(id.with("list"))
        .order(Order::Tooltip)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.allocate_rect(rect.expand2(vec2(0.0, 0.0)), Sense::click());
            let p = ui.painter().clone();
            paint::shadow(&p, rect);
            paint::sai_box(
                &p,
                rect,
                &BoxStyle {
                    edge: Color32::from_rgb(0x5f, 0x91, 0xde),
                    fill: Color32::WHITE,
                    inner: Some(Color32::from_rgb(0xd9, 0xe8, 0xf8)),
                    c00: Color32::from_rgb(0xc8, 0xd8, 0xf0),
                    c10: Color32::from_rgb(0x8c, 0xb0, 0xe6),
                    c11: Color32::from_rgb(0xb8, 0xcf, 0xf0),
                },
            );
            // the list's scroll bar is always shown (disabled when all fits)
            let sb = r(
                rect.max.x - 2.0 - sb_w,
                rect.min.y + 2.0,
                sb_w,
                rect.height() - 4.0,
            );
            if max_offset > 0.0 {
                if pointer.is_some_and(|q| rect.contains(q)) {
                    let wheel = ui.input(|i| i.smooth_scroll_delta.y);
                    offset = (offset - wheel).clamp(0.0, max_offset);
                }
                if let Some(v) = scroll_bar(ui, sb, id.with("sb"), true, total, page, offset) {
                    offset = v.clamp(0.0, max_offset);
                }
            } else {
                scroll_bar_off(ui.painter(), sb, true);
            }
            let p = &ui.painter().with_clip_rect(Rect::from_min_max(
                pos2(rect.min.x, rect.min.y + 2.0),
                pos2(rect.max.x, rect.max.y - 2.0),
            ));
            let mut y = rect.min.y + 2.0 - offset;
            let content_w = sb.min.x - rect.min.x - 3.0;
            for (i, it) in items.iter().enumerate() {
                match it {
                    DropItem::Sep => {
                        px(
                            p,
                            rect.min.x + 2.0,
                            (y + sep_h / 2.0).floor(),
                            content_w,
                            1.0,
                            t::MENU_SEP,
                        );
                        y += sep_h;
                    }
                    DropItem::Disabled(s) => {
                        paint::text_at(
                            p,
                            rect.min.x + (11.0 * m.scale).round(),
                            y + item_h / 2.0,
                            s,
                            m.font,
                            t::TEXT_DISABLED,
                        );
                        y += item_h;
                    }
                    DropItem::Text(s) => {
                        let row = r(rect.min.x + 2.0, y, content_w, item_h);
                        if row.max.y < rect.min.y || row.min.y > rect.max.y {
                            y += item_h;
                            continue;
                        }
                        let hovered = pointer
                            .is_some_and(|p| row.contains(p) && rect.shrink(2.0).contains(p));
                        if hovered
                            || (selected == Some(i) && pointer.is_none_or(|p| !rect.contains(p)))
                        {
                            paint::sai_box(
                                p,
                                row.shrink2(vec2(0.0, 0.5)).round_ui(),
                                &paint::SELECTED,
                            );
                        }
                        paint::text_at(
                            p,
                            rect.min.x + (11.0 * m.scale).round(),
                            row.center().y,
                            s,
                            m.font,
                            t::TEXT,
                        );
                        if hovered && released {
                            chosen = Some(i);
                        }
                        y += item_h;
                    }
                }
            }
        });
    ctx.data_mut(|d| d.insert_temp(scroll_id, offset));
    if pressed
        && let Some(pos) = pointer
        && !rect.contains(pos)
        && !anchor.contains(pos)
    {
        ctx.data_mut(|d| d.insert_temp(open_id, false));
    }
    if chosen.is_some() || !ctx.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false)) {
        // closed: the next opening scrolls to its selection again
        ctx.data_mut(|d| d.remove::<f32>(scroll_id));
    }
    chosen
}

trait RoundUi {
    fn round_ui(self) -> Rect;
}

impl RoundUi for Rect {
    fn round_ui(self) -> Rect {
        paint::snap(self)
    }
}

/// A scroll bar that cannot scroll: light buttons, no thumb.
pub fn scroll_bar_off(p: &egui::Painter, rect: Rect, vertical: bool) {
    let rect = paint::snap(rect);
    paint::fill(p, rect, t::PANEL);
    let s = if vertical {
        rect.width()
    } else {
        rect.height()
    };
    let (a, b, track) = if vertical {
        (
            r(rect.min.x, rect.min.y, s, s),
            r(rect.min.x, rect.max.y - s, s, s),
            Rect::from_min_max(
                pos2(rect.min.x + 1.0, rect.min.y + s + 1.0),
                pos2(rect.max.x - 1.0, rect.max.y - s - 1.0),
            ),
        )
    } else {
        (
            r(rect.min.x, rect.min.y, s, s),
            r(rect.max.x - s, rect.min.y, s, s),
            Rect::from_min_max(
                pos2(rect.min.x + s + 1.0, rect.min.y + 1.0),
                pos2(rect.max.x - s - 1.0, rect.max.y - 1.0),
            ),
        )
    };
    paint::fill(p, track, t::SCROLL_TRACK_OFF);
    for (btn, first) in [(a, true), (b, false)] {
        paint::sai_box(p, btn, &paint::DARK_OFF);
        arrow(p, btn, vertical, first, t::PANEL);
    }
}

fn arrow(p: &egui::Painter, btn: Rect, vertical: bool, first: bool, c: Color32) {
    let ctr = pos2(btn.center().x.floor() + 0.5, btn.center().y.floor() + 0.5);
    match (vertical, first) {
        (true, true) => paint::tri_up(p, ctr, 5.0, c),
        (true, false) => paint::tri_down(p, ctr, 5.0, c),
        (false, true) => paint::tri_left(p, ctr, 5.0, c),
        (false, false) => paint::tri_right(p, ctr, 5.0, c),
    }
}

/// A scroll bar over `total` units showing `page` of them from `value`.
/// Returns the new value when the user scrolls.
pub fn scroll_bar(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    vertical: bool,
    total: f32,
    page: f32,
    value: f32,
) -> Option<f32> {
    let rect = paint::snap(rect);
    let p = ui.painter().clone();
    if total <= page + 0.5 {
        scroll_bar_off(&p, rect, vertical);
        return None;
    }
    paint::fill(&p, rect, t::PANEL);
    let s = if vertical {
        rect.width()
    } else {
        rect.height()
    };
    let len = if vertical {
        rect.height()
    } else {
        rect.width()
    };
    let (a, b) = if vertical {
        (
            r(rect.min.x, rect.min.y, s, s),
            r(rect.min.x, rect.max.y - s, s, s),
        )
    } else {
        (
            r(rect.min.x, rect.min.y, s, s),
            r(rect.max.x - s, rect.min.y, s, s),
        )
    };
    let track_len = len - 2.0 * s;
    if track_len < s {
        // too short for arrows and a thumb
        scroll_bar_off(&p, rect, vertical);
        return None;
    }
    let track = if vertical {
        r(rect.min.x, rect.min.y + s, s, track_len)
    } else {
        r(rect.min.x + s, rect.min.y, track_len, s)
    };
    paint::fill(&p, track.shrink(1.0), t::SCROLL_TRACK);
    let thumb_len = (track_len * page / total).clamp(s, track_len);
    let span = (track_len - thumb_len).max(1.0);
    let max_value = total - page;
    let at = (value / max_value).clamp(0.0, 1.0) * span;
    let thumb = if vertical {
        r(rect.min.x, track.min.y + at.round(), s, thumb_len.round())
    } else {
        r(track.min.x + at.round(), rect.min.y, thumb_len.round(), s)
    };
    let mut out = None;
    let step = page * 0.1;
    for (btn, first) in [(a, true), (b, false)] {
        let resp = ui.interact(btn, id.with(first), Sense::click());
        paint::sai_box(&p, btn, &paint::DARK);
        arrow(&p, btn, vertical, first, t::PANEL);
        if resp.clicked() {
            out = Some((value + if first { -step } else { step }).clamp(0.0, max_value));
        }
    }
    let tr = ui.interact(track, id.with("track"), Sense::click());
    if tr.clicked()
        && let Some(pos) = tr.interact_pointer_pos()
    {
        let before = if vertical {
            pos.y < thumb.min.y
        } else {
            pos.x < thumb.min.x
        };
        out = Some((value + if before { -page } else { page }).clamp(0.0, max_value));
    }
    let th = ui.interact(thumb, id.with("thumb"), Sense::drag());
    if th.dragged() {
        let d = if vertical {
            th.drag_delta().y
        } else {
            th.drag_delta().x
        };
        out = Some((value + d / span * max_value).clamp(0.0, max_value));
    }
    paint::sai_box(&p, thumb, &paint::DARK);
    out
}

/// A splitter grip: dark rounded bar `len × thick` centred on `c`.
pub fn grip(p: &egui::Painter, c: Pos2, vertical: bool, m: &Metrics) {
    let (w, h) = if vertical {
        (m.grip_thick, m.grip_len)
    } else {
        (m.grip_len, m.grip_thick)
    };
    let rect = r((c.x - w / 2.0).round(), (c.y - h / 2.0).round(), w, h);
    paint::fill(p, rect, t::DARK_EDGE);
    let inner = if vertical {
        r(
            rect.min.x + 1.0,
            rect.min.y + 1.0,
            (w - 2.0).max(1.0),
            h - 2.0,
        )
    } else {
        r(
            rect.min.x + 1.0,
            rect.min.y + 1.0,
            w - 2.0,
            (h - 2.0).max(1.0),
        )
    };
    paint::fill(p, inner, t::DARK_FILL);
    // rounded ends
    let soft = Color32::from_rgb(0xc6, 0xc6, 0xc6);
    if vertical {
        px(p, rect.min.x, rect.min.y, 1.0, 1.0, soft);
        px(p, rect.max.x - 1.0, rect.min.y, 1.0, 1.0, soft);
        px(p, rect.min.x, rect.max.y - 1.0, 1.0, 1.0, soft);
        px(p, rect.max.x - 1.0, rect.max.y - 1.0, 1.0, 1.0, soft);
    } else {
        px(p, rect.min.x, rect.min.y, 1.0, 1.0, soft);
        px(p, rect.min.x, rect.max.y - 1.0, 1.0, 1.0, soft);
        px(p, rect.max.x - 1.0, rect.min.y, 1.0, 1.0, soft);
        px(p, rect.max.x - 1.0, rect.max.y - 1.0, 1.0, 1.0, soft);
    }
}

/// A draggable splitter line; returns the drag delta along its normal.
pub fn splitter(ui: &mut Ui, line: Rect, id: Id, vertical: bool, m: &Metrics) -> f32 {
    let hit = if vertical {
        line.expand2(vec2(3.0, 0.0))
    } else {
        line.expand2(vec2(0.0, 3.0))
    };
    let resp = ui.interact(hit, id, Sense::drag());
    let p = ui.painter();
    paint::fill(p, line, t::SEPARATOR);
    let c = line.center();
    // the grip interrupts the line with 3 px of space on each side
    let gap = if vertical {
        r(
            line.min.x - 1.0,
            c.y - m.grip_len / 2.0 - 3.0,
            line.width() + 2.0,
            m.grip_len + 6.0,
        )
    } else {
        r(
            c.x - m.grip_len / 2.0 - 3.0,
            line.min.y - 1.0,
            m.grip_len + 6.0,
            line.height() + 2.0,
        )
    };
    paint::fill(p, gap, t::PANEL);
    grip(p, c, vertical, m);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(if vertical {
            CursorIcon::ResizeHorizontal
        } else {
            CursorIcon::ResizeVertical
        });
    }
    if resp.dragged() {
        if vertical {
            resp.drag_delta().x
        } else {
            resp.drag_delta().y
        }
    } else {
        0.0
    }
}

/// Presses on value bars so far, kept in egui's memory.
fn bar_presses() -> Id {
    Id::unique("sumi-bar-presses")
}

/// The undo-merge key for the drag in progress on a [`value_bar`]: `key`
/// names what the bar changes, the drag's number is mixed in. Without it, a
/// second drag of the same bar would join the first one's undo step, and one
/// undo would throw away both.
pub fn drag_key(ctx: &egui::Context, key: u64) -> u64 {
    let drag = ctx.data(|d| d.get_temp::<u64>(bar_presses()).unwrap_or(0));
    key ^ drag.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// SAI's value bar: a sunken box filled with grey in proportion to the
/// value, the number right-aligned. Pressing or dragging sets the value
/// from the pointer's position. Returns the new fraction (0..=1).
pub fn value_bar(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    frac: f32,
    text: &str,
    enabled: bool,
    m: &Metrics,
) -> Option<f32> {
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    // counted when the button goes down, so that a drag keeps its number
    if (resp.is_pointer_button_down_on() || resp.clicked()) && ui.input(|i| i.pointer.any_pressed())
    {
        ui.data_mut(|d| *d.get_temp_mut_or_default::<u64>(bar_presses()) += 1);
    }
    let p = ui.painter();
    let style = if enabled {
        paint::SUNKEN
    } else {
        BoxStyle {
            edge: Color32::from_gray(0xda),
            c00: Color32::from_gray(0xee),
            c10: Color32::from_gray(0xe0),
            c11: Color32::from_gray(0xee),
            ..paint::SUNKEN
        }
    };
    paint::sai_box(p, rect, &style);
    let inner = paint::snap(rect.shrink(2.0));
    let fill_w = (inner.width() * frac.clamp(0.0, 1.0)).round();
    let fill = if enabled {
        Color32::from_gray(0xc0)
    } else {
        Color32::from_gray(0xe0)
    };
    px(p, inner.min.x, inner.min.y, fill_w, inner.height(), fill);
    let tc = if enabled { t::TEXT } else { t::TEXT_DISABLED };
    let tw = paint::text_width(ui.ctx(), text, m.font);
    paint::text_at(
        p,
        inner.max.x - 2.0 - tw,
        inner.center().y,
        text,
        m.font,
        tc,
    );
    if enabled
        && (resp.dragged()
            || resp.drag_started()
            || resp.clicked()
            || resp.is_pointer_button_down_on())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((pos.x - inner.min.x) / inner.width()).clamp(0.0, 1.0));
    }
    None
}

/// The navigator's slider: label left, value right, a 2-px track and a
/// hollow triangle under it. Returns the new fraction when dragged.
pub fn tri_slider(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    label: &str,
    value: &str,
    frac: f32,
    m: &Metrics,
) -> Option<f32> {
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let p = ui.painter();
    let s = m.scale;
    let mut track_y = (rect.min.y + 12.0 * s).round();
    let mut text_cy = (track_y - 1.0 - 5.5 * s).round();
    // Vietnamese writes tones as a dot under the letter (ệ, ị), where the
    // track would hide it: the text and the track move apart for it.
    if crate::i18n::lang() == sumi_core::names::Lang::Vi {
        text_cy -= s.round();
        track_y += (2.0 * s).round();
    }
    let vw = paint::text_width(ui.ctx(), value, m.font);
    // the label gives way to the value, with a letter's gap between them
    let letter = paint::text_width(ui.ctx(), "n", m.font);
    paint::text_fit(
        p,
        rect.min.x,
        text_cy,
        rect.width() - vw - letter,
        label,
        m.font,
        t::TEXT,
    );
    paint::text_at(p, rect.max.x - vw, text_cy, value, m.font, t::TEXT);
    // underline the label as SAI does (the text sits on the track)
    px(
        p,
        rect.min.x,
        track_y,
        rect.width(),
        2.0,
        Color32::from_gray(0x80),
    );
    let x = (rect.min.x + (rect.width() - 1.0) * frac.clamp(0.0, 1.0)).round();
    // the track is cut where the triangle points up
    px(p, x, track_y, 1.0, 2.0, t::PANEL);
    let h = (6.0 * s).round();
    for i in 0..h as i32 {
        let f = i as f32;
        let y = track_y + 2.0 + f;
        if i == h as i32 - 1 {
            px(p, x - f, y, 2.0 * f + 1.0, 1.0, Color32::BLACK);
        } else {
            px(p, x - f, y, 1.0, 1.0, Color32::BLACK);
            px(p, x + f, y, 1.0, 1.0, Color32::BLACK);
            if f >= 2.0 {
                px(p, x - f + 1.0, y, 1.0, 1.0, Color32::from_gray(0xba));
                px(p, x + f - 1.0, y, 1.0, 1.0, Color32::from_gray(0xba));
            }
        }
    }
    if (resp.dragged() || resp.is_pointer_button_down_on())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0));
    }
    None
}

/// A 15-px check box (sunken white box, black tick). Returns true when
/// clicked; `rect` is the whole clickable area (box and label).
pub fn check_box(
    ui: &mut Ui,
    at: Pos2,
    label: &str,
    on: bool,
    enabled: bool,
    id: Id,
    m: &Metrics,
) -> (Response, f32) {
    let (resp, size) = check_box_lines(ui, at, label, on, enabled, id, m, f32::INFINITY, 1);
    (resp, size.x)
}

/// The room a label starting at `x` has: `max_w`, at most up to the clip
/// edge.
fn label_room(ui: &Ui, x: f32, max_w: f32) -> f32 {
    max_w.min(ui.clip_rect().max.x - x.round())
}

/// The size of a check box or toggle label: on one line, or wrapped onto
/// up to `lines` lines within `room` (see [`paint::text_wrap`]). A label
/// cut at `room` takes only `room`, so it cannot reach under the widget
/// next to it and take its clicks.
fn label_size(ui: &Ui, label: &str, room: f32, lines: usize, m: &Metrics) -> Vec2 {
    if lines <= 1 {
        let width = paint::text_width(ui.ctx(), label, m.font);
        vec2(width.min(room.max(0.0)), 0.0)
    } else {
        paint::wrapped_size(ui.ctx(), label, m.font, room, lines)
    }
}

/// [`check_box`] whose label wraps onto up to `lines` lines within `max_w`
/// (and the clip edge) instead of being cut. Returns the size taken, so a
/// flowing layout puts the next row under it.
#[allow(clippy::too_many_arguments)]
pub fn check_box_lines(
    ui: &mut Ui,
    at: Pos2,
    label: &str,
    on: bool,
    enabled: bool,
    id: Id,
    m: &Metrics,
    max_w: f32,
    lines: usize,
) -> (Response, Vec2) {
    let s = (15.0 * m.scale).round();
    let gap = (4.0 * m.scale).round();
    let room = label_room(ui, at.x + s + gap, max_w);
    let ls = label_size(ui, label, room, lines, m);
    let rect = r(at.x, at.y, s + gap + ls.x, s.max(ls.y));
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
    let b = r(at.x, at.y, s, s);
    let style = if enabled {
        paint::SUNKEN
    } else {
        BoxStyle {
            edge: Color32::from_gray(0xda),
            ..paint::SUNKEN
        }
    };
    paint::sai_box(p, b, &style);
    let tc = if enabled { t::TEXT } else { t::TEXT_DISABLED };
    if on {
        let o = pos2((b.center().x - 7.0).round(), (b.center().y - 7.0).round());
        for (dx, dy) in [
            (3, 6),
            (4, 7),
            (5, 8),
            (6, 7),
            (7, 6),
            (8, 5),
            (9, 4),
            (10, 3),
        ] {
            px(p, o.x + dx as f32, o.y + dy as f32, 1.0, 2.0, tc);
        }
    }
    // wrapped, or cut with "…" at the panel's edge, rather than running
    // into the next one
    paint::text_wrap(
        p,
        b.max.x + gap,
        b.center().y,
        room,
        label,
        m.font,
        tc,
        lines,
    );
    (resp, rect.size())
}

/// SAI's round toggle (指定为选区样本): a 15-px circle with a dot when on.
/// Its label wraps like [`check_box_lines`].
#[allow(clippy::too_many_arguments)]
pub fn round_toggle_lines(
    ui: &mut Ui,
    at: Pos2,
    label: &str,
    on: bool,
    id: Id,
    m: &Metrics,
    max_w: f32,
    lines: usize,
) -> (Response, Vec2) {
    let s = (15.0 * m.scale).round();
    let gap = (4.0 * m.scale).round();
    let room = label_room(ui, at.x + s + gap, max_w);
    let ls = label_size(ui, label, room, lines, m);
    let rect = r(at.x, at.y, s + gap + ls.x, s.max(ls.y));
    let resp = ui.interact(rect, id, Sense::click());
    let p = ui.painter();
    let c = pos2(at.x + s / 2.0, at.y + s / 2.0);
    p.circle_filled(c, s / 2.0 - 0.5, Color32::WHITE);
    p.circle_stroke(
        c,
        s / 2.0 - 0.5,
        egui::Stroke::new(1.0, Color32::from_gray(0x8e)),
    );
    if on {
        p.circle_filled(c, (s / 5.0).round(), Color32::BLACK);
    }
    paint::text_wrap(p, at.x + s + gap, c.y, room, label, m.font, t::TEXT, lines);
    (resp, rect.size())
}

/// A brown collapsible section title (特殊效果). Returns true when clicked.
pub fn section_header(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    open: bool,
    id: Id,
    m: &Metrics,
) -> bool {
    let resp = ui.interact(rect, id, Sense::click());
    let p = ui.painter();
    let brown = Color32::from_rgb(0x80, 0x40, 0x20);
    let tx = rect.min.x + (2.0 * m.scale).round();
    let cy = rect.center().y;
    if open {
        paint::tri_down(p, pos2(tx + 4.5, cy), 9.0, brown);
    } else {
        paint::tri_right(p, pos2(tx + 2.5, cy), 9.0, brown);
    }
    paint::text_at(p, tx + (10.0 * m.scale).round(), cy, label, m.font, brown);
    resp.clicked()
}

/// A borderless icon button (the layer box's buttons); disabled icons are
/// drawn at a quarter strength, as SAI does.
pub fn bare_icon_button(
    ui: &mut Ui,
    icons: &Icons,
    rect: Rect,
    icon: Icon,
    enabled: bool,
    id: Id,
) -> Response {
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if enabled && resp.is_pointer_button_down_on() {
        paint::sai_box(ui.painter(), rect, &paint::SELECTED);
    }
    let tint = if enabled {
        Color32::WHITE
    } else {
        Color32::from_white_alpha(64)
    };
    icons.draw_in(ui.painter(), icon, rect, tint);
    resp
}

/// A flat 19-px toggle with an icon (lock buttons).
pub fn flat_icon_toggle(
    ui: &mut Ui,
    icons: &Icons,
    rect: Rect,
    icon: Icon,
    on: bool,
    id: Id,
) -> Response {
    let resp = flat_button(ui, rect, on, id);
    icons.draw_in(ui.painter(), icon, rect, Color32::WHITE);
    resp
}

#[cfg(test)]
mod value_bar_tests {
    use super::*;

    /// One undo-merge key per drag: the same while the button is down, a new
    /// one for the next press.
    #[test]
    fn each_drag_has_its_own_undo_key() {
        let ctx = egui::Context::default();
        let m = Metrics::default();
        let at = pos2(60.0, 10.0);
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))),
                events,
                ..Default::default()
            };
            let mut key = None;
            let _ = ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 20.0));
                if value_bar(ui, rect, Id::unique("bar"), 0.5, "", true, &m).is_some() {
                    key = Some(drag_key(ui.ctx(), 7));
                }
            });
            key
        };
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let moved = |x| egui::Event::PointerMoved(pos2(x, 10.0));
        frame(vec![moved(60.0)]);
        let first = frame(vec![button(true)]).expect("pressed");
        assert_eq!(frame(vec![moved(80.0)]), Some(first));
        frame(vec![button(false)]);
        assert_eq!(frame(vec![]), None);
        let second = frame(vec![moved(60.0), button(true)]).expect("pressed again");
        assert_ne!(first, second);
        assert_eq!(frame(vec![moved(30.0)]), Some(second));
    }
}
