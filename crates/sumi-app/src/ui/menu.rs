//! SAI's menu bar and pop-up menus, drawn by hand.
//!
//! Geometry (100 %, from SAI 2): menu-bar titles sit edge to edge from 4 px
//! into the client area, each `text + 26` wide; the open title gets a
//! light-blue box. A pop-up has a 1-px #606060 frame, 1 px of padding,
//! 25-px items (7-px separators) and a 5-px shadow; its labels start 28 px
//! in, the check/radio column 9 px in, the shortcut column 27 px after the
//! longest label, and it ends 28 px after the longest shortcut (52 px after
//! the longest label without shortcuts). Sub-menus open 2 px left of the
//! parent's right edge, level with the parent item's highlight. Mnemonics
//! are always underlined, as in SAI.
//!
//! Menus are rebuilt every frame from the application state; the state kept
//! here is only which menus are open and which items are highlighted.

use eframe::egui::{self, Color32, Context, Id, Key, Order, Pos2, Rect, Sense, pos2, vec2};

use super::paint::{self, label_at, label_width, px, r};
use super::theme::{self as t, Metrics};

/// Check box / radio mark in front of an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Check(bool),
    Radio(bool),
}

pub enum Entry<A> {
    Item {
        label: String,
        shortcut: &'static str,
        enabled: bool,
        mark: Mark,
        tooltip: Option<String>,
        action: A,
    },
    Sub {
        label: String,
        enabled: bool,
        entries: Vec<Entry<A>>,
    },
    Sep,
}

impl<A> Entry<A> {
    pub fn item(
        label: impl Into<String>,
        shortcut: &'static str,
        enabled: bool,
        action: A,
    ) -> Self {
        Entry::Item {
            label: label.into(),
            shortcut,
            enabled,
            mark: Mark::None,
            tooltip: None,
            action,
        }
    }

    pub fn check(
        label: impl Into<String>,
        shortcut: &'static str,
        on: bool,
        enabled: bool,
        action: A,
    ) -> Self {
        Entry::Item {
            label: label.into(),
            shortcut,
            enabled,
            mark: Mark::Check(on),
            tooltip: None,
            action,
        }
    }

    pub fn radio(label: impl Into<String>, on: bool, enabled: bool, action: A) -> Self {
        Entry::Item {
            label: label.into(),
            shortcut: "",
            enabled,
            mark: Mark::Radio(on),
            tooltip: None,
            action,
        }
    }

    pub fn sub(label: impl Into<String>, entries: Vec<Entry<A>>) -> Self {
        Entry::Sub {
            label: label.into(),
            enabled: true,
            entries,
        }
    }

    pub fn tooltip(mut self, text: String) -> Self {
        if let Entry::Item { tooltip, .. } = &mut self {
            *tooltip = Some(text);
        }
        self
    }

    fn label(&self) -> Option<&str> {
        match self {
            Entry::Item { label, .. } | Entry::Sub { label, .. } => Some(label),
            Entry::Sep => None,
        }
    }

    fn enabled(&self) -> bool {
        match self {
            Entry::Item { enabled, .. } | Entry::Sub { enabled, .. } => *enabled,
            Entry::Sep => false,
        }
    }

    fn mnemonic(&self) -> Option<char> {
        self.label()
            .and_then(|l| paint::split_mnemonic(l).1)
            .map(|(_, c)| c)
    }
}

pub struct Menu<A> {
    /// `"文件(&F)"`
    pub title: &'static str,
    pub entries: Vec<Entry<A>>,
}

/// Which menus are open.
#[derive(Default)]
pub struct MenuState {
    /// The open menu-bar menu.
    open: Option<usize>,
    /// Opened sub-menus: the entry index at each level.
    path: Vec<usize>,
    /// The highlighted entry at each level (`path.len() + 1` levels).
    hl: Vec<Option<usize>>,
    /// Title boxes of the menu bar (screen rects) from the last frame.
    titles: Vec<Rect>,
    /// A pending click that closed the menus: ignore input until release.
    swallow: bool,
    /// Right-click menus: where the pop-up opens (instead of under a
    /// menu-bar title).
    anchor: Option<Pos2>,
}

impl MenuState {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self) {
        self.open = None;
        self.path.clear();
        self.hl.clear();
    }

    /// Open as a right-click menu at `pos` (see [`context`]).
    pub fn open_at(&mut self, pos: Pos2) {
        self.open = Some(0);
        self.path.clear();
        self.hl = vec![None];
        self.anchor = Some(pos.round());
    }

    fn open_menu(&mut self, i: usize, hl_first: Option<usize>) {
        self.anchor = None;
        self.open = Some(i);
        self.path.clear();
        self.hl = vec![hl_first];
    }

    /// True while a click that closed the menus is still held: the canvas
    /// must not start a stroke from it.
    pub fn swallowing(&mut self, ctx: &Context) -> bool {
        if self.swallow && !ctx.input(|i| i.pointer.any_down()) {
            self.swallow = false;
        }
        self.swallow
    }
}

/// Entries at the open sub-menu level `depth`.
fn level<'a, A>(menus: &'a [Menu<A>], st: &MenuState, depth: usize) -> Option<&'a [Entry<A>]> {
    let mut entries: &[Entry<A>] = &menus.get(st.open?)?.entries;
    for &i in st.path.iter().take(depth) {
        match entries.get(i)? {
            Entry::Sub { entries: e, .. } => entries = e,
            _ => return None,
        }
    }
    Some(entries)
}

fn next_enabled<A>(entries: &[Entry<A>], from: Option<usize>, down: bool) -> Option<usize> {
    let n = entries.len();
    if n == 0 {
        return None;
    }
    let mut i = from.unwrap_or(if down { n - 1 } else { 0 });
    for _ in 0..n {
        i = if down { (i + 1) % n } else { (i + n - 1) % n };
        if !matches!(entries[i], Entry::Sep) {
            return Some(i);
        }
    }
    None
}

/// Keyboard handling; call before anything else reads keys. Returns an
/// action chosen with Enter or a mnemonic.
pub fn keys<A: Clone>(ctx: &Context, menus: &[Menu<A>], st: &mut MenuState) -> Option<A> {
    // Alt+letter opens a menu-bar menu
    let alt_letter = ctx.input_mut(|i| {
        if !i.modifiers.alt || i.modifiers.ctrl || i.modifiers.shift {
            return None;
        }
        for (mi, m) in menus.iter().enumerate() {
            let Some((_, c)) = paint::split_mnemonic(m.title).1 else {
                continue;
            };
            if let Some(key) = Key::from_name(&c.to_string())
                && i.consume_key(egui::Modifiers::ALT, key)
            {
                return Some(mi);
            }
        }
        None
    });
    if let Some(mi) = alt_letter {
        let first = next_enabled(&menus[mi].entries, None, true);
        st.open_menu(mi, first);
        // the letter that opened the menu also arrives as text: it is not
        // a mnemonic inside the menu
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
        return None;
    }
    let mi = st.open?;
    let depth = st.path.len();
    let entries = level(menus, st, depth)?;
    let hl = st.hl.get(depth).copied().flatten();
    let pressed = |k: Key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
    if pressed(Key::Escape) {
        if depth == 0 {
            st.close();
        } else {
            st.path.pop();
            st.hl.truncate(depth);
        }
        return None;
    }
    if pressed(Key::ArrowDown) {
        st.hl[depth] = next_enabled(entries, hl, true);
    }
    if pressed(Key::ArrowUp) {
        st.hl[depth] = next_enabled(entries, hl, false);
    }
    let open_sub = |st: &mut MenuState, i: usize| -> bool {
        if let Some(Entry::Sub {
            entries: sub,
            enabled: true,
            ..
        }) = entries.get(i)
        {
            st.path.push(i);
            st.hl.truncate(st.path.len());
            st.hl.push(next_enabled(sub, None, true));
            true
        } else {
            false
        }
    };
    if pressed(Key::ArrowRight) {
        let opened = hl.is_some_and(|i| open_sub(st, i));
        if !opened {
            let n = menus.len();
            let next = (mi + 1) % n;
            st.open_menu(next, next_enabled(&menus[next].entries, None, true));
        }
        return None;
    }
    if pressed(Key::ArrowLeft) {
        if depth > 0 {
            st.path.pop();
            st.hl.truncate(depth);
        } else {
            let n = menus.len();
            let prev = (mi + n - 1) % n;
            st.open_menu(prev, next_enabled(&menus[prev].entries, None, true));
        }
        return None;
    }
    let activate = |st: &mut MenuState, i: usize| -> Option<A> {
        match entries.get(i)? {
            Entry::Item {
                enabled: true,
                action,
                ..
            } => {
                let a = action.clone();
                st.close();
                Some(a)
            }
            Entry::Sub { .. } => {
                open_sub(st, i);
                None
            }
            _ => None,
        }
    };
    if pressed(Key::Enter) || pressed(Key::Space) {
        return hl.and_then(|i| activate(st, i));
    }
    // mnemonic letters inside the open menu
    let typed: Option<char> = ctx.input_mut(|i| {
        let mut out = None;
        i.events.retain(|e| match e {
            egui::Event::Text(t) if out.is_none() => {
                out = t.chars().next().map(|c| c.to_ascii_uppercase());
                false
            }
            _ => true,
        });
        out
    });
    if let Some(c) = typed
        && let Some(i) = entries
            .iter()
            .position(|e| e.mnemonic() == Some(c) && e.enabled())
    {
        st.hl[depth] = Some(i);
        return activate(st, i);
    }
    // swallow other keys while a menu is open
    ctx.input_mut(|i| {
        i.events
            .retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)))
    });
    None
}

/// The menu bar inside `bar` (its full height); returns a clicked action.
pub fn bar<A: Clone>(
    ui: &mut egui::Ui,
    bar: Rect,
    menus: &[Menu<A>],
    st: &mut MenuState,
    m: &Metrics,
    active: bool,
) -> Option<A> {
    let ctx = ui.ctx().clone();
    let p = ui.painter_at(bar);
    paint::fill(&p, bar, t::PANEL);
    let size = m.font;
    let mut x = bar.min.x + 4.0;
    st.titles.clear();
    let pointer = ctx.pointer_hover_pos();
    let clicked = ctx.input(|i| i.pointer.primary_pressed());
    let mut result = None;
    for (i, menu) in menus.iter().enumerate() {
        let w = (label_width(&ctx, menu.title, size) + m.menubar_pad).round();
        let cell = r(x, bar.min.y, w, bar.height());
        st.titles.push(cell);
        if st.open == Some(i) {
            let hl = r(x, bar.min.y + 2.0, w, bar.height() - 4.0);
            paint::sai_box(&p, hl, &paint::BAR_HL);
        }
        let color = if active { t::TEXT } else { t::TEXT_DISABLED };
        let tw = label_width(&ctx, menu.title, size);
        label_at(
            &p,
            x + ((w - tw) / 2.0).round(),
            cell.center().y,
            menu.title,
            size,
            color,
        );
        x += w;
    }
    // clicks on titles (when no menu is open; with one open the catcher
    // below sees them)
    if st.open.is_none()
        && clicked
        && let Some(pos) = pointer
        && let Some(i) = st.titles.iter().position(|c| c.contains(pos))
    {
        st.open_menu(i, None);
    } else if let Some(open) = st.open {
        // hovering another title switches menus
        if let Some(pos) = pointer
            && let Some(i) = st.titles.iter().position(|c| c.contains(pos))
            && i != open
        {
            st.open_menu(i, None);
        }
        result = popups(&ctx, menus, st, m);
    }
    result
}

/// Layout of one pop-up.
struct PopupGeo {
    rect: Rect,
    /// Item rects (whole rows), `None` for separators' highlight.
    rows: Vec<Rect>,
    label_x: f32,
    shortcut_x: f32,
}

fn geometry<A>(ctx: &Context, entries: &[Entry<A>], at: Pos2, m: &Metrics) -> PopupGeo {
    let size = m.font;
    let mut label_w: f32 = 0.0;
    let mut short_w: f32 = 0.0;
    for e in entries {
        if let Some(l) = e.label() {
            label_w = label_w.max(label_width(ctx, l, size));
        }
        if let Entry::Item { shortcut, .. } = e
            && !shortcut.is_empty()
        {
            short_w = short_w.max(paint::text_width(ctx, shortcut, size));
        }
    }
    let s = m.scale;
    let label_off = (28.0 * s).round();
    let w = if short_w > 0.0 {
        label_off + label_w + (27.0 * s).round() + short_w + (28.0 * s).round()
    } else {
        label_off + label_w + (52.0 * s).round()
    }
    .round();
    let mut y = at.y + 2.0;
    let mut rows = Vec::with_capacity(entries.len());
    for e in entries {
        let h = if matches!(e, Entry::Sep) {
            m.menu_sep_h
        } else {
            m.menu_item_h
        };
        rows.push(r(at.x + 1.0, y, w - 2.0, h));
        y += h;
    }
    let rect = Rect::from_min_max(at, pos2(at.x + w, y + 2.0));
    PopupGeo {
        rect,
        rows,
        label_x: at.x + label_off,
        shortcut_x: at.x + label_off + label_w + (27.0 * s).round(),
    }
}

/// Keep a pop-up on screen: shift it left / up when it would leave the
/// window.
fn fit(rect: Rect, screen: Rect) -> Pos2 {
    let mut p = rect.min;
    if rect.max.x > screen.max.x {
        p.x = (screen.max.x - rect.width()).max(screen.min.x);
    }
    if rect.max.y > screen.max.y {
        p.y = (screen.max.y - rect.height()).max(screen.min.y);
    }
    p.round()
}

fn paint_popup<A>(
    p: &egui::Painter,
    entries: &[Entry<A>],
    g: &PopupGeo,
    hl: Option<usize>,
    m: &Metrics,
) {
    paint::shadow(p, g.rect);
    paint::fill(p, g.rect, t::PANEL);
    paint::frame(p, g.rect, t::MENU_EDGE);
    let size = m.font;
    let s = m.scale;
    for (i, (e, row)) in entries.iter().zip(&g.rows).enumerate() {
        match e {
            Entry::Sep => {
                let y = row.min.y + (row.height() / 2.0).floor();
                px(
                    p,
                    g.rect.min.x + 2.0,
                    y,
                    g.rect.width() - 4.0,
                    1.0,
                    t::MENU_SEP,
                );
            }
            Entry::Item {
                label,
                shortcut,
                enabled,
                mark,
                ..
            } => {
                if hl == Some(i) {
                    let pad = ((row.height() - m.menu_hl_h) / 2.0).floor();
                    let b = r(
                        g.rect.min.x + 4.0,
                        row.min.y + pad,
                        g.rect.width() - 8.0,
                        m.menu_hl_h,
                    );
                    paint::sai_box(p, b, &paint::MENU_HL);
                }
                let c = if *enabled { t::TEXT } else { t::TEXT_DISABLED };
                let cy = row.center().y;
                label_at(p, g.label_x, cy, label, size, c);
                if !shortcut.is_empty() {
                    paint::text_at(p, g.shortcut_x, cy, shortcut, size, c);
                }
                let mx = g.rect.min.x + (9.0 * s).round();
                match mark {
                    Mark::None => {}
                    Mark::Check(on) => check_mark(p, pos2(mx, (cy - 7.0).round()), *on, c),
                    Mark::Radio(on) => radio_mark(p, pos2(mx, (cy - 7.0).round()), *on, c),
                }
            }
            Entry::Sub { label, enabled, .. } => {
                if hl == Some(i) {
                    let pad = ((row.height() - m.menu_hl_h) / 2.0).floor();
                    let b = r(
                        g.rect.min.x + 4.0,
                        row.min.y + pad,
                        g.rect.width() - 8.0,
                        m.menu_hl_h,
                    );
                    paint::sai_box(p, b, &paint::MENU_HL);
                }
                let c = if *enabled { t::TEXT } else { t::TEXT_DISABLED };
                let cy = row.center().y;
                label_at(p, g.label_x, cy, label, size, c);
                let ax = g.rect.max.x - (13.0 * s).round() - 2.0;
                paint::tri_right(p, pos2(ax, cy), 9.0, c);
            }
        }
    }
}

/// 14×14 check box (does not grow with the interface scale, as in SAI).
pub fn check_mark(p: &egui::Painter, at: Pos2, on: bool, c: Color32) {
    let (x, y) = (at.x, at.y);
    let edge = t::CHECK_EDGE;
    px(p, x + 1.0, y, 12.0, 1.0, edge);
    px(p, x + 1.0, y + 13.0, 12.0, 1.0, edge);
    px(p, x, y + 1.0, 1.0, 12.0, edge);
    px(p, x + 13.0, y + 1.0, 1.0, 12.0, edge);
    let soft = Color32::from_rgb(0xd9, 0xd9, 0xd9);
    for (cx, cy) in [(x, y), (x + 13.0, y), (x, y + 13.0), (x + 13.0, y + 13.0)] {
        px(p, cx, cy, 1.0, 1.0, soft);
    }
    if on {
        // 2-px tick: (3,6) down to (5,8), up to (10,3)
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
            px(p, x + dx as f32, y + dy as f32, 1.0, 2.0, c);
        }
    }
}

/// Radio ring with a dot (14 px, not scaled).
pub fn radio_mark(p: &egui::Painter, at: Pos2, on: bool, c: Color32) {
    let center = at + vec2(7.0, 7.0);
    p.circle_stroke(
        center,
        6.5,
        egui::Stroke::new(1.0, Color32::from_gray(0xaa)),
    );
    if on {
        p.circle_filled(center, 3.0, c);
    }
}

/// Draw the open pop-ups (and catch clicks outside them); returns a chosen
/// action.
fn popups<A: Clone>(
    ctx: &Context,
    menus: &[Menu<A>],
    st: &mut MenuState,
    m: &Metrics,
) -> Option<A> {
    let open = st.open?;
    let screen = ctx.content_rect();
    let pointer = ctx.pointer_hover_pos();
    let (pressed, released) =
        ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released()));
    let mut at = match st.anchor {
        Some(a) => a,
        None => {
            let title = st.titles.get(open).copied()?;
            pos2(title.min.x, title.max.y - 1.0)
        }
    };
    let mut geos: Vec<PopupGeo> = Vec::new();
    // levels: the menu and each open sub-menu
    let mut depth = 0;
    while let Some(entries) = level(menus, st, depth) {
        let g = geometry(ctx, entries, at, m);
        let pos = fit(g.rect, screen);
        let g = if pos != g.rect.min {
            geometry(ctx, entries, pos, m)
        } else {
            g
        };
        geos.push(g);
        if depth < st.path.len() {
            let parent = &geos[depth];
            let row = parent.rows[st.path[depth]];
            let pad = ((row.height() - m.menu_hl_h) / 2.0).floor();
            at = pos2(parent.rect.max.x - 3.0, row.min.y + pad - 2.0);
            depth += 1;
        } else {
            break;
        }
    }
    while st.hl.len() < geos.len() {
        st.hl.push(None);
    }
    // a full-window catcher below the pop-ups: clicks outside close the
    // menus and are swallowed
    egui::Area::new(Id::unique("sumi-menu-catcher"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| ui.allocate_rect(screen, Sense::click()));
    let mut chosen = None;
    let mut close = false;
    for (d, g) in geos.iter().enumerate() {
        let entries = level(menus, st, d).expect("level exists");
        let hl = st.hl.get(d).copied().flatten();
        egui::Area::new(Id::unique(("sumi-menu", d)))
            .order(Order::Tooltip)
            .fixed_pos(g.rect.min)
            .show(ctx, |ui| {
                ui.allocate_rect(
                    Rect::from_min_size(g.rect.min, g.rect.size() + vec2(5.0, 5.0)),
                    Sense::click(),
                );
                paint_popup(ui.painter(), entries, g, hl, m);
                for (i, entry) in entries.iter().enumerate() {
                    if let Entry::Item {
                        tooltip: Some(text),
                        ..
                    } = entry
                    {
                        ui.interact(g.rows[i], ui.scope_id().with(i), Sense::hover())
                            .on_hover_text(text);
                    }
                }
            });
    }
    // hover / click
    if let Some(pos) = pointer {
        // deepest pop-up under the pointer
        if let Some(d) = (0..geos.len()).rev().find(|&d| geos[d].rect.contains(pos)) {
            let entries = level(menus, st, d).expect("level exists");
            if let Some(i) = geos[d].rows.iter().position(|row| row.contains(pos)) {
                let e = &entries[i];
                if !matches!(e, Entry::Sep) {
                    st.hl.truncate(d + 1);
                    st.hl[d] = Some(i);
                    match e {
                        Entry::Sub { enabled: true, .. } => {
                            if st.path.get(d) != Some(&i) {
                                st.path.truncate(d);
                                st.path.push(i);
                                st.hl.push(None);
                            }
                        }
                        _ => {
                            // hovering a plain item closes deeper sub-menus
                            st.path.truncate(d);
                        }
                    }
                    if released
                        && let Entry::Item {
                            enabled: true,
                            action,
                            ..
                        } = e
                    {
                        chosen = Some(action.clone());
                        close = true;
                    }
                }
            }
        } else if pressed {
            if st.titles.get(open).is_some_and(|t| t.contains(pos)) {
                close = true;
            } else if st.titles.iter().any(|t| t.contains(pos)) {
                // switched by hover above
            } else {
                close = true;
                st.swallow = true;
            }
        }
    }
    if close {
        st.close();
    }
    chosen
}

/// A right-click menu opened with [`MenuState::open_at`]; call every frame
/// with its entries. Returns the chosen action.
pub fn context<A: Clone>(
    ctx: &Context,
    entries: Vec<Entry<A>>,
    st: &mut MenuState,
    m: &Metrics,
) -> Option<A> {
    st.open?;
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        st.close();
        return None;
    }
    let menus = vec![Menu { title: "", entries }];
    popups(ctx, &menus, st, m)
}
