//! Layer context-menu actions and renaming.

use super::{add_mask, group, raise_layer, set_layer, with};
use crate::app::App;
use crate::i18n::tr;
use crate::ui::menu::{self, Entry};
use eframe::egui;
use sumi_core::{Command, LayerId, LayerInfo, LayerKind, MaskInit};

/// What the right-click menu of a row does.
#[derive(Clone, Debug, PartialEq)]
enum RowAct {
    None,
    Props,
    ShowAlone,
    MarkVisibility,
    Up,
    Down,
    Group,
    Ungroup,
    MergeFolder,
    AddMask(MaskInit),
    DeleteMask,
    ApplyMask,
    InvertMask,
    ToggleMask,
    EditMask(bool),
}

pub(super) fn context_menu(app: &mut App, ctx: &egui::Context, infos: &[LayerInfo]) {
    let Some(id) = app.doc.layer_ui.context_layer else {
        return;
    };
    let Some(info) = infos.iter().find(|i| i.id == id) else {
        app.doc.layer_ui.context.close();
        return;
    };
    let folder = info.kind == LayerKind::Folder;
    let has_mask = info.has_mask;
    let editing = app.doc.active_layer == id && app.doc.edit_mask;
    let has_sel = app.has_selection();
    let entries = vec![
        Entry::item(tr("取消(&X)"), "", true, RowAct::None),
        Entry::Sep,
        Entry::item(tr("属性(&R)"), "", true, RowAct::Props),
        Entry::item(
            tr("单独显示图层"),
            "",
            info.vector != Some(sumi_core::VectorKind::SymmetryRuler),
            RowAct::ShowAlone,
        ),
        Entry::item(
            if app
                .visibility_folder(id)
                .is_some_and(|f| app.doc.visibility.marked.contains(&f))
            {
                tr("取消标记为可见性目标")
            } else {
                tr("标记为可见性目标")
            },
            "",
            app.visibility_folder(id).is_some(),
            RowAct::MarkVisibility,
        ),
        Entry::Sep,
        Entry::item(tr("上移"), "Ctrl+[", true, RowAct::Up),
        Entry::item(tr("下移"), "Ctrl+]", true, RowAct::Down),
        Entry::item(tr("组合"), "", true, RowAct::Group),
        Entry::item(tr("解散图层组"), "", folder, RowAct::Ungroup),
        Entry::item(tr("合并图层组"), "", folder, RowAct::MergeFolder),
        Entry::Sep,
        Entry::sub(
            tr("图层蒙版"),
            vec![
                Entry::item(
                    tr("新建（全部显示）"),
                    "",
                    !has_mask,
                    RowAct::AddMask(MaskInit::RevealAll),
                ),
                Entry::item(
                    tr("新建（全部隐藏）"),
                    "",
                    !has_mask,
                    RowAct::AddMask(MaskInit::HideAll),
                ),
                Entry::item(
                    tr("从选区新建"),
                    "",
                    !has_mask && has_sel,
                    RowAct::AddMask(MaskInit::FromSelection),
                ),
                Entry::Sep,
                Entry::item(tr("删除蒙版"), "", has_mask, RowAct::DeleteMask),
                Entry::item(tr("应用蒙版"), "", has_mask && !folder, RowAct::ApplyMask),
                Entry::item(tr("反转蒙版"), "", has_mask, RowAct::InvertMask),
                Entry::item(
                    if info.mask_enabled {
                        tr("停用蒙版")
                    } else {
                        tr("启用蒙版")
                    },
                    "",
                    has_mask,
                    RowAct::ToggleMask,
                ),
                Entry::Sep,
                Entry::item(
                    if editing {
                        tr("改为编辑图层")
                    } else {
                        tr("改为编辑蒙版")
                    },
                    "",
                    has_mask,
                    RowAct::EditMask(!editing),
                ),
            ],
        ),
    ];
    let m = app.metrics;
    let Some(act) = menu::context(ctx, entries, &mut app.doc.layer_ui.context, &m) else {
        if !app.doc.layer_ui.context.is_open() {
            app.doc.layer_ui.context_layer = None;
        }
        return;
    };
    app.doc.layer_ui.context_layer = None;
    // the commands act on the clicked layer
    if act != RowAct::None && act != RowAct::Props && app.doc.active_layer != id {
        app.set_active(id, false);
    }
    match act {
        RowAct::None => {}
        RowAct::ShowAlone => app.show_layer_alone(id),
        RowAct::MarkVisibility => app.mark_visibility(id),
        RowAct::Props => app.open_layer_props(id),
        RowAct::Up => raise_layer(app, true),
        RowAct::Down => raise_layer(app, false),
        RowAct::Group => group(app, infos),
        RowAct::Ungroup => {
            app.apply(Command::Ungroup { folder: id });
        }
        RowAct::MergeFolder => {
            app.apply(Command::MergeFolder { folder: id });
        }
        RowAct::AddMask(init) => add_mask(app, init),
        RowAct::DeleteMask => {
            app.apply(Command::DeleteMask { layer: id });
        }
        RowAct::ApplyMask => {
            app.apply(Command::ApplyMask { layer: id });
        }
        RowAct::InvertMask => {
            app.apply(Command::InvertMask { layer: id });
        }
        RowAct::ToggleMask => {
            app.apply(Command::SetMaskEnabled {
                layer: id,
                enabled: !info.mask_enabled,
            });
        }
        RowAct::EditMask(on) => app.doc.edit_mask = on,
    }
}

impl App {
    /// Rename a layer (图层属性).
    pub fn rename_layer(&mut self, id: LayerId, name: String) {
        self.apply(with(set_layer(id), |c| {
            if let Command::SetLayer { name: n, .. } = c {
                *n = Some(name);
            }
        }));
    }
}
