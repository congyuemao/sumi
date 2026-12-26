//! The layer panel contains 特殊效果, blend mode, opacity, four lock buttons,
//! 创建剪贴蒙版 and 指定为选区样本, then two rows of buttons above the layer list.
//!
//! Geometry at 100 %: rows 4 px
//! apart; labels 3 px in, controls 55 px in; the list's slots are 42 px tall
//! and 43 apart, 6 px in from the list's sides, children 16 px further in.
//! Row parts (from the slot's top left): eye cell (5, 4) 19×16, paint cell
//! (5, 22), thumbnail (27, 4) 34×34, text from x 64.
//!
//! What SAI keeps elsewhere and sumi still needs (moving layers, grouping,
//! mask commands) is in the rows' right-click menu, after SAI's own items.

use crate::app::App;
use crate::i18n::tr;
use crate::panels::blend_name;

fn display_blend_name(mode: BlendMode, common: bool) -> &'static str {
    if common {
        match mode {
            BlendMode::Shade => tr("线性加深 (SAI)"),
            BlendMode::Shine => tr("线性减淡 (SAI)"),
            BlendMode::ShadeShine => tr("线性光 (SAI)"),
            BlendMode::Burn => tr("颜色加深 (SAI)"),
            BlendMode::Dodge => tr("颜色减淡 (SAI)"),
            BlendMode::BurnDodge => tr("亮光 (SAI)"),
            _ => blend_name(mode),
        }
    } else {
        blend_name(mode)
    }
}
use crate::ui::icons::Icon;
use crate::ui::menu::MenuState;
use crate::ui::paint::{self, px, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};
use eframe::egui::{Id, Rect, Ui, pos2};
use sumi_core::{BlendMode, Command, Document, LayerId, LayerKind};

mod buttons;
mod commands;
mod effects;
mod list;
pub(crate) use list::step;
mod menu;
mod thumbs;
pub mod visibility;

use buttons::layer_box;
pub use commands::{add_mask, group, raise_layer};
use effects::effects;
pub use thumbs::Thumbs;

/// The 26 base modes and eight additional modes currently supported by sumi.
/// Extra modes are visible when enabled or used by the selected layer.
const BLEND_GROUPS: [&[BlendMode]; 8] = [
    &[BlendMode::Normal],
    &[BlendMode::Multiply, BlendMode::Screen, BlendMode::Overlay],
    &[BlendMode::Shade, BlendMode::Shine, BlendMode::ShadeShine],
    &[BlendMode::Burn, BlendMode::Dodge, BlendMode::BurnDodge],
    &[
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
    ],
    &[
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::DarkerColor,
        BlendMode::LighterColor,
    ],
    &[
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Subtract,
        BlendMode::Divide,
    ],
    &[
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ],
];
const BLEND_EXTRA: [BlendMode; 8] = [
    BlendMode::ColorBurn,
    BlendMode::LinearBurn,
    BlendMode::ColorDodge,
    BlendMode::LinearDodge,
    BlendMode::VividLight,
    BlendMode::LinearLight,
    BlendMode::TsHardMix,
    BlendMode::TsDifference,
];

pub(crate) fn show_extra_modes(enabled: bool, current: BlendMode) -> bool {
    enabled || BLEND_EXTRA.contains(&current)
}

/// The selectable modes, excluding separators and folder pass-through.
pub(crate) fn blend_mode_count(enabled: bool, current: BlendMode) -> usize {
    BLEND_GROUPS.iter().map(|g| g.len()).sum::<usize>()
        + if show_extra_modes(enabled, current) {
            BLEND_EXTRA.len()
        } else {
            0
        }
}

/// Undo-merge keys: one per (layer, property). [`widgets::drag_key`] adds the
/// drag, so that one slider drag is one step and the next drag another.
fn merge_key(layer: LayerId, field: u32) -> u64 {
    (u64::from(layer) << 8) | u64::from(field)
}

/// `SetLayer` changing only what is given.
fn set_layer(layer: LayerId) -> Command {
    Command::SetLayer {
        layer,
        name: None,
        opacity: None,
        visible: None,
        blend: None,
        clipping: None,
        pass_through: None,
        locks: None,
        selection_source: None,
    }
}

fn with(cmd: Command, f: impl FnOnce(&mut Command)) -> Command {
    let mut cmd = cmd;
    f(&mut cmd);
    cmd
}

/// Layers whose deletion would leave no raster layer.
fn deletable(doc: &Document, id: LayerId) -> bool {
    let Ok(l) = doc.layer(id) else {
        return false;
    };
    let inside = l.walk().iter().filter(|l| l.is_raster()).count();
    !(inside > 0 && doc.raster_count() == inside)
}

pub struct LayerProperties {
    pub id: LayerId,
    pub name: String,
    pub symmetry: Option<(u8, bool)>,
}

/// Panel state kept between frames.
#[derive(Default)]
pub struct LayerPanel {
    pub effects_open: bool,
    pub scroll: f32,
    pub context: MenuState,
    /// The layer the right-click menu is for.
    pub context_layer: Option<LayerId>,
    /// Buffered values for the layer properties dialog.
    pub props: Option<LayerProperties>,
    pub thumbs: Thumbs,
}

/// The whole layer panel in `rect` (below the navigator splitter).
pub fn layer_panel(app: &mut App, ui: &mut Ui, rect: Rect) {
    let mut locked = ui.new_child(
        eframe::egui::UiBuilder::new()
            .max_rect(ui.max_rect())
            .id_salt("mcp-edit-lock"),
    );
    if app.mcp_running() {
        locked.disable();
    }
    let ui = &mut locked;
    let m = app.metrics;
    let s = m.scale;
    let infos = app.doc.editor.document().layer_infos();
    let Some(info) = infos.iter().find(|i| i.id == app.doc.active_layer).cloned() else {
        return;
    };
    let x0 = rect.min.x;
    let w = rect.width();
    let lx = x0 + (3.0 * s).round();
    // SAI's 52 px label column, wider for a longer language (at most half
    // the panel, with a letter's gap before the controls); labels still
    // too wide are fitted
    let col = paint::label_column(
        ui.ctx(),
        &[tr("混合模式"), tr("不透明度"), tr("锁定")],
        m.font,
        (52.0 * s).round(),
        (9.0 * s).round(),
        (w * 0.5).round(),
    );
    let cx = lx + col;
    let cw = rect.max.x - (3.0 * s).round() - cx;
    // rows have 3 px (100 %) between them
    let gap = m.pad;
    let p = ui.painter().clone();

    // 特殊效果
    let hdr = r(x0, rect.min.y + 2.0, w, (16.0 * s).round());
    if widgets::section_header(
        ui,
        hdr,
        tr("特殊效果"),
        app.doc.layer_ui.effects_open,
        Id::unique("sumi-fx"),
        &m,
    ) {
        app.doc.layer_ui.effects_open = !app.doc.layer_ui.effects_open;
    }
    let mut y = hdr.max.y + 2.0;
    if app.doc.layer_ui.effects_open {
        y = effects(
            app,
            ui,
            x0 + (7.0 * s).round(),
            y + gap,
            rect.max.x - (3.0 * s).round(),
            &info,
        );
    }
    px(&p, x0, y, w, 1.0, t::SEPARATOR);
    y += 1.0 + gap;

    let blend_name = |mode| display_blend_name(mode, app.ui_cfg.common_blend_names);
    // 混合模式
    paint::text_fit(
        &p,
        lx,
        y + m.combo_h / 2.0,
        col - 2.0,
        tr("混合模式"),
        m.font,
        t::TEXT,
    );
    let folder = info.kind == LayerKind::Folder;
    let mut items: Vec<DropItem> = Vec::new();
    let mut modes: Vec<Option<BlendMode>> =
        Vec::with_capacity(blend_mode_count(app.ui_cfg.extra_blend_modes, info.blend) + 10);
    if folder {
        items.push(DropItem::Text(tr("穿透").into()));
        modes.push(None);
        items.push(DropItem::Sep);
        modes.push(None);
    }
    let extra_used = show_extra_modes(app.ui_cfg.extra_blend_modes, info.blend);
    for (gi, g) in BLEND_GROUPS.iter().enumerate() {
        if gi > 0 {
            items.push(DropItem::Sep);
            modes.push(None);
        }
        for &b in *g {
            items.push(DropItem::Text(blend_name(b).into()));
            modes.push(Some(b));
        }
    }
    if extra_used {
        items.push(DropItem::Sep);
        modes.push(None);
        for b in BLEND_EXTRA {
            items.push(DropItem::Text(blend_name(b).into()));
            modes.push(Some(b));
        }
    }
    let current = if folder && info.pass_through {
        None
    } else {
        Some(info.blend)
    };
    let sel = if current.is_none() {
        Some(0)
    } else {
        modes.iter().position(|b| *b == current && b.is_some())
    };
    let text = current.map_or(tr("穿透"), blend_name);
    if let Some(i) = widgets::combo(
        ui,
        r(cx, y, cw, m.combo_h),
        Id::unique("sumi-blend"),
        text,
        &items,
        sel,
        true,
        &m,
    ) && let Some(DropItem::Text(_)) = items.get(i)
    {
        let chosen = modes[i];
        if chosen != current || (folder && i == 0) {
            app.apply(with(set_layer(info.id), |c| {
                if let Command::SetLayer {
                    blend,
                    pass_through,
                    ..
                } = c
                {
                    match chosen {
                        None => *pass_through = Some(true),
                        Some(mode) => {
                            *blend = Some(mode);
                            if folder {
                                *pass_through = Some(false);
                            }
                        }
                    }
                }
            }));
        }
    }
    y += m.combo_h + gap;

    // 不透明度
    paint::text_fit(
        &p,
        lx,
        y + m.bar_h / 2.0,
        col - 2.0,
        tr("不透明度"),
        m.font,
        t::TEXT,
    );
    let pct = format!("{:.0}%", info.opacity * 100.0);
    if let Some(f) = widgets::value_bar(
        ui,
        r(cx, y, cw, m.bar_h),
        Id::unique("sumi-opacity"),
        info.opacity,
        &pct,
        true,
        &m,
    ) {
        let opacity = (f * 100.0).round() / 100.0;
        if (opacity - info.opacity).abs() > 1e-4 {
            app.apply_merging(
                with(set_layer(info.id), |c| {
                    if let Command::SetLayer { opacity: o, .. } = c {
                        *o = Some(opacity);
                    }
                }),
                widgets::drag_key(ui.ctx(), merge_key(info.id, 1)),
            );
        }
    }
    y += m.bar_h + gap;

    // 锁定
    let b = m.panel_btn;
    paint::text_fit(&p, lx, y + b / 2.0, col - 2.0, tr("锁定"), m.font, t::TEXT);
    let mut locks = info.locks;
    let before = locks;
    if let Some(icons) = app.icons.take() {
        let mut vals = [locks.alpha, locks.paint, locks.position, locks.all];
        let defs = [
            Icon::LockAlpha,
            Icon::LockPaint,
            Icon::LockMove,
            Icon::LockAll,
        ];
        for (i, icon) in defs.into_iter().enumerate() {
            let rect = r(cx + i as f32 * (b + 2.0), y, b, b);
            if widgets::flat_icon_toggle(
                ui,
                &icons,
                rect,
                icon,
                vals[i],
                Id::unique(("sumi-lock", i)),
            )
            .clicked()
            {
                vals[i] = !vals[i];
            }
        }
        [locks.alpha, locks.paint, locks.position, locks.all] = vals;
        app.icons = Some(icons);
    }
    if locks != before {
        app.apply(with(set_layer(info.id), |c| {
            if let Command::SetLayer { locks: l, .. } = c {
                *l = Some(locks);
            }
        }));
    }
    y += b + gap;

    // 创建剪贴蒙版 / 指定为选区样本: one row if both fit, else two; a
    // label too long for the panel wraps onto up to three lines
    let room = rect.max.x - 3.0 - lx;
    let (resp, size1) = widgets::check_box_lines(
        ui,
        pos2(lx, y),
        tr("创建剪贴蒙版"),
        info.clipping,
        true,
        Id::unique("sumi-clip"),
        &m,
        room,
        paint::WRAP_LINES,
    );
    let w1 = size1.x;
    if resp.clicked() {
        app.apply(with(set_layer(info.id), |c| {
            if let Command::SetLayer { clipping, .. } = c {
                *clipping = Some(!info.clipping);
            }
        }));
    }
    let second_w =
        m.check + (4.0 * s).round() + paint::text_width(ui.ctx(), tr("指定为选区样本"), m.font);
    let gap2 = (9.0 * s).round();
    let (sx, sy) = if size1.y <= m.check && lx + w1 + gap2 + second_w <= rect.max.x - 3.0 {
        (lx + w1 + gap2, y)
    } else {
        (lx, y + size1.y.max(m.check) + (4.0 * s).round())
    };
    let (resp, size2) = widgets::round_toggle_lines(
        ui,
        pos2(sx, sy),
        tr("指定为选区样本"),
        info.selection_source,
        Id::unique("sumi-selsrc"),
        &m,
        rect.max.x - 3.0 - sx,
        paint::WRAP_LINES,
    );
    if resp.clicked() {
        app.apply(with(set_layer(info.id), |c| {
            if let Command::SetLayer {
                selection_source, ..
            } = c
            {
                *selection_source = Some(!info.selection_source);
            }
        }));
    }
    let row1 = if sy == y { size1.y } else { 0.0 };
    y = sy + size2.y.max(row1).max(m.check) + gap;

    // a short column (high interface scale in a low window) keeps the box
    // its buttons and a few rows; the column clips what is left below
    // instead of the box climbing over the rows above
    let min_h = (120.0 * s).round();
    let boxr = Rect::from_min_max(pos2(x0, y), pos2(rect.max.x, rect.max.y.max(y + min_h)));
    layer_box(app, ui, boxr, &infos, &info);
}
