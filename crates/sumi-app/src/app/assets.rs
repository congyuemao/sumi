//! SAI's asset folders (brush shapes, brush textures, papers) and importing
//! an artist's SAI tools (`settings\custool\nrm`).
//!
//! Explicit folders and SUMI_SAI_ASSETS supply read/write roots. By default,
//! materials are written to Sumi's own asset folder and SAI 2's settings
//! folder is also searched for existing assets.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sumi_core::saitool;
use sumi_core::texture::{self, AssetGroup, Kind};

use super::App;
use super::tools_store::ToolsFile;
use crate::i18n::{tr, trc, trf};

/// The asset names offered in the tool panel (scanned once per change of
/// folders, not every frame).
#[derive(Clone, Debug, Default)]
pub struct AssetLists {
    pub generation: u64,
    pub blot: Vec<String>,
    pub brushtex: Vec<String>,
    pub paper: Vec<String>,
    grouped: HashMap<Kind, Vec<AssetGroup>>,
}

impl AssetLists {
    pub fn scan() -> Self {
        let generation = texture::generation();
        let grouped: HashMap<_, _> = [
            Kind::Paper,
            Kind::BrushTexture,
            Kind::Blot,
            Kind::Bristle,
            Kind::BrushShape,
            Kind::Scatter,
        ]
        .into_iter()
        .map(|kind| (kind, texture::groups(kind)))
        .collect();
        let names = |kind| {
            grouped[&kind]
                .iter()
                .flat_map(|g| g.items.iter().cloned())
                .collect()
        };
        AssetLists {
            generation,
            blot: names(Kind::Blot),
            brushtex: names(Kind::BrushTexture),
            paper: names(Kind::Paper),
            grouped,
        }
    }

    pub fn groups(&self, kind: Kind) -> &[AssetGroup] {
        self.grouped
            .get(&kind)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

impl App {
    /// Use the configured asset folders (or the defaults) and list them.
    pub fn apply_asset_roots(&mut self) {
        if !self.ui_cfg.sai_assets.is_empty() {
            texture::set_roots(self.ui_cfg.sai_assets.clone());
        }
        self.assets = AssetLists::scan();
        // layers with paper look different now
        self.clear_document_tiles();
    }

    /// 其他 → SAI 素材文件夹: pick SAI's `settings` folder (or an `init`
    /// folder, or `SAIv2` above `settings`).
    pub fn choose_asset_folder(&mut self) {
        let Some(dir) = crate::ui::file_dialog::new()
            .set_title(tr(r"选择 SAI 素材文件夹（SAIv2\settings）")) // i18n: key
            .pick_folder()
        else {
            return;
        };
        let dir = settings_dir(&dir);
        self.ui_cfg.sai_assets = chosen_roots(texture::own_root(), dir.clone());
        self.apply_asset_roots();
        self.status = trf(
            "SAI 素材：{path}（形状 {shapes}，笔刷纹理 {textures}，纸张 {papers}）",
            &[
                ("path", &dir.display()),
                ("shapes", &self.assets.blot.len()),
                ("textures", &self.assets.brushtex.len()),
                ("papers", &self.assets.paper.len()),
            ],
        );
    }

    /// 其他 → 导入 SAI 工具: read a `custool\nrm` folder (or the `settings` /
    /// `SAIv2` folder above it). Every SAI tool group becomes a tool set
    /// after SAI's four; tools sumi does not have yet are skipped.
    pub fn import_sai_tools(&mut self) {
        let Some(dir) = crate::ui::file_dialog::new()
            .set_title(tr("选择 SAI 工具文件夹（custool、nrm 或 ink）"))
            .pick_folder()
        else {
            return;
        };
        self.status = self.import_tools_from(&dir);
    }

    /// Import from `dir`; returns the status line.
    pub fn import_tools_from(&mut self, dir: &Path) -> String {
        let nrm = custool_dir(dir);
        let mut folder = saitool::read_folder(&nrm);
        // When the parent folder is selected, also import its freehand pen presets.
        // Other ink entries include links to raster tools already read from nrm.
        let ink = nrm.with_file_name("ink");
        if nrm != dir && ink.is_dir() {
            let mut pens = saitool::read_folder(&ink);
            for group in &mut pens.groups {
                group
                    .tools
                    .retain(|(_, tool)| matches!(tool.tid.as_str(), "inkpen" | "binkpen"));
            }
            folder
                .groups
                .extend(pens.groups.into_iter().filter(|g| !g.tools.is_empty()));
            folder.warnings.extend(pens.warnings);
        }
        let (tools, sets) = (self.custom_tools.len(), self.extra_sets.len());
        let (added, skipped, same) = self.append_sai_tools(&folder);
        if let Some(why) = ToolsFile::over_limit(self.custom_tools.len(), self.extra_sets.len()) {
            self.custom_tools.truncate(tools);
            self.extra_sets.truncate(sets);
            return format!("⚠ {why}");
        }
        if added == 0 && same > 0 && skipped.is_empty() {
            return trf(
                "{path} 中的 SAI 工具已导入，未重复添加",
                &[("path", &nrm.display())],
            );
        }
        if added == 0 {
            return trf(
                "⚠ {path} 中没有可导入的 SAI 工具",
                &[("path", &nrm.display())],
            );
        }
        let groups = folder.groups.len();
        let unreadable = folder.warnings.len();
        match (skipped.len(), unreadable) {
            (0, 0) => trf(
                "已导入 {added} 个 SAI 工具（{groups} 组）",
                &[("added", &added), ("groups", &groups)],
            ),
            (0, _) => trf(
                "已导入 {added} 个 SAI 工具（{groups} 组）；{unreadable} 个文件无法读取",
                &[
                    ("added", &added),
                    ("groups", &groups),
                    ("unreadable", &unreadable),
                ],
            ),
            (count, 0) => trf(
                "已导入 {added} 个 SAI 工具（{groups} 组）；已跳过 sumi 尚不支持的工具 {count} 个：{names}",
                &[
                    ("added", &added),
                    ("groups", &groups),
                    ("count", &count),
                    ("names", &skipped.join(tr("、"))),
                ],
            ),
            (count, _) => trf(
                "已导入 {added} 个 SAI 工具（{groups} 组）；已跳过 sumi 尚不支持的工具 {count} 个：{names}；{unreadable} 个文件无法读取",
                &[
                    ("added", &added),
                    ("groups", &groups),
                    ("count", &count),
                    ("names", &skipped.join(tr("、"))),
                    ("unreadable", &unreadable),
                ],
            ),
        }
    }
}

/// The folders to search once the user chose `dir`. The configured list
/// replaces the default one, so sumi's own folder has to be in it: without
/// it every asset the user made or imported would vanish, and layers and
/// brushes that use one would lose their texture. It comes first because new
/// assets are written to the first folder, and an installed program's folder
/// is not the place for them.
fn chosen_roots(own: Option<PathBuf>, dir: PathBuf) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = own.into_iter().collect();
    if !roots.contains(&dir) {
        roots.push(dir);
    }
    roots
}

#[test]
fn choosing_an_asset_folder_keeps_the_users_own_assets() {
    let own = PathBuf::from("own");
    let dir = PathBuf::from("chosen");
    assert_eq!(
        chosen_roots(Some(own.clone()), dir.clone()),
        [own.clone(), dir.clone()]
    );
    assert_eq!(chosen_roots(Some(own.clone()), own.clone()), [own]);
    assert_eq!(chosen_roots(None, dir.clone()), [dir]);
}

/// `SAIv2` → `SAIv2\settings`; anything else as it is.
fn settings_dir(dir: &Path) -> PathBuf {
    let s = dir.join("settings");
    if s.is_dir() { s } else { dir.to_path_buf() }
}

/// The `custool\nrm` folder at or below `dir`.
fn custool_dir(dir: &Path) -> PathBuf {
    for c in [
        dir.join("settings").join("custool").join("nrm"),
        dir.join("custool").join("nrm"),
        dir.join("nrm"),
    ] {
        if c.is_dir() {
            return c;
        }
    }
    dir.to_path_buf()
}

pub struct AssetPicker<'a> {
    pub items: Vec<crate::ui::widgets::DropItem>,
    keys: Vec<Option<(Kind, &'a str)>>,
}

impl AsRef<[crate::ui::widgets::DropItem]> for AssetPicker<'_> {
    fn as_ref(&self) -> &[crate::ui::widgets::DropItem] {
        &self.items
    }
}

#[test]
fn picker_keeps_asset_keys_aligned_with_grouped_rows() {
    let mut assets = AssetLists::default();
    for kind in [Kind::Blot, Kind::Bristle] {
        assets.grouped.insert(
            kind,
            vec![AssetGroup {
                name: "group".into(),
                items: vec!["same".into()],
            }],
        );
    }
    let picker = assets.picker(&["plain"], &[(Kind::Blot, ""), (Kind::Bristle, "B ")]);
    assert_eq!(picker.as_ref().len(), 5);
    for i in 0..3 {
        assert_eq!(picker.asset(i), None);
    }
    assert_eq!(picker.index(Kind::Blot, "same"), Some(3));
    assert_eq!(picker.asset(4), Some((Kind::Bristle, "same")));
}

impl<'a> AssetPicker<'a> {
    pub fn asset(&self, row: usize) -> Option<(Kind, &'a str)> {
        self.keys.get(row).copied().flatten()
    }

    pub fn index(&self, kind: Kind, name: &str) -> Option<usize> {
        self.keys.iter().position(|&key| key == Some((kind, name)))
    }
}

impl AssetLists {
    pub fn picker<'a>(&'a self, builtins: &[&str], kinds: &[(Kind, &str)]) -> AssetPicker<'a> {
        use crate::ui::widgets::DropItem;
        let mut picker = AssetPicker {
            items: builtins
                .iter()
                .map(|s| DropItem::Text((*s).into()))
                .collect(),
            keys: vec![None; builtins.len()],
        };
        if !builtins.is_empty() {
            picker.items.push(DropItem::Sep);
            picker.keys.push(None);
        }
        // Brush form subtypes share a SAI group. Keep the kind on each selectable row.
        let mut sections = Vec::<&str>::new();
        for &(kind, _) in kinds {
            for group in self.groups(kind) {
                if !group.name.is_empty()
                    && !group.items.is_empty()
                    && !sections.contains(&group.name.as_str())
                {
                    sections.push(&group.name);
                }
            }
        }
        let named = !sections.is_empty();
        if kinds.iter().any(|(kind, _)| {
            self.groups(*kind)
                .iter()
                .any(|g| g.name.is_empty() && !g.items.is_empty())
        }) {
            sections.push("");
        }
        for section in sections {
            if named {
                picker.items.push(DropItem::Disabled(if section.is_empty() {
                    tr("未分组").into()
                } else {
                    section.to_owned()
                }));
                picker.keys.push(None);
            }
            for &(kind, prefix) in kinds {
                if let Some(group) = self.groups(kind).iter().find(|g| g.name == section) {
                    for name in &group.items {
                        picker
                            .items
                            .push(DropItem::Text(format!("{prefix}{}", asset_label(name))));
                        picker.keys.push(Some((kind, name.as_str())));
                    }
                }
            }
        }
        picker
    }
}

/// An asset's name as shown: the names of SAI's and sumi's default assets
/// in the interface language (their files keep the Chinese names, which
/// tools refer to); any other name as it is.
pub fn asset_label(name: &str) -> &str {
    match name {
        "sumi 石墨" => trc("素材名", "sumi 石墨"), // i18n: keep (pattern)
        "sumi 棉纸" => trc("素材名", "sumi 棉纸"), // i18n: keep (pattern)
        "sumi 砂纸" => trc("素材名", "sumi 砂纸"), // i18n: keep (pattern)
        "sumi 湿边" => trc("素材名", "sumi 湿边"), // i18n: keep (pattern)
        "sumi 榛形" => trc("素材名", "sumi 榛形"), // i18n: keep (pattern)
        "sumi 斜头" => trc("素材名", "sumi 斜头"), // i18n: keep (pattern)
        "图画纸" => trc("素材名", "图画纸"),       // i18n: keep (pattern)
        "画布" => trc("素材名", "画布"),           // i18n: keep (pattern)
        "水彩1" => trc("素材名", "水彩1"),         // i18n: keep (pattern)
        "水彩2" => trc("素材名", "水彩2"),         // i18n: keep (pattern)
        "渗化" => trc("素材名", "渗化"),           // i18n: keep (pattern)
        "渗化和杂色" => trc("素材名", "渗化和杂色"), // i18n: keep (pattern)
        "圆笔" => trc("素材名", "圆笔"),           // i18n: keep (pattern)
        "平笔" => trc("素材名", "平笔"),           // i18n: keep (pattern)
        "平面" => trc("素材名", "平面"),           // i18n: keep (pattern)
        "水彩洇染" => trc("素材名", "水彩洇染"),   // i18n: keep (pattern)
        "星" => trc("素材名", "星"),               // i18n: keep (pattern)
        _ => name,
    }
}
