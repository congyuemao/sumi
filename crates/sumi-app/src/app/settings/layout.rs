//! The settings frame and vertical flow. Keep one clipped child per page,
//! with the list and footer interacting in the parent Ui.

use super::{It::*, Key, MigrationDialog, SettingsDialog, TabletApi, controls::Row, page_items};
use crate::i18n::tr;
use crate::ui::dialog::{self as dlg, Answer, NOTE};
use crate::ui::paint::{self, BoxStyle, px, r};
use crate::ui::theme::{self as t, Metrics};
use crate::ui::widgets;
use eframe::egui::{self, Color32, Id, Rect, Ui, pos2, vec2};

const SUB_TITLE: Color32 = Color32::from_rgb(0x44, 0x44, 0x88);
/// The focused list box frame.
const LIST_FOCUS: BoxStyle = BoxStyle {
    edge: dlg::FOCUS_EDGE,
    fill: Color32::WHITE,
    inner: Some(dlg::FOCUS_RING),
    c00: Color32::from_rgb(0xd0, 0xdc, 0xee),
    c10: Color32::from_rgb(0x6e, 0x9c, 0xe0),
    c11: Color32::from_rgb(0xb6, 0xcb, 0xea),
};

pub(super) fn show(
    ctx: &egui::Context,
    d: &mut SettingsDialog,
    m: &Metrics,
    data_dir: &str,
    current_api: TabletApi,
    wintab_open: bool,
) -> Option<Answer> {
    let s = m.scale;
    // 1200×900 physical pixels (smaller on small screens)
    let screen = ctx.content_rect().size();
    let phys = vec2(1200f32.min(screen.x - 16.0), 900f32.min(screen.y - 16.0));
    let size = vec2(
        (phys.x - 2.0 * m.border) / s + 8.0,
        (phys.y - m.title_h - m.border) / s + 28.0,
    );
    dlg::show(
        ctx,
        "sumi-settings",
        tr("设置"),
        size,
        true,
        m,
        |ui, c| {
            // Select first, so a click draws the new page immediately. The legacy
            // controls use one snapshot even if a radio changes the API below.
            let list = page_list(ui, c, &mut d.page, m);
            let panel = page_panel(ui, c, list, m);
            // Keep the child alive until after the footer. Dropping a Ui
            // finalizes its interaction rect with egui.
            let (mut child, view, top) = page_view(ui, panel, d, m);
            let coordinates = d.legacy_coordinates(current_api, wintab_open);
            let bottom = page(&mut child, d, coordinates, view, top, data_dir, m);
            d.total[d.page] = bottom - top + (12.0 * s).round();
            footer(ui, c, &mut d.migration, m)
        },
    )
}

fn page_list(ui: &mut Ui, c: Rect, selected: &mut usize, m: &Metrics) -> Rect {
    let q = |v: f32| (v * m.scale).round();
    let footer_top = c.max.y - q(38.0);
    // page list
    // SAI's 300 px list, narrower when a large interface scale
    // leaves the page too little room (at most 30 % of the window)
    let list_w = q(300.0).min((c.width() * 0.3).round());
    let list = Rect::from_min_max(
        pos2(c.min.x + q(3.0), c.min.y + q(3.0)),
        pos2(c.min.x + q(3.0) + list_w, footer_top),
    );
    paint::sai_box(ui.painter(), list, &LIST_FOCUS);
    let sb = r(
        list.max.x - 2.0 - m.scroll_w,
        list.min.y + 2.0,
        m.scroll_w,
        list.height() - 4.0,
    );
    widgets::scroll_bar_off(ui.painter(), sb, true);
    for (i, name) in [
        tr("数位板"),
        tr("键盘操作"),
        tr("历史记录和恢复"),
        tr("环境"),
        tr("首选项"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = r(
            list.min.x + q(4.0),
            list.min.y + q(4.0) + i as f32 * q(25.0),
            sb.min.x - q(3.0) - list.min.x - q(4.0),
            q(23.0),
        );
        if i == *selected {
            paint::fill(ui.painter(), row, t::SEL_EDGE);
            paint::fill(ui.painter(), row.shrink(1.0), t::SEL_INNER);
            paint::fill(ui.painter(), row.shrink(2.0), t::SEL_FILL);
        }
        paint::text_fit(
            ui.painter(),
            list.min.x + q(7.0),
            row.center().y,
            row.max.x - q(3.0) - (list.min.x + q(7.0)),
            name,
            m.font,
            t::TEXT,
        );
        if ui
            .interact(
                row,
                Id::unique(("sumi-settings-page", i)),
                egui::Sense::click(),
            )
            .clicked()
        {
            *selected = i;
        }
    }
    list
}

fn page_panel(ui: &Ui, c: Rect, list: Rect, m: &Metrics) -> Rect {
    let q = |v: f32| (v * m.scale).round();
    // the splitter between the columns (fixed in sumi)
    let sx = list.max.x + q(4.0);
    let grip_h = q(16.0);
    let gy = ((list.min.y + list.max.y - grip_h) / 2.0).round();
    px(
        ui.painter(),
        sx,
        list.min.y,
        1.0,
        gy - q(3.0) - list.min.y,
        t::SEPARATOR,
    );
    px(
        ui.painter(),
        sx,
        gy + grip_h + q(3.0),
        1.0,
        list.max.y - gy - grip_h - q(3.0),
        t::SEPARATOR,
    );
    widgets::grip(ui.painter(), pos2(sx + 0.5, gy + grip_h / 2.0), true, m);
    // the page
    let panel = Rect::from_min_max(
        pos2(sx + q(4.0), list.min.y),
        pos2(c.max.x - q(4.0), list.max.y),
    );
    paint::sai_box(
        ui.painter(),
        panel,
        &BoxStyle {
            fill: t::PANEL,
            ..paint::SUNKEN
        },
    );
    panel
}

fn page_view(ui: &mut Ui, panel: Rect, d: &mut SettingsDialog, m: &Metrics) -> (Ui, Rect, f32) {
    let psb = r(
        panel.max.x - 1.0 - m.scroll_w,
        panel.min.y + 1.0,
        m.scroll_w,
        panel.height() - 2.0,
    );
    let view = Rect::from_min_max(
        pos2(panel.min.x + 1.0, panel.min.y + 1.0),
        pos2(psb.min.x, panel.max.y - 1.0),
    );
    let pg = d.page;
    // Wheel and thumb both use the last measured height. Measuring before
    // scrolling would run the widgets twice and process clicks twice.
    let max_scroll = (d.total[pg] - view.height()).max(0.0);
    if ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|p| view.contains(p))
    {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        d.scroll[pg] = (d.scroll[pg] - dy).clamp(0.0, max_scroll);
    }
    if let Some(v) = widgets::scroll_bar(
        ui,
        psb,
        Id::unique(("sumi-settings-scroll", pg)),
        true,
        d.total[pg],
        view.height(),
        d.scroll[pg],
    ) {
        d.scroll[pg] = v;
    }
    d.scroll[pg] = d.scroll[pg].clamp(0.0, max_scroll);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(view)
            .id_salt(("sumi-settings-view", pg)),
    );
    child.set_clip_rect(view);
    let top = view.min.y - d.scroll[pg];
    (child, view, top)
}

fn footer(
    ui: &mut Ui,
    c: Rect,
    migration: &mut Option<MigrationDialog>,
    m: &Metrics,
) -> Option<Answer> {
    let q = |v: f32| (v * m.scale).round();
    // SAI's 128 px, wider for a longer label
    let entry_w = paint::label_column(
        ui.ctx(),
        &[tr("继承旧版设置…")],
        m.font,
        q(128.0),
        q(14.0),
        q(400.0),
    );
    let entry = r(c.min.x + q(8.0), c.max.y - q(27.0), entry_w, q(21.0));
    if dlg::text_button(
        ui,
        entry,
        tr("继承旧版设置…"),
        true,
        Id::unique("sumi-open-migration"),
        m,
    ) {
        *migration = Some(MigrationDialog::new(false));
    }
    dlg::ok_cancel(ui, c, m)
}

/// Lay out one page from `top`; returns the bottom of its content.
fn page(
    ui: &mut Ui,
    d: &mut SettingsDialog,
    legacy_coordinates: bool,
    view: Rect,
    top: f32,
    data_dir: &str,
    m: &Metrics,
) -> f32 {
    let pg = d.page;
    let s = m.scale;
    let q = |v: f32| (v * s).round();
    let x0 = view.min.x - 1.0; // the panel's outer left edge
    let right = view.max.x - q(4.0);
    let indent = |n: u8| x0 + q(12.0) + f32::from(n) * q(20.0);
    let mut y = top + q(10.0);
    // left edge of the last control (notes line up with it)
    let mut ctl_x = indent(0);
    let mut first = true;
    let wrap = |x: f32| (right - x).max(q(100.0));
    for (n, it) in page_items(pg).into_iter().enumerate() {
        let id = Id::unique(("sumi-settings-item", pg, n));
        let row = |x| Row { id, x, y, right, m };
        match it {
            H(text) => {
                if !first {
                    y += q(14.0);
                }
                let ly = dlg::section(ui, x0 + q(3.0), right, y, text, m);
                y = ly - 1.0 + q(13.0);
            }
            H2(text) => {
                y = subtitle(ui, indent(0) + q(15.0), y, right, text, m);
            }
            P(text, lvl) | X(text, lvl) => {
                let color = if matches!(it, P(..)) || legacy_coordinates {
                    t::TEXT
                } else {
                    t::TEXT_DISABLED
                };
                let x = if matches!(it, X(..)) {
                    indent(0) + q(15.0)
                } else {
                    indent(lvl)
                };
                let h = dlg::note(ui, pos2(x, y), wrap(x), text, color, m);
                y += h + q(8.0);
            }
            D(text) => {
                // under the control above, lined up with its left edge
                let at = y - q(10.0);
                let h = dlg::note(ui, pos2(ctl_x, at), wrap(ctl_x), text, NOTE, m);
                y = at + h + q(12.0);
            }
            Cb(label, on, key) => {
                ctl_x = indent(0);
                y = row(ctl_x).checkbox(ui, &mut d.config, label, on, key);
            }
            R(label, on, lvl, bold, key) => {
                ctl_x = indent(lvl);
                y = row(ctl_x).radio(ui, &mut d.config, label, on, bold, key);
            }
            N(label, value, unit, key) => {
                ctl_x = indent(if matches!(key, Some(Key::NavWidth | Key::NavHeight)) {
                    2
                } else {
                    0
                });
                y = row(ctl_x).number(ui, d, label, value, unit, key);
            }
            MouseRow => y = row(indent(0) + q(15.0)).mouse(ui, &mut d.config, legacy_coordinates),
            Language => {
                ctl_x = indent(0);
                y = row(ctl_x).language(ui, &mut d.config);
            }
            Slider(label, unit) => y = row(indent(2)).worker_limit(ui, &mut d.config, label, unit),
            Path(label, browse) => {
                y = row(indent(1)).path(ui, d, label, browse, view, data_dir);
                if browse {
                    continue;
                }
            }
        }
        first = false;
    }
    y
}

fn subtitle(ui: &Ui, x: f32, mut y: f32, right: f32, text: &str, m: &Metrics) -> f32 {
    let q = |v: f32| (v * m.scale).round();
    y += q(4.0);
    // wrapped onto up to three lines to the page's width (then
    // "…", full text on hover)
    let line_h = ui
        .painter()
        .layout_no_wrap("Ag".into(), paint::font(m.font), SUB_TITLE)
        .size()
        .y;
    let gh = paint::text_wrap(
        ui.painter(),
        x,
        y + line_h / 2.0,
        right - x,
        text,
        m.font,
        SUB_TITLE,
        paint::WRAP_LINES,
    )
    .y;
    px(
        ui.painter(),
        x - q(3.0),
        (y + gh + q(2.0)).round(),
        right - x + q(3.0),
        1.0,
        t::SEPARATOR,
    );
    y + (gh + q(10.0))
}
