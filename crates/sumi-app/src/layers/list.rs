//! Layer rows, selection, and drag-and-drop placement.

use super::menu::context_menu;

use crate::app::App;
use crate::i18n::{tr, trf};
use crate::panels::blend_name;
use crate::ui::icons::Icon;
use crate::ui::paint::{self, px, r};
use crate::ui::theme::{self as t, Metrics};
use crate::ui::widgets;
use eframe::egui::{self, Color32, Id, Pos2, Rect, Sense, Ui, pos2, vec2};
use std::collections::HashSet;
use sumi_core::selection::Combine;
use sumi_core::{Command, LayerId, LayerInfo, LayerKind};

pub(super) const LIST_BG: Color32 = Color32::from_rgb(0xb0, 0xb0, 0xb0);
const CELL_EDGE: Color32 = Color32::from_rgb(0x94, 0x94, 0x94);
const FOLDER_FILL: Color32 = Color32::from_rgb(0xf0, 0xf0, 0xe8);
const FOLDER_EDGE: Color32 = Color32::from_rgb(0x73, 0x72, 0x6c);
const FOLDER_MODE: Color32 = Color32::from_rgb(0x80, 0x00, 0x60);
const MULTI_FILL: Color32 = Color32::from_rgb(0xf6, 0xf6, 0xff);
const CLIP_COLOR: Color32 = Color32::from_rgb(0xe0, 0x40, 0x70);

/// Where a dragged layer would land.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DropAt {
    Above(usize),
    Below(usize),
    Into(usize),
}

/// The layers as the panel lists them: top first, each open folder
/// followed by its own layers (top first).
pub(super) fn display_order<'a>(
    infos: &'a [LayerInfo],
    collapsed: &HashSet<LayerId>,
) -> Vec<&'a LayerInfo> {
    fn go<'a>(
        infos: &'a [LayerInfo],
        parent: Option<LayerId>,
        collapsed: &HashSet<LayerId>,
        out: &mut Vec<&'a LayerInfo>,
    ) {
        let mut level: Vec<&LayerInfo> = infos.iter().filter(|i| i.parent == parent).collect();
        level.sort_by_key(|i| std::cmp::Reverse(i.index));
        for i in level {
            out.push(i);
            if i.kind == LayerKind::Folder && !collapsed.contains(&i.id) {
                go(infos, Some(i.id), collapsed, out);
            }
        }
    }
    let mut out = Vec::with_capacity(infos.len());
    go(infos, None, collapsed, &mut out);
    out
}

/// The layer one row above (`up`) or below `from` in the panel. Layers of
/// a closed folder have no row and are passed over, also when `from` itself
/// is in one.
pub(crate) fn step(
    infos: &[LayerInfo],
    collapsed: &HashSet<LayerId>,
    from: LayerId,
    up: bool,
) -> Option<LayerId> {
    let all = display_order(infos, &HashSet::new());
    let shown: HashSet<LayerId> = display_order(infos, collapsed)
        .iter()
        .map(|i| i.id)
        .collect();
    let at = all.iter().position(|i| i.id == from)?;
    let (above, rest) = all.split_at(at);
    let has_row = |i: &&&LayerInfo| shown.contains(&i.id);
    if up {
        above.iter().rev().find(has_row)
    } else {
        rest[1..].iter().find(has_row)
    }
    .map(|i| i.id)
}

fn drop_target(placed: &[(Rect, &LayerInfo)], clip: Rect, p: Pos2) -> Option<DropAt> {
    if !clip.contains(p) {
        return None;
    }
    let (i, (rect, info)) = placed
        .iter()
        .enumerate()
        .find(|(_, (r, _))| r.y_range().contains(p.y))?;
    let f = (p.y - rect.top()) / rect.height();
    Some(if info.kind == LayerKind::Folder {
        if f < 0.25 {
            DropAt::Above(i)
        } else if f > 0.75 {
            DropAt::Below(i)
        } else {
            DropAt::Into(i)
        }
    } else if f < 0.5 {
        DropAt::Above(i)
    } else {
        DropAt::Below(i)
    })
}

/// The `MoveLayer` that puts `dragged` where `d` points.
fn drop_command(
    app: &App,
    infos: &[LayerInfo],
    placed: &[(Rect, &LayerInfo)],
    dragged: LayerId,
    d: DropAt,
) -> Option<Command> {
    let doc = app.doc.editor.document();
    let from = infos.iter().find(|i| i.id == dragged)?;
    let children = |id: LayerId| infos.iter().filter(|i| i.parent == Some(id)).count();
    // (parent, index among the siblings as they are now, before the move)
    let (parent, index) = match d {
        DropAt::Above(i) => {
            let t = placed[i].1;
            (t.parent, t.index + 1)
        }
        DropAt::Below(i) => {
            let t = placed[i].1;
            if t.kind == LayerKind::Folder && !app.doc.collapsed.contains(&t.id) && t.children > 0 {
                // just under an open folder's row = on top inside it
                (Some(t.id), children(t.id))
            } else {
                (t.parent, t.index)
            }
        }
        DropAt::Into(i) => {
            let t = placed[i].1;
            (Some(t.id), children(t.id))
        }
    };
    if parent.is_some_and(|p| doc.contains(dragged, p)) {
        return None;
    }
    // indices count after the move: leaving a slot below shifts them down
    let index = if from.parent == parent && from.index < index {
        index - 1
    } else {
        index
    };
    if from.parent == parent && from.index == index {
        return None;
    }
    Some(Command::MoveLayer {
        layer: dragged,
        parent,
        index,
    })
}

/// Parts of a row.
struct RowParts {
    slot: Rect,
    eye: Rect,
    paint: Rect,
    thumb: Rect,
    mask: Option<Rect>,
    text_x: f32,
}

fn row_parts(slot: Rect, info: &LayerInfo, m: &Metrics) -> RowParts {
    let s = m.scale;
    let q = |v: f32| (v * s).round();
    let eye = r(slot.min.x + q(5.0), slot.min.y + q(4.0), m.cell_w, m.cell_h);
    let paint = r(eye.min.x, slot.min.y + q(22.0), m.cell_w, m.cell_h);
    let tsize = m.thumb + 2.0;
    let thumb = r(slot.min.x + q(27.0), slot.min.y + q(4.0), tsize, tsize);
    let mask = info
        .has_mask
        .then(|| r(thumb.max.x + q(3.0), thumb.min.y, tsize, tsize));
    let text_x = mask.map_or(slot.min.x + q(64.0), |mr| mr.max.x + q(3.0));
    RowParts {
        slot,
        eye,
        paint,
        thumb,
        mask,
        text_x,
    }
}

pub(super) fn tree(app: &mut App, ui: &mut Ui, list: Rect, vbar: Rect, infos: &[LayerInfo]) {
    let m = app.metrics;
    let s = m.scale;
    let rows = display_order(infos, &app.doc.collapsed);
    let ids: HashSet<LayerId> = infos.iter().map(|i| i.id).collect();
    app.doc.layer_ui.thumbs.retain(&ids);
    let pitch = m.layer_slot + 1.0;
    let content_h = rows.len() as f32 * pitch + 4.0;
    let max_scroll = (content_h - list.height()).max(0.0);
    // the wheel scrolls the list
    let hover = ui
        .ctx()
        .pointer_hover_pos()
        .is_some_and(|p| list.contains(p));
    if hover {
        let d = ui.input(|i| i.smooth_scroll_delta.y);
        if d != 0.0 {
            app.doc.layer_ui.scroll -= d;
        }
    }
    app.doc.layer_ui.scroll = app.doc.layer_ui.scroll.clamp(0.0, max_scroll);
    if let Some(v) = widgets::scroll_bar(
        ui,
        vbar,
        Id::unique("sumi-layer-vscroll"),
        true,
        content_h,
        list.height(),
        app.doc.layer_ui.scroll,
    ) {
        app.doc.layer_ui.scroll = v;
    }
    let active = app.doc.active_layer;
    let target_mask = app.edit_target() == sumi_core::Target::Mask;
    let painter = ui.painter_at(list);
    let mut placed: Vec<(Rect, &LayerInfo)> = Vec::with_capacity(rows.len());
    let mut dropped = false;
    let inset = (6.0 * s).round();
    let indent = (16.0 * s).round();
    let state = app.doc.editor.state_id();
    let ctx = ui.ctx().clone();
    for (i, info) in rows.iter().copied().enumerate() {
        let top = list.min.y + 2.0 + i as f32 * pitch - app.doc.layer_ui.scroll;
        let slot = Rect::from_min_max(
            pos2(list.min.x + inset + info.depth as f32 * indent, top),
            pos2(list.max.x - inset, top + m.layer_slot),
        );
        placed.push((slot, info));
        if slot.max.y < list.min.y || slot.min.y > list.max.y {
            continue;
        }
        let parts = row_parts(slot, info, &m);
        let thumbs = if info.kind == LayerKind::Folder {
            (None, None)
        } else {
            let n = m.thumb as usize;
            let doc = app.doc.editor.document();
            let a = app
                .doc
                .layer_ui
                .thumbs
                .get(&ctx, doc, info.id, n, false, state);
            let b = if info.has_mask {
                app.doc
                    .layer_ui
                    .thumbs
                    .get(&ctx, doc, info.id, n, true, state)
            } else {
                None
            };
            (a, b)
        };
        let multi = app.doc.multi.contains(&info.id)
            || app.doc.layer_ui.context_layer == Some(info.id)
                && app.doc.layer_ui.context.is_open();
        paint_row(
            app,
            &painter,
            &parts,
            info,
            info.id == active,
            multi,
            target_mask,
            thumbs,
        );

        let vis = slot.intersect(list);
        let resp = ui.interact(
            vis,
            Id::unique(("sumi-layer-row", info.id)),
            Sense::click_and_drag(),
        );
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            row_clicked(app, ui, info, &parts, pos);
        }
        if resp.double_clicked()
            && !app.ui_cfg.disable_double_click
            && !parts
                .eye
                .contains(resp.interact_pointer_pos().unwrap_or_default())
        {
            app.open_layer_props(info.id);
        }
        if resp.secondary_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            app.doc.layer_ui.context_layer = Some(info.id);
            app.doc.layer_ui.context.open_at(pos);
        }
        if resp.drag_started() {
            app.doc.layer_drag = Some(info.id);
        }
        if app.doc.layer_drag == Some(info.id) && resp.drag_stopped() {
            dropped = true;
        }
    }
    context_menu(app, &ctx, infos);

    let Some(dragged) = app.doc.layer_drag else {
        return;
    };
    let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
    let drop = pointer.and_then(|p| drop_target(&placed, list.intersect(ui.clip_rect()), p));
    if let Some(d) = drop {
        let c = t::SEL_EDGE;
        match d {
            DropAt::Above(i) => {
                let rr = placed[i].0;
                px(&painter, rr.min.x, rr.min.y - 1.0, rr.width(), 2.0, c);
            }
            DropAt::Below(i) => {
                let rr = placed[i].0;
                px(&painter, rr.min.x, rr.max.y, rr.width(), 2.0, c);
            }
            DropAt::Into(i) => {
                paint::frame(&painter, placed[i].0, c);
                paint::frame(&painter, placed[i].0.shrink(1.0), c);
            }
        }
    }
    if dropped || !ui.input(|i| i.pointer.any_down()) {
        app.doc.layer_drag = None;
        if drop.is_none()
            && let Some(p) = pointer
        {
            app.layer_dropped = Some((dragged, p, ui.ctx().cumulative_frame_nr()));
        }
        if let Some(d) = drop
            && let Some(cmd) = drop_command(app, infos, &placed, dragged, d)
        {
            app.apply(cmd);
        }
    }
}

fn row_clicked(app: &mut App, ui: &Ui, info: &LayerInfo, parts: &RowParts, p: Pos2) {
    let m = ui.input(|i| i.modifiers);
    if parts.eye.contains(p) {
        if m.alt && info.vector != Some(sumi_core::VectorKind::SymmetryRuler) {
            app.show_layer_alone(info.id);
        } else {
            app.toggle_layer_visibility(info.id);
        }
        return;
    }
    if info.kind == LayerKind::Folder && parts.thumb.contains(p) {
        if !app.doc.collapsed.remove(&info.id) {
            app.doc.collapsed.insert(info.id);
        }
        return;
    }
    if m.command {
        // SAI: Ctrl+click selects by the layer's opacity
        app.select_from_layer(info.id, Combine::from_modifiers(m.shift, m.alt));
        return;
    }
    if m.shift {
        if info.id != app.doc.active_layer && !app.doc.multi.remove(&info.id) {
            app.doc.multi.insert(info.id);
        }
        return;
    }
    app.doc.multi.clear();
    let on_mask = parts.mask.is_some_and(|r| r.contains(p));
    let on_pixels = parts.thumb.contains(p);
    let mask = if on_mask {
        true
    } else if on_pixels {
        false
    } else {
        info.id == app.doc.active_layer && app.doc.edit_mask
    };
    app.set_active(info.id, mask);
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    app: &App,
    p: &egui::Painter,
    parts: &RowParts,
    info: &LayerInfo,
    active: bool,
    multi: bool,
    target_mask: bool,
    thumbs: (Option<egui::TextureId>, Option<egui::TextureId>),
) {
    let m = &app.metrics;
    let slot = parts.slot;
    let folder = info.kind == LayerKind::Folder;
    let symmetry = app
        .doc
        .editor
        .document()
        .layer(info.id)
        .ok()
        .and_then(|l| l.symm.as_deref());
    let symmetry_ruler = symmetry.is_some();
    let perspective_ruler = info.vector == Some(sumi_core::VectorKind::PerspectiveRuler)
        && app
            .doc
            .editor
            .document()
            .layer(info.id)
            .is_ok_and(|l| l.pers.is_some());
    let cell_edge = if active { t::SEL_EDGE } else { CELL_EDGE };
    if folder {
        folder_shape(p, slot, active, multi);
    } else if active {
        paint::sai_box(p, slot, &paint::SELECTED);
        notch(p, slot);
    } else {
        let fill = if multi { MULTI_FILL } else { Color32::WHITE };
        paint::fill(p, slot.shrink(1.0), fill);
        notch(p, slot.shrink(1.0));
    }
    // eye cell and paint cell
    for (cell, show) in [(parts.eye, info.visible), (parts.paint, active && !folder)] {
        paint::fill(p, cell, Color32::WHITE);
        paint::frame(p, cell, cell_edge);
        let icon = if cell == parts.eye {
            Icon::EyeRow
        } else {
            Icon::LockPaint
        };
        if cell == parts.eye && info.vector == Some(sumi_core::VectorKind::SymmetryRuler) {
            if show {
                p.circle_filled(cell.center(), 3.5 * m.scale, t::SEL_EDGE);
            }
        } else if show && let Some(icons) = &app.icons {
            icons.draw_in(p, icon, cell, Color32::WHITE);
        }
    }
    if folder {
        if app.doc.visibility.marked.contains(&info.id) {
            p.circle_filled(parts.paint.center(), 3.0 * m.scale, FOLDER_MODE);
        }
        // the open / closed triangle where the thumbnail would be
        let open = !app.doc.collapsed.contains(&info.id);
        let c = parts.thumb.center();
        if open {
            paint::tri_down(p, c, (15.0 * m.scale).round().max(15.0), Color32::BLACK);
        } else {
            paint::tri_right(p, c, (15.0 * m.scale).round().max(15.0), Color32::BLACK);
        }
    } else {
        let th = parts.thumb;
        paint::fill(p, th, Color32::WHITE);
        let editing_mask = active && target_mask;
        let edge = if active && !editing_mask {
            t::SEL_EDGE
        } else {
            CELL_EDGE
        };
        paint::frame(p, th, edge);
        if symmetry_ruler {
            crate::app::symmruler::paint_thumbnail(p, th);
        } else if perspective_ruler {
            crate::app::persruler::paint_thumbnail(p, th);
        } else if info.grid.is_some() {
            crate::app::persgrid::paint_thumbnail(p, th);
        } else if let Some(id) = thumbs.0 {
            p.image(
                id,
                th.shrink(1.0),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        if active && !editing_mask && info.has_mask {
            paint::frame(p, th.expand(1.0), t::SEL_EDGE);
        }
        if let Some(mr) = parts.mask {
            paint::fill(p, mr, Color32::WHITE);
            if let Some(id) = thumbs.1 {
                p.image(
                    id,
                    mr.shrink(1.0),
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            paint::frame(p, mr, if editing_mask { t::SEL_EDGE } else { CELL_EDGE });
            if editing_mask {
                paint::frame(p, mr.expand(1.0), t::SEL_EDGE);
            }
            if !info.mask_enabled {
                let red = egui::Stroke::new(1.0, Color32::from_rgb(0xe0, 0x20, 0x20));
                p.line_segment(
                    [
                        mr.left_top() + vec2(1.0, 1.0),
                        mr.right_bottom() - vec2(1.0, 1.0),
                    ],
                    red,
                );
                p.line_segment(
                    [
                        mr.right_top() + vec2(-1.0, 1.0),
                        mr.left_bottom() + vec2(1.0, -1.0),
                    ],
                    red,
                );
            }
        }
        if info.clipping {
            px(
                p,
                parts.thumb.min.x - 3.0,
                parts.thumb.min.y,
                2.0,
                parts.thumb.height(),
                CLIP_COLOR,
            );
        }
    }
    // name, blend mode, opacity
    let s = m.scale;
    let mut x = parts.text_x;
    if info.kind == LayerKind::Vector
        && info.grid.is_none()
        && !perspective_ruler
        && !symmetry_ruler
        && let Some(icons) = &app.icons
    {
        icons.draw(
            p,
            Icon::PenLayer,
            pos2(x, slot.min.y + (2.0 * s).round()),
            Color32::WHITE,
        );
        x += icons.size(Icon::PenLayer).x + 1.0;
    }
    let name_c = if info.visible {
        t::TEXT
    } else {
        Color32::from_gray(0x80)
    };
    let name_cy = slot.min.y + (10.0 * s).round();
    let clip = p.with_clip_rect(Rect::from_min_max(
        slot.min,
        pos2(slot.max.x - 2.0, slot.max.y),
    ));
    let w = paint::text_at(&clip, x, name_cy, &info.name, m.font, name_c);
    if info.vector.is_some() && info.grid.is_none() && !perspective_ruler && !symmetry_ruler {
        paint::text_at(
            &clip,
            x + w + 4.0,
            name_cy,
            tr("（只保留）"),
            m.font_small,
            Color32::from_gray(0x80),
        );
    }
    // Show the current ruler settings on every ruler row, as in SAI 2.
    if let Some(ruler) = symmetry {
        let y = slot.min.y + (21.0 * s).round();
        let label = trf("{n}分割", &[("n", &ruler.divisions)]);
        let width = paint::text_at(&clip, parts.text_x, y, &label, m.font_small, t::TEXT);
        if ruler.mirror {
            paint::text_at(
                &clip,
                parts.text_x + width + 4.0 * s,
                y,
                tr("轴对称"),
                m.font_small,
                Color32::from_rgb(0x60, 0x80, 0),
            );
        }
        return;
    }
    let mode = if folder && info.pass_through {
        tr("穿透")
    } else {
        blend_name(info.blend)
    };
    let mode_c = if folder { FOLDER_MODE } else { t::TEXT };
    paint::text_at(
        &clip,
        parts.text_x,
        slot.min.y + (21.0 * s).round(),
        mode,
        m.font_small,
        mode_c,
    );
    paint::text_at(
        &clip,
        parts.text_x,
        slot.min.y + (32.0 * s).round(),
        &format!("{:.0}%", info.opacity * 100.0),
        m.font_small,
        t::TEXT,
    );
}

/// SAI's rows have one-pixel notches at the corners.
fn notch(p: &egui::Painter, rr: Rect) {
    for (x, y) in [
        (rr.min.x, rr.min.y),
        (rr.max.x - 1.0, rr.min.y),
        (rr.min.x, rr.max.y - 1.0),
        (rr.max.x - 1.0, rr.max.y - 1.0),
    ] {
        px(p, x, y, 1.0, 1.0, LIST_BG);
    }
}

/// A folder row: a tab-like shape whose lower half reaches 3 px further
/// out on both sides, corners cut.
fn folder_shape(p: &egui::Painter, slot: Rect, active: bool, multi: bool) {
    let (fill, edge) = if active {
        (t::SEL_FILL, t::SEL_EDGE)
    } else if multi {
        (Color32::from_rgb(0xe8, 0xe7, 0xe0), FOLDER_EDGE)
    } else {
        (FOLDER_FILL, FOLDER_EDGE)
    };
    let (x0, y0, x1, y1) = (slot.min.x, slot.min.y, slot.max.x - 1.0, slot.max.y - 1.0);
    let mid = (y0 + slot.height() * 0.45).round();
    // rows: left edge steps out by 3 px at `mid`, right edge 3 px out
    for y in (y0 as i32)..=(y1 as i32) {
        let y = y as f32;
        let mut l = if y < mid { x0 } else { x0 - 3.0 };
        let mut r_ = x1 + 3.0;
        // cut corners
        if y == y0 {
            l += 2.0;
            r_ -= 2.0;
        } else if y == y0 + 1.0 {
            l += 1.0;
            r_ -= 1.0;
        } else if y == mid {
            l += 2.0;
        } else if y == mid + 1.0 {
            l += 1.0;
        } else if y == y1 {
            l += 2.0;
            r_ -= 2.0;
        } else if y == y1 - 1.0 {
            l += 1.0;
            r_ -= 1.0;
        }
        let edge_row = y == y0 || y == y1;
        px(
            p,
            l,
            y,
            r_ - l + 1.0,
            1.0,
            if edge_row { edge } else { fill },
        );
        if !edge_row {
            px(p, l, y, 1.0, 1.0, edge);
            px(p, r_, y, 1.0, 1.0, edge);
        }
    }
    // the step between the halves
    px(p, x0 - 3.0, mid, 3.0, 1.0, edge);
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    #[test]
    fn layer_drop_requires_a_visible_list_point() {
        let doc = sumi_core::Document::new(8, 8, None).unwrap();
        let infos = doc.layer_infos();
        let row = r(0.0, 0.0, 100.0, 40.0);
        let clip = r(0.0, 0.0, 100.0, 30.0);
        let placed = [(row, &infos[0])];
        assert!(matches!(
            drop_target(&placed, clip, pos2(50.0, 25.0)),
            Some(DropAt::Below(0))
        ));
        assert!(drop_target(&placed, clip, pos2(400.0, 25.0)).is_none());
        assert!(drop_target(&placed, clip, pos2(50.0, 35.0)).is_none());
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;
    use sumi_core::{Document, Editor, Outcome};

    /// Up and down follow the rows of the panel, folders included.
    #[test]
    fn stepping_follows_the_rows() {
        let mut ed = Editor::new(Document::new(8, 8, None).unwrap());
        let bottom = ed.document().layers[0].id;
        let mut add = |cmd| match ed.apply(cmd).unwrap() {
            Outcome::LayerAdded { layer } => layer,
            o => panic!("{o:?}"),
        };
        let raster = |above, parent| Command::AddLayer {
            name: None,
            above,
            parent,
        };
        let folder = add(Command::AddFolder {
            name: None,
            above: Some(bottom),
            parent: None,
            pass_through: false,
        });
        let c1 = add(raster(None, Some(folder)));
        let c2 = add(raster(Some(c1), Some(folder)));
        let top = add(raster(Some(folder), None));
        let infos = ed.document().layer_infos();
        // as listed: top, folder, c2, c1, bottom
        let rows = [top, folder, c2, c1, bottom];
        let open = HashSet::new();
        for pair in rows.windows(2) {
            assert_eq!(step(&infos, &open, pair[0], false), Some(pair[1]));
            assert_eq!(step(&infos, &open, pair[1], true), Some(pair[0]));
        }
        assert_eq!(step(&infos, &open, top, true), None);
        assert_eq!(step(&infos, &open, bottom, false), None);
        // a closed folder is one row, also from inside it
        let closed = HashSet::from([folder]);
        assert_eq!(step(&infos, &closed, bottom, true), Some(folder));
        assert_eq!(step(&infos, &closed, folder, false), Some(bottom));
        assert_eq!(step(&infos, &closed, c1, true), Some(folder));
        assert_eq!(step(&infos, &closed, c1, false), Some(bottom));
    }
}
