//! Layer-box buttons and scroll-bar layout.

use super::list::{LIST_BG, display_order, tree};
use super::{add_mask, deletable};
use crate::app::App;
use crate::app::layout::Focus;
use crate::ui::icons::Icon;
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets;
use eframe::egui::{Id, Rect, Ui, pos2, vec2};
use std::collections::HashSet;
use sumi_core::{Command, LayerInfo, LayerKind, MaskInit};

/// The boxed part: buttons, list, scroll bars.
pub(super) fn layer_box(
    app: &mut App,
    ui: &mut Ui,
    boxr: Rect,
    infos: &[LayerInfo],
    info: &LayerInfo,
) {
    let m = app.metrics;
    let s = m.scale;
    let p = ui.painter().clone();
    app.focus_hit.push((Focus::Layers, boxr));
    paint::sai_box(
        &p,
        boxr,
        &paint::BoxStyle {
            fill: t::PANEL,
            ..paint::SUNKEN
        },
    );
    if app.focus == Focus::Layers {
        paint::focus_frame(&p, boxr);
    }
    let doc = app.doc.editor.document();
    let active = app.doc.active_layer;
    let is_folder = info.kind == LayerKind::Folder;
    let is_raster = info.kind == LayerKind::Raster;
    let can_delete = deletable(doc, active);
    let below = {
        let order = display_order(infos, &HashSet::new());
        let i = order.iter().position(|l| l.id == active);
        i.and_then(|i| {
            order[i + 1..]
                .iter()
                .find(|l| l.parent == info.parent && l.kind == LayerKind::Raster)
                .map(|l| l.id)
        })
    };
    let can_merge = is_raster && below.is_some();

    // buttons: icon centres 25 apart from 16 px in, rows 23 apart; the
    // ruler button at 116, the mask buttons 16 px from the right
    let cell = vec2((24.0 * s).round(), (22.0 * s).round());
    let at = |cx: f32, cy: f32| {
        Rect::from_center_size(pos2(boxr.min.x + cx, boxr.min.y + cy), cell).round_ui()
    };
    let right = boxr.width() - 16.0 * s;
    let (y1, y2) = ((15.0 * s).round(), (38.0 * s).round());
    let p25 = 25.0 * s;
    let x1 = 16.0 * s;
    if let Some(icons) = app.icons.take() {
        let mut clicked: Option<u8> = None;
        let defs: [(Rect, Icon, bool, u8); 10] = [
            (at(x1, y1), Icon::LayerNew, true, 0),
            (at(x1 + p25, y1), Icon::LayerNewPen, true, 1),
            (at(x1 + 2.0 * p25, y1), Icon::LayerNewFolder, true, 2),
            (at(116.0 * s, y1), Icon::LayerRuler, false, 3),
            (at(right, y1), Icon::LayerNewMask, !info.has_mask, 4),
            (at(x1, y2), Icon::LayerTransfer, can_merge, 5),
            (at(x1 + p25, y2), Icon::LayerMerge, can_merge, 6),
            (at(x1 + 2.0 * p25, y2), Icon::LayerClear, is_raster, 7),
            (at(x1 + 3.0 * p25, y2), Icon::LayerDelete, can_delete, 8),
            (
                at(right, y2),
                Icon::LayerApplyMask,
                info.has_mask && !is_folder,
                9,
            ),
        ];
        for (rect, icon, on, k) in defs {
            if widgets::bare_icon_button(
                ui,
                &icons,
                rect,
                icon,
                on,
                Id::unique(("sumi-layer-btn", k)),
            )
            .clicked()
            {
                clicked = Some(k);
            }
        }
        app.icons = Some(icons);
        match clicked {
            Some(0) => app.new_layer(),
            Some(1) => app.new_pen_layer(),
            Some(2) => app.new_folder(),
            Some(4) => add_mask(app, MaskInit::RevealAll),
            Some(5) => app.merge_down(true),
            Some(6) => app.merge_down(false),
            Some(7) => app.clear_layer(),
            Some(8) => {
                app.apply(Command::DeleteLayer { layer: active });
            }
            Some(9) => {
                app.apply(Command::ApplyMask { layer: active });
            }
            _ => {}
        }
    }

    // the list and its scroll bars
    let sb = m.scroll_w;
    let list = Rect::from_min_max(
        pos2(boxr.min.x + 2.0, boxr.min.y + (52.0 * s).round()),
        pos2(boxr.max.x - 2.0 - sb - 1.0, boxr.max.y - 2.0 - sb - 1.0),
    );
    paint::fill(&p, list, LIST_BG);
    let vbar = r(list.max.x + 1.0, list.min.y, sb, list.height());
    let hbar = r(list.min.x, list.max.y + 1.0, list.width(), sb);
    paint::fill(
        &p,
        r(vbar.min.x, hbar.min.y, sb + 1.0, sb + 1.0),
        t::SCROLL_TRACK,
    );
    widgets::scroll_bar_off(&p, hbar, false);
    tree(app, ui, list, vbar, infos);
}

trait RoundUi {
    fn round_ui(self) -> Rect;
}

impl RoundUi for Rect {
    fn round_ui(self) -> Rect {
        paint::snap(self)
    }
}
