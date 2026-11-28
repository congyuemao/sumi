//! Pixel-exact drawing helpers for SAI's look.
//!
//! Everything is drawn in physical pixels on integer coordinates, so filled
//! rectangles come out crisp. SAI's "rounded" boxes are 1-px frames whose
//! corners use three in-between colours (the corner pixel, its two edge
//! neighbours and the pixel diagonally inside); [`BoxStyle`] carries them.

use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Vec2, pos2, vec2};

use super::theme as t;

/// Fill an integer pixel rectangle `x, y, w, h`.
pub fn px(p: &Painter, x: f32, y: f32, w: f32, h: f32, c: Color32) {
    if w > 0.0 && h > 0.0 {
        p.rect_filled(Rect::from_min_size(pos2(x, y), vec2(w, h)), 0.0, c);
    }
}

pub fn fill(p: &Painter, r: Rect, c: Color32) {
    p.rect_filled(r, 0.0, c);
}

/// Snap a rectangle to whole pixels.
pub fn snap(r: Rect) -> Rect {
    Rect::from_min_max(r.min.round(), r.max.round())
}

/// A SAI box: 1-px edge with soft corners, an optional 1-px inner ring and
/// a fill.
#[derive(Clone, Copy, Debug)]
pub struct BoxStyle {
    pub edge: Color32,
    pub fill: Color32,
    pub inner: Option<Color32>,
    /// Corner pixel, its edge neighbours, the pixel diagonally inside.
    pub c00: Color32,
    pub c10: Color32,
    pub c11: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Dark grey button (quick bar, scroll bar arrows and thumbs).
pub const DARK: BoxStyle = BoxStyle {
    edge: t::DARK_EDGE,
    fill: t::DARK_FILL,
    inner: None,
    c00: rgb(0xc6c6c6),
    c10: rgb(0x7d7d7d),
    c11: rgb(0x8c8c8c),
};
/// The same, disabled.
pub const DARK_OFF: BoxStyle = BoxStyle {
    edge: t::OFF_EDGE,
    fill: t::OFF_FILL,
    inner: None,
    c00: rgb(0xe8e8e8),
    c10: rgb(0xc9c9c9),
    c11: rgb(0xcecece),
};
/// Flat light button.
pub const FLAT: BoxStyle = BoxStyle {
    edge: t::FLAT_EDGE,
    fill: t::PANEL,
    inner: None,
    c00: rgb(0xf4f4f4),
    c10: rgb(0xe8e8e8),
    c11: rgb(0xeeeeee),
};
/// Pressed / selected flat button and the selected view tab.
pub const SELECTED: BoxStyle = BoxStyle {
    edge: t::SEL_EDGE,
    fill: t::SEL_FILL,
    inner: Some(t::SEL_INNER),
    c00: rgb(0xdfdff9),
    c10: rgb(0x8e8eff),
    c11: rgb(0xa6a6ff),
};
/// Sunken white box (combo box, check box, progress box with `fill`
/// changed).
pub const SUNKEN: BoxStyle = BoxStyle {
    edge: t::BOX_EDGE,
    fill: t::BOX_FILL,
    inner: Some(t::PANEL),
    c00: rgb(0xd8d8d8),
    c10: rgb(0xb4b4b4),
    c11: rgb(0xdedede),
};
/// The highlighted menu item.
pub const MENU_HL: BoxStyle = BoxStyle {
    edge: t::MENU_HL_EDGE,
    fill: t::MENU_HL_FILL,
    inner: Some(t::MENU_HL_INNER),
    c00: rgb(0xdfdff9),
    c10: rgb(0x8e8eff),
    c11: rgb(0xa6a6ff),
};
/// The open menu-bar title.
pub const BAR_HL: BoxStyle = BoxStyle {
    edge: t::BAR_HL_EDGE,
    fill: t::BAR_HL_FILL,
    inner: Some(t::BAR_HL_INNER),
    c00: rgb(0xd5e8fa),
    c10: rgb(0x7ac0ff),
    c11: rgb(0x9cd0ff),
};

/// Draw a [`BoxStyle`] box on the pixel rectangle `r` (snapped).
pub fn sai_box(p: &Painter, r: Rect, s: &BoxStyle) {
    let r = snap(r);
    drawn_box(p, r);
    let (x0, y0, w, h) = (r.min.x, r.min.y, r.width(), r.height());
    if w < 4.0 || h < 4.0 {
        fill(p, r, s.edge);
        return;
    }
    let (x1, y1) = (x0 + w - 1.0, y0 + h - 1.0);
    // fill, inner ring
    px(
        p,
        x0 + 1.0,
        y0 + 1.0,
        w - 2.0,
        h - 2.0,
        s.inner.unwrap_or(s.fill),
    );
    if s.inner.is_some() {
        px(p, x0 + 2.0, y0 + 2.0, w - 4.0, h - 4.0, s.fill);
    }
    // edges without the two pixels at each end
    px(p, x0 + 2.0, y0, w - 4.0, 1.0, s.edge);
    px(p, x0 + 2.0, y1, w - 4.0, 1.0, s.edge);
    px(p, x0, y0 + 2.0, 1.0, h - 4.0, s.edge);
    px(p, x1, y0 + 2.0, 1.0, h - 4.0, s.edge);
    // corners
    for (cx, cy, dx, dy) in [
        (x0, y0, 1.0, 1.0),
        (x1, y0, -1.0, 1.0),
        (x0, y1, 1.0, -1.0),
        (x1, y1, -1.0, -1.0),
    ] {
        px(p, cx, cy, 1.0, 1.0, s.c00);
        px(p, cx + dx, cy, 1.0, 1.0, s.c10);
        px(p, cx, cy + dy, 1.0, 1.0, s.c10);
        px(p, cx + dx, cy + dy, 1.0, 1.0, s.c11);
    }
}

/// A square-cornered 1-px frame.
pub fn frame(p: &Painter, r: Rect, c: Color32) {
    let r = snap(r);
    let (x, y, w, h) = (r.min.x, r.min.y, r.width(), r.height());
    px(p, x, y, w, 1.0, c);
    px(p, x, y + h - 1.0, w, 1.0, c);
    px(p, x, y, 1.0, h, c);
    px(p, x + w - 1.0, y, 1.0, h, c);
}

/// SAI's 5-px drop shadow right of and below `r` (starting 5 px in from
/// the top / left end).
pub fn shadow(p: &Painter, r: Rect) {
    let r = snap(r);
    for (i, a) in t::SHADOW_ALPHA.iter().enumerate() {
        let c = Color32::from_black_alpha(*a);
        let i = i as f32;
        // right strip: column i, from 5 px below the top down to row i
        // below the bottom edge
        px(p, r.max.x + i, r.min.y + 5.0 + i, 1.0, r.height() - 5.0, c);
        // bottom strip: row i, from 5 px in up to the right strip
        px(p, r.min.x + 5.0 + i, r.max.y + i, r.width() - 5.0, 1.0, c);
    }
}

/// The orange keyboard-focus frame (1-px edge, 2 soft inner rings).
pub fn focus_frame(p: &Painter, r: Rect) {
    let r = snap(r);
    frame(p, r, t::FOCUS);
    frame(p, r.shrink(1.0), t::FOCUS_IN1);
    frame(p, r.shrink(2.0), t::FOCUS_IN2);
}

/// Pixel triangle pointing down, `w` wide at the top (odd), centred on `c`.
pub fn tri_down(p: &Painter, c: Pos2, w: f32, col: Color32) {
    let rows = (w / 2.0).ceil();
    let x0 = (c.x - w / 2.0).round();
    let y0 = (c.y - rows / 2.0).round();
    for i in 0..rows as i32 {
        let i = i as f32;
        px(p, x0 + i, y0 + i, w - 2.0 * i, 1.0, col);
    }
}

pub fn tri_up(p: &Painter, c: Pos2, w: f32, col: Color32) {
    let rows = (w / 2.0).ceil();
    let x0 = (c.x - w / 2.0).round();
    let y1 = (c.y + rows / 2.0).round() - 1.0;
    for i in 0..rows as i32 {
        let i = i as f32;
        px(p, x0 + i, y1 - i, w - 2.0 * i, 1.0, col);
    }
}

/// Pixel triangle pointing right, `h` tall at its base (odd).
pub fn tri_right(p: &Painter, c: Pos2, h: f32, col: Color32) {
    let cols = (h / 2.0).ceil();
    let x0 = (c.x - cols / 2.0).round();
    let y0 = (c.y - h / 2.0).round();
    for i in 0..cols as i32 {
        let i = i as f32;
        px(p, x0 + i, y0 + i, 1.0, h - 2.0 * i, col);
    }
}

pub fn tri_left(p: &Painter, c: Pos2, h: f32, col: Color32) {
    let cols = (h / 2.0).ceil();
    let x1 = (c.x + cols / 2.0).round() - 1.0;
    let y0 = (c.y - h / 2.0).round();
    for i in 0..cols as i32 {
        let i = i as f32;
        px(p, x1 - i, y0 + i, 1.0, h - 2.0 * i, col);
    }
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Bold text (title bars) drawn twice, 1 px apart, so no bold font file
/// has to be loaded.
pub fn bold_text(p: &Painter, pos: Pos2, text: &str, size: f32, c: Color32) -> f32 {
    let g = p.layout_no_wrap(text.to_owned(), font(size), c);
    let w = g.size().x + 1.0;
    drawn(
        p,
        text,
        Rect::from_min_size(pos.round(), g.size() + vec2(1.0, 0.0)),
        Fitted::No,
    );
    p.galley(pos.round(), g.clone(), c);
    p.galley(pos.round() + vec2(1.0, 0.0), g, c);
    w
}

/// Bold `text` centred in `rect` (button labels), fitted to its width.
pub fn bold_text_in(p: &Painter, rect: Rect, text: &str, size: f32, c: Color32) {
    let (g, fitted) = fit(p, text, size, c, rect.width() - 5.0);
    let at = egui::Align2::CENTER_CENTER
        .align_size_within_rect(g.size() + vec2(1.0, 0.0), rect)
        .min
        .round();
    drawn(
        p,
        text,
        Rect::from_min_size(at, g.size() + vec2(1.0, 0.0)),
        fitted,
    );
    p.galley(at, g.clone(), c);
    p.galley(at + vec2(1.0, 0.0), g, c);
}

/// Width of `text` in the UI font.
pub fn text_width(ctx: &egui::Context, text: &str, size: f32) -> f32 {
    ctx.fonts_mut(|f| {
        f.layout_no_wrap(text.to_owned(), font(size), Color32::BLACK)
            .size()
            .x
    })
}

/// Draw `text` with its left edge at `x`, vertically centred on `cy`;
/// returns the drawn width. Text running past the painter's clip edge is
/// fitted (see [`fit`]).
pub fn text_at(p: &Painter, x: f32, cy: f32, text: &str, size: f32, c: Color32) -> f32 {
    let x = x.round();
    let (g, fitted) = fit(p, text, size, c, p.clip_rect().max.x - x);
    let w = g.size().x;
    let pos = pos2(x, (cy - g.size().y / 2.0).round());
    let rect = Rect::from_min_size(pos, g.size());
    p.galley(pos, g, c);
    drawn(p, text, rect, fitted);
    w
}

/// [`text_at`] fitted to `max_w` (a label column, a cell) rather than to
/// the clip edge.
pub fn text_fit(
    p: &Painter,
    x: f32,
    cy: f32,
    max_w: f32,
    text: &str,
    size: f32,
    c: Color32,
) -> f32 {
    let x = x.round();
    let room = max_w.min(p.clip_rect().max.x - x);
    let (g, fitted) = fit(p, text, size, c, room);
    let w = g.size().x;
    let pos = pos2(x, (cy - g.size().y / 2.0).round());
    let rect = Rect::from_min_size(pos, g.size());
    p.galley(pos, g, c);
    drawn(p, text, rect, fitted);
    w
}

/// The most lines a wrapped label takes before it is shrunk or cut.
pub const WRAP_LINES: usize = 3;

fn wrap_job(text: &str, size: f32, c: Color32, max_w: f32, lines: usize) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font(size), c, max_w);
    job.wrap.max_rows = lines;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('…');
    job
}

/// [`fit`] that may use up to `lines` lines: on one line if it fits; else
/// wrapped (at spaces, or between CJK characters); else wrapped up to 12 %
/// smaller; else at that size with the last line cut with "…". A narrow
/// window or a long language then shows the whole text on two or three
/// lines instead of a cut one.
fn fit_lines(
    lay: &mut dyn FnMut(egui::text::LayoutJob) -> std::sync::Arc<egui::Galley>,
    text: &str,
    size: f32,
    c: Color32,
    max_w: f32,
    lines: usize,
) -> (std::sync::Arc<egui::Galley>, Fitted) {
    let one = lay(egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        font(size),
        c,
    ));
    if one.size().x <= max_w + 0.5 || max_w <= 0.0 || lines <= 1 {
        return (one, Fitted::No);
    }
    let mut last = one;
    for (scale, fitted) in [
        (1.0, Fitted::No),
        (0.94, Fitted::Shrunk),
        (MIN_SHRINK, Fitted::Shrunk),
    ] {
        let g = lay(wrap_job(text, size * scale, c, max_w, lines));
        if !g.elided && g.size().x <= max_w + 0.5 {
            return (g, fitted);
        }
        last = g;
    }
    (last, Fitted::Cut)
}

/// Size of `text` laid out as [`text_wrap`] draws it.
pub fn wrapped_size(ctx: &egui::Context, text: &str, size: f32, max_w: f32, lines: usize) -> Vec2 {
    ctx.fonts_mut(|f| {
        fit_lines(
            &mut |job| f.layout_job(job),
            text,
            size,
            Color32::BLACK,
            max_w,
            lines,
        )
        .0
        .size()
    })
}

/// [`text_fit`] that wraps onto up to `lines` lines (see [`fit_lines`])
/// instead of cutting: the first line is vertically centred on `cy`, the
/// others follow below. Returns the size drawn, so a flowing layout can put
/// the next row under it.
#[allow(clippy::too_many_arguments)]
pub fn text_wrap(
    p: &Painter,
    x: f32,
    cy: f32,
    max_w: f32,
    text: &str,
    size: f32,
    c: Color32,
    lines: usize,
) -> Vec2 {
    let x = x.round();
    let room = max_w.min(p.clip_rect().max.x - x);
    let (g, fitted) = if lines <= 1 {
        fit(p, text, size, c, room)
    } else {
        fit_lines(&mut |job| p.layout_job(job), text, size, c, room, lines)
    };
    let rows = g.rows.len().max(1) as f32;
    let row_h = g.size().y / rows;
    let pos = pos2(x, (cy - row_h / 2.0).round());
    let rect = Rect::from_min_size(pos, g.size());
    let out = g.size();
    p.galley(pos, g, c);
    drawn(p, text, rect, fitted);
    out
}

/// The width of a column of labels in front of controls: SAI's width
/// (`base`, measured for Chinese) or, for a longer language, the widest
/// label plus `pad`, at most `max` (labels still too wide are fitted).
pub fn label_column(
    ctx: &egui::Context,
    labels: &[&str],
    size: f32,
    base: f32,
    pad: f32,
    max: f32,
) -> f32 {
    let widest = labels
        .iter()
        .map(|l| text_width(ctx, l, size))
        .fold(0.0, f32::max);
    base.max((widest + pad).ceil()).min(max.max(base))
}

/// How [`fit`] made a text fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fitted {
    /// It fitted as it is.
    #[default]
    No,
    /// Drawn a little smaller.
    Shrunk,
    /// Cut with "…" (the full text shows on hover).
    Cut,
}

/// The smallest size [`fit`] shrinks text to, as a share of its size.
const MIN_SHRINK: f32 = 0.88;

/// Lay out `text` to fit `max_w`: as it is if it fits; else up to 12 %
/// smaller; else at that size, cut with "…". Interface languages longer
/// than Chinese (SAI's sizes are measured for Chinese) degrade this way
/// instead of running into the next control. Text with no room at all
/// (`max_w` ≤ 0, outside the clip) is left alone.
pub fn fit(
    p: &Painter,
    text: &str,
    size: f32,
    c: Color32,
    max_w: f32,
) -> (std::sync::Arc<egui::Galley>, Fitted) {
    let g = p.layout_no_wrap(text.to_owned(), font(size), c);
    if g.size().x <= max_w + 0.5 || max_w <= 0.0 || text.contains('\n') {
        return (g, Fitted::No);
    }
    for scale in [0.94, MIN_SHRINK] {
        let small = p.layout_no_wrap(text.to_owned(), font(size * scale), c);
        if small.size().x <= max_w + 0.5 {
            return (small, Fitted::Shrunk);
        }
    }
    let small = font(size * MIN_SHRINK);
    let chars: Vec<char> = text.chars().collect();
    // the longest prefix that fits with "…" (binary search on chars)
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let s: String = chars[..mid].iter().chain(['…'].iter()).collect();
        if p.layout_no_wrap(s, small.clone(), c).size().x <= max_w + 0.5 {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let s: String = chars[..lo]
        .iter()
        .collect::<String>()
        .trim_end()
        .chars()
        .chain(['…'])
        .collect();
    let g = p.layout_no_wrap(s, small.clone(), c);
    // not even "…" fits: draw nothing rather than spill past the edge
    if g.size().x > max_w + 0.5 {
        return (p.layout_no_wrap(String::new(), small, c), Fitted::Cut);
    }
    (g, Fitted::Cut)
}

/// A text the helpers drew, for the self-test's overflow report.
#[derive(Clone, Debug)]
pub struct Drawn {
    /// Empty for a control box ([`sai_box`]).
    pub text: String,
    pub rect: Rect,
    pub clip: Rect,
    pub layer: egui::LayerId,
    pub fitted: Fitted,
}

impl Drawn {
    pub fn is_box(&self) -> bool {
        self.text.is_empty()
    }
}

/// A dialog window drawn by `dialog::show`, for the overflow report: every
/// text on its layer must stay inside it.
#[derive(Clone, Copy, Debug)]
pub struct DialogFrame {
    pub layer: egui::LayerId,
    /// The whole window, title bar and border included.
    pub outer: Rect,
    /// The panel inside the border, under the title bar.
    pub content: Rect,
}

#[derive(Default)]
struct TextLog {
    /// Record every drawn text (the self-test turns this on).
    recording: bool,
    frame: Vec<Drawn>,
    last: Vec<Drawn>,
    dialogs: Vec<DialogFrame>,
    last_dialogs: Vec<DialogFrame>,
}

static TEXT_LOG: std::sync::Mutex<Option<TextLog>> = std::sync::Mutex::new(None);

fn with_log<R>(f: impl FnOnce(&mut TextLog) -> R) -> Option<R> {
    let mut guard = TEXT_LOG.lock().ok()?;
    Some(f(guard.get_or_insert_with(TextLog::default)))
}

fn drawn(p: &Painter, text: &str, rect: Rect, fitted: Fitted) {
    if fitted == Fitted::Cut {
        let ctx = p.ctx();
        let id = cut_text_id(ctx.viewport_id());
        ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<CutTexts>(id).push((
                rect,
                p.layer_id(),
                text.to_owned(),
            ));
        });
    }
    with_log(|log| {
        if log.recording {
            log.frame.push(Drawn {
                text: text.to_owned(),
                rect,
                clip: p.clip_rect(),
                layer: p.layer_id(),
                fitted,
            });
        }
    });
}

/// A control box, for the overflow report (text running into a box).
fn drawn_box(p: &Painter, rect: Rect) {
    with_log(|log| {
        if log.recording {
            log.frame.push(Drawn {
                text: String::new(),
                rect,
                clip: p.clip_rect(),
                layer: p.layer_id(),
                fitted: Fitted::No,
            });
        }
    });
}

/// A dialog window, for the overflow report.
pub fn drawn_dialog(p: &Painter, outer: Rect, content: Rect) {
    with_log(|log| {
        if log.recording {
            log.dialogs.push(DialogFrame {
                layer: p.layer_id(),
                outer,
                content,
            });
        }
    });
}

/// The dialog windows drawn in the last finished frame while recording.
pub fn last_dialogs() -> Vec<DialogFrame> {
    with_log(|log| log.last_dialogs.clone()).unwrap_or_default()
}

type CutTexts = Vec<(Rect, egui::LayerId, String)>;

fn cut_text_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("sumi-cut-texts", viewport))
}

pub fn install_cut_tooltips(ctx: &egui::Context) {
    let first = ctx.data_mut(|data| {
        let installed =
            data.get_temp_mut_or_default::<bool>(egui::Id::unique("sumi-cut-tooltip-installed"));
        !std::mem::replace(installed, true)
    });
    if first {
        ctx.on_end_pass(
            "sumi cut text",
            std::sync::Arc::new(|ui| show_cut_tooltip(ui.ctx())),
        );
    }
}

fn take_cut_texts(ctx: &egui::Context, viewport: egui::ViewportId) -> CutTexts {
    ctx.data_mut(|data| data.remove_temp(cut_text_id(viewport)))
        .unwrap_or_default()
}

fn show_cut_tooltip(ctx: &egui::Context) {
    let cut = take_cut_texts(ctx, ctx.viewport_id());
    let Some(pos) = ctx.pointer_hover_pos() else {
        return;
    };
    let top = ctx.layer_id_at(pos);
    if let Some((_, layer, text)) = cut
        .into_iter()
        .rev()
        .find(|(rect, layer, _)| rect.contains(pos) && top == Some(*layer))
    {
        egui::Tooltip::always_open(
            ctx.clone(),
            layer,
            egui::Id::unique("sumi-cut-text"),
            egui::PopupAnchor::Pointer,
        )
        .show(|ui| ui.label(text));
    }
}

/// Finish the shared recording once all viewports have been drawn.
pub fn end_frame() {
    with_log(|log| {
        if log.recording {
            log.last = std::mem::take(&mut log.frame);
            log.last_dialogs = std::mem::take(&mut log.dialogs);
        }
    });
}

/// Start or stop recording drawn texts (self-test).
pub fn record_texts(on: bool) {
    with_log(|log| {
        log.recording = on;
        log.frame.clear();
        log.last.clear();
        log.dialogs.clear();
        log.last_dialogs.clear();
    });
}

/// The texts drawn in the last finished frame while recording.
pub fn last_drawn() -> Vec<Drawn> {
    with_log(|log| log.last.clone()).unwrap_or_default()
}

/// A label written Win32-style with `&` before the mnemonic character
/// (`"新建(&N) ..."`): the text without the `&` and the mnemonic.
pub fn split_mnemonic(label: &str) -> (String, Option<(usize, char)>) {
    let mut out = String::with_capacity(label.len());
    let mut mn = None;
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if let Some(&n) = chars.peek() {
                if n != '&' {
                    mn = Some((out.len(), n.to_ascii_uppercase()));
                } else {
                    chars.next();
                    out.push('&');
                    continue;
                }
            }
            continue;
        }
        out.push(c);
    }
    (out, mn)
}

/// Draw a `&`-label (mnemonic underlined, as SAI always shows it) at `x`,
/// vertically centred on `cy`; returns the width.
pub fn label_at(p: &Painter, x: f32, cy: f32, label: &str, size: f32, c: Color32) -> f32 {
    let (text, mn) = split_mnemonic(label);
    let x = x.round();
    let max_w = p.clip_rect().max.x - x;
    if p.layout_no_wrap(text.clone(), font(size), c).size().x > max_w + 0.5 && max_w > 0.0 {
        // too long for its place: fitted like any text, without the
        // underline (it may be cut)
        return text_at(p, x, cy, &text, size, c);
    }
    let g = p.layout_no_wrap(text.clone(), font(size), c);
    let w = g.size().x;
    let top = (cy - g.size().y / 2.0).round();
    drawn(
        p,
        &text,
        Rect::from_min_size(pos2(x, top), g.size()),
        Fitted::No,
    );
    if let Some((byte, ch)) = mn {
        let before = p
            .layout_no_wrap(text[..byte].to_owned(), font(size), c)
            .size()
            .x;
        let cw = p.layout_no_wrap(ch.to_string(), font(size), c).size().x;
        // underline on the glyphs' bottom row
        let base = (cy + size * 0.42).round();
        px(p, (x + before).round(), base, cw.round().max(1.0), 1.0, c);
    }
    p.galley(pos2(x, top), g, c);
    w
}

/// Width of a `&`-label.
pub fn label_width(ctx: &egui::Context, label: &str, size: f32) -> f32 {
    text_width(ctx, &split_mnemonic(label).0, size)
}

/// Rect helper: `x, y, w, h`.
pub fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), Vec2::new(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_labels_wrap_before_they_are_shrunk_or_cut() {
        let ctx = egui::Context::default();
        let _ = ctx.run_pass(egui::RawInput::default(), |ctx| {
            let text = "Wiederherstellungspunkte und Verlauf ungespeicherter Leinwände behalten";
            let one = text_width(ctx, text, 12.0);
            let room = (one * 0.6).round();
            ctx.fonts_mut(|f| {
                let mut lay = |job| f.layout_job(job);
                // fits on one line: left alone
                let (g, fitted) = fit_lines(&mut lay, text, 12.0, Color32::BLACK, one + 1.0, 3);
                assert_eq!((g.rows.len(), fitted), (1, Fitted::No));
                // too wide: two lines at full size, nothing cut
                let (g, fitted) = fit_lines(&mut lay, text, 12.0, Color32::BLACK, room, 3);
                assert_eq!(fitted, Fitted::No);
                assert_eq!(g.rows.len(), 2);
                assert!(!g.elided && g.size().x <= room + 0.5);
                // far too long for three lines: cut with "…" on the third
                let long = text.repeat(4);
                let (g, fitted) = fit_lines(&mut lay, &long, 12.0, Color32::BLACK, room, 3);
                assert_eq!(fitted, Fitted::Cut);
                assert!(g.rows.len() <= 3 && g.elided);
            });
            // Chinese has no spaces: it breaks between characters
            let zh = "将历史记录转存至本地磁盘以节省内存";
            let w = text_width(ctx, zh, 12.0);
            let size = wrapped_size(ctx, zh, 12.0, (w * 0.55).round(), 3);
            assert!(size.x <= (w * 0.55).round() + 0.5);
            assert!(size.y > 1.5 * wrapped_size(ctx, zh, 12.0, f32::INFINITY, 1).y);
        });
    }

    #[test]
    fn consuming_cut_labels_preserves_the_other_viewport() {
        let ctx = egui::Context::default();
        let root = egui::ViewportId::ROOT;
        let child = egui::ViewportId::from_hash_of("tools");
        ctx.data_mut(|data| {
            for (viewport, text) in [(root, "main"), (child, "tools")] {
                data.get_temp_mut_or_default::<CutTexts>(cut_text_id(viewport))
                    .push((Rect::EVERYTHING, egui::LayerId::background(), text.into()));
            }
        });
        assert_eq!(take_cut_texts(&ctx, child)[0].2, "tools");
        assert!(take_cut_texts(&ctx, child).is_empty());
        assert_eq!(take_cut_texts(&ctx, root)[0].2, "main");
    }

    #[test]
    fn mnemonics() {
        assert_eq!(
            split_mnemonic("新建(&N) ..."),
            ("新建(N) ...".to_string(), Some(("新建(".len(), 'N')))
        );
        assert_eq!(split_mnemonic("&100% 大小").1, Some((0, '1')));
        assert_eq!(split_mnemonic("A && B"), ("A & B".to_string(), None));
        assert_eq!(split_mnemonic("正常").1, None);
    }
}
