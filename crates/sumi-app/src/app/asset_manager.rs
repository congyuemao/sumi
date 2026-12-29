//! Asset operations and the SAI-style preset manager.
//!
//! Unlike a property sheet, manager buttons act immediately. Closing the
//! window discards the manager state but never rolls back an operation.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, vec2};
use sumi_core::texture::{self, ImageType, Kind};

use super::{App, assets::AssetLists};
use crate::i18n::{tr, trc, trf};
use crate::ui::dialog::{self as dlg, Answer};

#[path = "../ui/color_assets.rs"]
mod color_assets;

fn categories() -> [(Kind, &'static str); 6] {
    [
        (Kind::Paper, tr("纸张质感")),
        (Kind::BrushTexture, tr("笔刷纹理")),
        (Kind::Blot, tr("笔刷形状(渗化)")),
        (Kind::Bristle, tr("鬃毛")),
        (Kind::Scatter, tr("散布")),
        (Kind::BrushShape, tr("笔刷形状")),
    ]
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Category {
    #[default]
    Swatches,
    ScratchBooks,
    Texture(usize),
    Tools,
}

#[derive(Default)]
pub struct AssetManager {
    category: Category,
    colors: color_assets::ColorAssetManager,
    set: usize,
    /// SAI's 自定义工具 - 普通图层 / 钢笔图层 / 形状图层.
    tools: Option<super::tools_store::ToolCategory>,
    selected: Option<String>,
    tool: Option<usize>,
    rename: String,
    set_name: String,
    confirm: Option<(Kind, String)>,
    /// The custom tool (by uid) or tool group a question is shown for.
    delete_tool: Option<u64>,
    delete_set: Option<usize>,
    message: String,
    generation: u64,
    group: String,
    new_group: String,
    previews: HashMap<(Kind, String), Option<egui::TextureHandle>>,
}

impl AssetManager {
    fn select_texture(&mut self, name: Option<String>) {
        self.selected = name;
        self.confirm = None;
    }
    fn request_delete(&mut self, kind: Kind) {
        self.confirm = self.selected.clone().map(|name| (kind, name));
    }
}

impl AssetManager {
    fn select_category(&mut self, index: usize) {
        // Even clicking the current category resets the texture controls.
        self.category = Category::Texture(index);
        self.selected = None;
        self.group.clear();
        self.new_group.clear();
        self.tool = None;
        self.confirm = None;
    }

    fn categories(&mut self, ui: &mut egui::Ui, categories: &[(Kind, &str)], scale: f32) {
        ui.set_width(160. * scale);
        self.show_color_categories(ui);
        for (i, (_, label)) in categories.iter().enumerate() {
            if ui
                .selectable_label(self.category == Category::Texture(i), *label)
                .clicked()
            {
                self.select_category(i);
            }
        }
        ui.separator();
        if ui
            .selectable_label(
                self.category == Category::Tools,
                trc("asset_manager", "工具"),
            )
            .clicked()
        {
            self.category = Category::Tools;
            self.confirm = None;
            self.delete_tool = None;
            self.delete_set = None;
        }
    }

    fn group_row(&mut self, ui: &mut egui::Ui, kind: Kind, groups: &[texture::AssetGroup]) {
        ui.horizontal(|ui| {
            ui.label(tr("分组"));
            egui::ComboBox::from_id_salt("asset-group")
                .selected_text(group_label(&self.group))
                .show_ui(ui, |ui| {
                    for group in groups {
                        if ui
                            .selectable_value(
                                &mut self.group,
                                group.name.clone(),
                                group_label(&group.name),
                            )
                            .changed()
                        {
                            self.select_texture(None);
                        }
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.new_group)
                    .desired_width(90.)
                    .hint_text(tr("组名")),
            );
            if ui
                .add_enabled(
                    !self.new_group.trim().is_empty(),
                    egui::Button::new(tr("新建组")),
                )
                .clicked()
            {
                match texture::create_group(kind, self.new_group.trim()).map_err(shown) {
                    Ok(()) => {
                        self.group = self.new_group.trim().to_owned();
                        self.new_group.clear();
                        self.select_texture(None);
                        self.message.clear();
                    }
                    Err(e) => self.message = e,
                }
            }
            if let Some(name) = &self.selected {
                ui.menu_button(tr("移至分组"), |ui| {
                    for group in groups.iter().filter(|g| g.name != self.group) {
                        if ui.button(group_label(&group.name)).clicked() {
                            match texture::move_to_group(kind, name, &group.name).map_err(shown) {
                                Ok(()) => {
                                    self.group.clone_from(&group.name);
                                    self.message.clear();
                                }
                                Err(e) => self.message = e,
                            }
                            ui.close();
                            break;
                        }
                    }
                });
            }
        });
    }

    fn texture_list(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        kind: Kind,
        groups: &[texture::AssetGroup],
        height: f32,
    ) {
        // Use the post-combo group but the same list snapshot as the combo.
        // New groups are incorporated by the normal asset refresh.
        let names = groups
            .iter()
            .find(|g| g.name == self.group)
            .map_or(&[][..], |group| &group.items[..]);
        egui::ScrollArea::vertical()
            .id_salt("asset-items")
            .max_height(height - 125.)
            .show_rows(ui, 54., names.len(), |ui, range| {
                for i in range {
                    let name = &names[i];
                    let preview = self
                        .previews
                        .entry((kind, name.clone()))
                        .or_insert_with(|| asset_preview(ctx, kind, name));
                    ui.horizontal(|ui| {
                        if let Some(t) = preview {
                            ui.allocate_ui(vec2(48., 48.), |ui| {
                                ui.image((t.id(), t.size_vec2()));
                            });
                        } else {
                            ui.allocate_space(vec2(48., 48.));
                        }
                        if ui
                            .selectable_label(self.selected.as_ref() == Some(name), name)
                            .clicked()
                        {
                            // The cache entry is borrowed by this row. Update only
                            // the two selection fields, as in select_texture.
                            self.selected = Some(name.clone());
                            self.confirm = None;
                        }
                    });
                }
            });
        if names.is_empty() {
            ui.label(tr("此组没有素材"));
        }
    }
}

fn asset_preview(ctx: &egui::Context, kind: Kind, name: &str) -> Option<egui::TextureHandle> {
    let t = texture::texture(kind, name)?;
    let (size, gray) = preview_pixels(&t);
    Some(ctx.load_texture(
        format!("asset-{kind:?}-{name}"),
        egui::ColorImage::from_gray(size, &gray),
        egui::TextureOptions::LINEAR,
    ))
}

/// Input textures have nonzero dimensions. Keep the integer cell edges
/// and truncate each mean so odd trailing rows and columns contribute.
fn preview_pixels(t: &texture::Texture) -> ([usize; 2], Vec<u8>) {
    let scale = (48. / t.width.max(t.height) as f32).min(1.);
    let w = (t.width as f32 * scale).max(1.) as usize;
    let h = (t.height as f32 * scale).max(1.) as usize;
    let mut gray = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (x0, x1) = (
                x * t.width / w,
                ((x + 1) * t.width / w).max(x * t.width / w + 1),
            );
            let (y0, y1) = (
                y * t.height / h,
                ((y + 1) * t.height / h).max(y * t.height / h + 1),
            );
            let mut sum = 0u64;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    sum += u64::from(t.gray[yy * t.width + xx]);
                }
            }
            gray.push((sum / ((x1 - x0) * (y1 - y0)) as u64) as u8);
        }
    }
    ([w, h], gray)
}

pub(super) fn sampleable_layer(layer: &sumi_core::Layer) -> bool {
    layer.is_raster() || (!layer.is_folder() && !layer.tiles.is_empty())
}

pub struct AssetCreation {
    kind: Kind,
    mode: ImageType,
    pub name: String,
    error: String,
}

fn group_label(name: &str) -> &str {
    if name.is_empty() {
        tr("未分组")
    } else {
        name
    }
}

/// Refuse a picture the brushes could not use, instead of copying it and
/// reporting success for an asset that then never appears in any list.
fn check_asset_bmp(kind: Kind, bytes: &[u8]) -> Result<(), String> {
    if kind == Kind::Bristle {
        // Bristles are positions, not grey levels, and have their own format.
        return match texture::hairs_from_bmp(bytes) {
            Some(_) => Ok(()),
            None => Err(tr(
                "鬃毛素材须为 63 × 63 像素的 24 位或 32 位 BMP，且至少含有一个黑色毛点。",
            )
            .into()),
        };
    }
    let picture = (bytes.get(28..30) == Some(&[8, 0]))
        .then(|| texture::Texture::from_bmp(bytes))
        .flatten()
        .ok_or_else(|| tr("请选择有效的 8 位 BMP 素材。"))?;
    if kind == Kind::BrushTexture {
        // Larger ones still load for old pictures but are not offered.
        kind.validate_asset_size(picture.width as u32, picture.height as u32)
            .map_err(|e| crate::i18n::error_text(&e))?;
    }
    Ok(())
}

/// Move an asset to `folder` under a free name, with the settings file that
/// belongs to the picture of a scattering brush: left behind, it would
/// silently apply to the next picture of the same name. Returns the moves
/// made, the picture first; on an error nothing has moved.
fn move_to_deleted(
    kind: Kind,
    name: &str,
    source: &Path,
    folder: &Path,
) -> std::io::Result<Vec<(PathBuf, PathBuf)>> {
    let settings = source.with_extension("ini");
    let settings = (matches!(kind, Kind::Scatter | Kind::BrushShape) && settings.is_file())
        .then_some(settings);
    let mut target = folder.join(format!("{name}.bmp"));
    let mut suffix = 1;
    while target.exists() || (settings.is_some() && target.with_extension("ini").exists()) {
        target = folder.join(format!("{name}-{suffix}.bmp"));
        suffix += 1;
    }
    std::fs::rename(source, &target)?;
    let mut moved = vec![(source.to_owned(), target.clone())];
    if let Some(settings) = settings {
        let to = target.with_extension("ini");
        if let Err(e) = std::fs::rename(&settings, &to) {
            std::fs::rename(&target, source)?;
            return Err(e);
        }
        moved.push((settings, to));
    }
    Ok(moved)
}

/// Probe actual write access, including ACLs, without overwriting any file.
fn writable_folder(kind: Kind, roots: &[PathBuf]) -> Result<PathBuf, String> {
    for root in roots {
        let folder = root.join(kind.folders()[0]);
        if std::fs::create_dir_all(&folder).is_err() {
            continue;
        }
        let probe = folder.join(format!(".sumi-write-{}", std::process::id()));
        if let Ok(file) = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
        {
            drop(file);
            std::fs::remove_file(probe).map_err(|e| e.to_string())?;
            return Ok(folder);
        }
    }
    Err(tr("没有可写的素材文件夹，请先设置 SAI 素材文件夹。").into())
}

impl App {
    pub fn open_asset_creation(&mut self, kind: Kind) {
        let Ok(layer) = self.doc.editor.document().layer(self.doc.active_layer) else {
            return;
        };
        if sampleable_layer(layer) {
            self.asset_creation = Some(AssetCreation {
                kind,
                mode: kind.default_image_type(),
                name: self
                    .doc
                    .file
                    .as_deref()
                    .and_then(Path::file_stem)
                    .and_then(|n| n.to_str())
                    .unwrap_or(&layer.props.name)
                    .to_owned(),
                error: String::new(),
            });
        }
    }

    pub fn confirm_asset_creation(&mut self) {
        let Some(d) = &mut self.asset_creation else {
            return;
        };
        // In SAI 2, confirming ARGB scatter mode (4) closes the dialog
        // without writing a file or adding a picture to the catalog.
        if d.kind == Kind::Scatter && d.mode == ImageType::Argb {
            self.asset_creation = None;
            self.status = tr("ARGB 散布选项已确认，未生成素材文件").into();
            return;
        }
        match texture::create_from_layer(
            self.doc.editor.document(),
            self.doc.active_layer,
            d.kind,
            d.mode,
            &d.name,
        ) {
            Ok(path) => {
                self.status = trf("已保存素材：{path}", &[("path", &path.display())]);
                if let Some(m) = &mut self.asset_manager {
                    m.category = Category::Texture(
                        categories()
                            .iter()
                            .position(|(kind, _)| *kind == d.kind)
                            .unwrap(),
                    );
                    m.group.clear();
                    m.select_texture(path.file_stem().map(|s| s.to_string_lossy().into_owned()));
                    m.message.clone_from(&self.status);
                }
                self.asset_creation = None;
                self.assets = AssetLists::scan();
                self.clear_document_tiles();
            }
            Err(e) => d.error = e.to_string(),
        }
    }

    pub fn asset_creation_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.asset_creation else {
            return;
        };
        let title = match d.kind {
            Kind::Paper => tr("新建图层纸张质感"),
            Kind::Scatter => tr("新建散布图像"),
            Kind::BrushTexture => tr("新建笔刷纹理"),
            _ => tr("新建笔刷形状"),
        };
        let m = self.metrics;
        let answer = dlg::show(
            ctx,
            "asset-creation",
            title,
            vec2(440., 322.),
            true,
            &m,
            |ui, content| {
                let body = content.shrink(10. * m.scale);
                ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tr("名称"));
                        ui.add(
                            egui::TextEdit::singleline(&mut d.name)
                                .id(egui::Id::unique("asset-creation-name")),
                        );
                    });
                    if matches!(d.kind, Kind::Blot | Kind::BrushShape | Kind::Bristle) {
                        ui.horizontal(|ui| {
                            ui.label(tr("笔形"));
                            for (kind, label) in [
                                (Kind::Blot, tr("渗化")),
                                (Kind::BrushShape, tr("形状")),
                                (Kind::Bristle, tr("鬃毛")),
                            ] {
                                if ui.radio_value(&mut d.kind, kind, label).changed() {
                                    d.mode = kind.default_image_type();
                                    d.error.clear();
                                }
                            }
                        });
                    }
                    if d.kind == Kind::Bristle {
                        ui.label(tr("63 × 63 像素，1 至 63 个黑色毛点"));
                    } else {
                        ui.label(tr("取样方式"));
                        for (mode, label) in [
                            (ImageType::WhiteOnBlack, tr("黑色背景上的白色")),
                            (ImageType::BlackOnWhite, tr("白色背景上的黑色")),
                            (ImageType::Alpha, tr("图层图像（仅 Alpha）")),
                        ] {
                            ui.radio_value(&mut d.mode, mode, label);
                        }
                        if d.kind == Kind::Scatter {
                            let (rect, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 17.0 * m.scale),
                                egui::Sense::hover(),
                            );
                            if dlg::radio(
                                ui,
                                rect.min,
                                tr("图层图像（ARGB）"),
                                d.mode == ImageType::Argb,
                                true,
                                egui::Id::unique("asset-scatter-argb"),
                                &m,
                            )
                            .0
                            {
                                d.mode = ImageType::Argb;
                                d.error.clear();
                            }
                        }
                    }
                    if !d.error.is_empty() {
                        ui.colored_label(egui::Color32::DARK_RED, &d.error);
                    }
                });
                dlg::footer(
                    ui,
                    content,
                    &m,
                    &[(tr("确定"), !d.name.trim().is_empty()), (tr("取消"), true)],
                )
                .map(|i| if i == 0 { Answer::Ok } else { Answer::Cancel })
            },
        );
        match answer {
            Some(Answer::Ok) => self.confirm_asset_creation(),
            Some(Answer::Cancel) => self.asset_creation = None,
            None => {}
        }
    }

    pub fn open_asset_manager(&mut self) {
        self.refresh_managed_assets();
        self.ui_cfg.ensure_swatch_sets();
        self.asset_manager = Some(AssetManager::default());
    }

    fn refresh_managed_assets(&mut self) {
        texture::refresh();
        self.assets = AssetLists::scan();
        self.clear_document_tiles();
    }

    /// Shared by the picker and the isolated self-test. Never replace an asset.
    pub fn add_managed_asset(&mut self, kind: Kind, source: &Path) -> Result<PathBuf, String> {
        let bytes = std::fs::read(source).map_err(|e| e.to_string())?;
        if !source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("bmp"))
        {
            return Err(tr("请选择有效的 8 位 BMP 素材。").into());
        }
        check_asset_bmp(kind, &bytes)?;
        let name = source
            .file_stem()
            .and_then(|n| n.to_str())
            .ok_or_else(|| tr("无效文件名"))?;
        if texture::path(kind, name).is_some() {
            return Err(tr("同名素材已存在，请先重命名文件。").into());
        }
        // Adding always targets the user's first root; do not silently write elsewhere.
        let folder = writable_folder(kind, &[texture::write_root().map_err(shown)?])?;
        let target = folder.join(source.file_name().ok_or_else(|| tr("无效文件名"))?);
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| e.to_string())?;
        if let Err(e) = file.write_all(&bytes) {
            drop(file);
            let _ = std::fs::remove_file(&target);
            return Err(e.to_string());
        }
        drop(file);
        self.refresh_managed_assets();
        Ok(target)
    }

    /// Move the resolved file into its own root's deleted directory.
    pub fn delete_managed_asset(&mut self, kind: Kind, name: &str) -> Result<PathBuf, String> {
        let source = texture::path(kind, name).ok_or_else(|| tr("素材不存在"))?;
        let root = texture::roots()
            .into_iter()
            .find(|r| {
                kind.folders()
                    .iter()
                    .any(|f| source.parent() == Some(r.join(f).as_path()))
            })
            .ok_or_else(|| tr("找不到素材所属文件夹"))?;
        if root != texture::write_root().map_err(shown)? {
            return Err(tr("只能删除当前素材文件夹里的素材。").into());
        }
        let folder = root.join("deleted").join(kind.folders()[0]);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let moved = move_to_deleted(kind, name, &source, &folder).map_err(|e| e.to_string())?;
        if let Err(e) = texture::remove_group_membership(kind, name).map_err(shown) {
            for (from, to) in moved.iter().rev() {
                std::fs::rename(to, from).map_err(|undo| {
                    trf(
                        "{error}；恢复素材失败：{undo}",
                        &[("error", &e), ("undo", &undo)],
                    )
                })?;
            }
            return Err(e);
        }
        let target = moved[0].1.clone();
        self.refresh_managed_assets();
        Ok(target)
    }

    pub fn asset_manager_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.asset_manager.take() else {
            return;
        };
        if d.generation != texture::generation() {
            d.previews.clear();
            d.generation = texture::generation();
        }
        let m = self.metrics;
        let categories = categories();
        let answer = dlg::show(
            ctx,
            "asset-manager",
            tr("素材/工具管理器"),
            vec2(790., 550.),
            true,
            &m,
            |ui, content| {
                let body = egui::Rect::from_min_max(
                    content.min + vec2(8., 8.),
                    content.max - vec2(8., 70.) * m.scale,
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            d.categories(ui, &categories, m.scale);
                        });
                        ui.separator();
                        if let Category::Texture(index) = d.category {
                            let kind = categories[index].0;
                            ui.vertical(|ui| {
                                // Commands can rescan assets. Borrow groups only after
                                // confirmation has also had a chance to remove one.
                                self.manager_texture_commands(ui, &mut d, kind);
                                let groups = self.assets.groups(kind);
                                d.group_row(ui, kind, groups);
                                d.texture_list(ui, ctx, kind, groups, body.height());
                            });
                        } else if d.category == Category::Tools {
                            self.manager_tools(ui, &mut d, body.height());
                        } else {
                            self.manager_color_assets(ui, &mut d, body.height());
                        }
                    });
                });
                let msg = egui::Rect::from_min_max(
                    egui::pos2(content.min.x + 8., content.max.y - 65. * m.scale),
                    content.max - vec2(8., 35.) * m.scale,
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(msg), |ui| {
                    ui.label(&d.message);
                });
                dlg::footer(ui, content, &m, &[(tr("完成"), true)]).map(|_| Answer::Ok)
            },
        );
        if answer.is_none() {
            self.asset_manager = Some(d);
        }
    }

    fn manager_texture_commands(&mut self, ui: &mut egui::Ui, d: &mut AssetManager, kind: Kind) {
        ui.horizontal(|ui| {
            if ui.button(tr("打开文件夹")).clicked() {
                d.message = match texture::write_root()
                    .map_err(shown)
                    .and_then(|root| writable_folder(kind, &[root]))
                    .and_then(|p| {
                        std::process::Command::new(if cfg!(windows) {
                            "explorer"
                        } else {
                            "xdg-open"
                        })
                        .arg(p)
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                    }) {
                    Ok(()) => String::new(),
                    Err(e) => e,
                };
            }
            if ui.button(tr("从图层制作…")).clicked() {
                self.open_asset_creation(kind);
            }
            if ui.button(tr("添加…")).clicked()
                && let Some(p) = self
                    .file_dialog(false)
                    .add_filter(
                        if kind == Kind::Bristle {
                            "BMP"
                        } else {
                            tr("8 位 BMP")
                        },
                        &["bmp"],
                    )
                    .pick_file()
            {
                d.message = match self.add_managed_asset(kind, &p) {
                    Ok(_) => {
                        d.select_texture(p.file_stem().and_then(|n| n.to_str()).map(str::to_owned));
                        d.group.clear();
                        tr("已添加素材").into()
                    }
                    Err(e) => e,
                };
            }
            if ui
                .add_enabled(d.selected.is_some(), egui::Button::new(tr("删除")))
                .clicked()
            {
                d.request_delete(kind);
            }
            if ui.button(tr("重新扫描")).clicked() {
                self.refresh_managed_assets();
                d.selected = None;
                d.confirm = None;
            }
        });
        // A request made immediately above shows the named prompt this frame.
        if let Some((kind, name)) = d.confirm.clone() {
            ui.label(trf(
                "将素材“{name}”移入 deleted 文件夹？",
                &[("name", &name)],
            ));
            ui.horizontal(|ui| {
                if ui.button(tr("确认删除")).clicked() {
                    d.message = match self.delete_managed_asset(kind, &name) {
                        Ok(p) => {
                            d.selected = None;
                            trf("已移至 {path}", &[("path", &p.display())])
                        }
                        Err(e) => e,
                    };
                    d.confirm = None;
                }
                if ui.button(tr("取消")).clicked() {
                    d.confirm = None;
                }
            });
        }
    }

    fn manager_tools(&mut self, ui: &mut egui::Ui, d: &mut AssetManager, height: f32) {
        ui.vertical(|ui| {
            ui.set_width(150.);
            egui::ScrollArea::vertical()
                .id_salt("manager-sets")
                .max_height(height - 115. - if d.delete_set.is_some() { 110. } else { 0. })
                .show(ui, |ui| {
                    use super::tools_store::ToolCategory;
                    for category in [ToolCategory::Raster, ToolCategory::Pen, ToolCategory::Shape] {
                        let (title, labels): (&str, Vec<String>) = match category {
                            ToolCategory::Raster => (
                                tr("普通图层"),
                                [tr("基本"), tr("二值"), tr("Ver.1"), tr("画具风")]
                                    .iter()
                                    .map(|s| s.to_string())
                                    .chain(self.extra_sets.clone())
                                    .collect(),
                            ),
                            ToolCategory::Pen => (
                                tr("钢笔图层"),
                                [tr("基本"), tr("二值"), tr("Ver.1")]
                                    .iter()
                                    .map(|s| s.to_string())
                                    .collect(),
                            ),
                            ToolCategory::Shape => (tr("形状图层"), vec![tr("基本").into()]),
                        };
                        ui.label(title);
                        let current = d.tools.unwrap_or(ToolCategory::Raster);
                        for (set, label) in labels.iter().enumerate() {
                            if ui
                                .selectable_label(d.set == set && current == category, label)
                                .clicked()
                            {
                                d.set = set;
                                d.tools = Some(category);
                                d.tool = None;
                                d.delete_tool = None;
                                d.delete_set = None;
                                d.set_name = label.clone();
                            }
                        }
                    }
                });
            let raster = d
                .tools
                .is_none_or(|c| c == super::tools_store::ToolCategory::Raster);
            ui.add_enabled_ui(raster && d.set >= 4, |ui| {
                ui.text_edit_singleline(&mut d.set_name);
                if ui.button(tr("重命名组")).clicked()
                    && !d.set_name.trim().is_empty()
                    && let Some(n) = self.extra_sets.get_mut(d.set - 4)
                {
                    *n = d.set_name.trim().into();
                }
                if ui.button(tr("删除组")).clicked() {
                    d.delete_set = Some(d.set);
                }
            });
            if let Some(set) = d.delete_set {
                match self
                    .delete_set_text(set)
                    .map(|text| confirm_delete(ui, &text))
                {
                    Some(None) => {}
                    Some(Some(true)) => {
                        self.delete_tool_set(set);
                        d.set = 0;
                        d.tool = None;
                        d.delete_set = None;
                    }
                    Some(Some(false)) | None => d.delete_set = None,
                }
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            let mut indices: Vec<_> = self
                .custom_tools
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    c.set == d.set
                        && c.category()
                            == d.tools.unwrap_or(super::tools_store::ToolCategory::Raster)
                })
                .map(|(i, c)| (c.cell, i))
                .collect();
            indices.sort_unstable();
            egui::ScrollArea::vertical()
                .id_salt("manager-tools")
                .max_height(height - 110. - if d.delete_tool.is_some() { 60. } else { 0. })
                .show(ui, |ui| {
                    for &(_, i) in &indices {
                        let c = &self.custom_tools[i];
                        let kind = c.kind_name();
                        if ui
                            .selectable_label(
                                d.tool == Some(i),
                                format!("{}\n{} · {}", c.display_name(), c.note, kind),
                            )
                            .clicked()
                        {
                            d.tool = Some(i);
                            d.delete_tool = None;
                            d.rename = c.display_name().into();
                        }
                    }
                });
            if indices.is_empty() {
                ui.label(tr("此组没有自定义工具"));
            }
            if let Some(i) = d.tool.filter(|i| indices.iter().any(|(_, n)| n == i)) {
                ui.text_edit_singleline(&mut d.rename);
                ui.horizontal(|ui| {
                    if ui.button(tr("重命名")).clicked()
                        && !d.rename.trim().is_empty()
                        && d.rename.trim() != self.custom_tools[i].display_name()
                    {
                        self.custom_tools[i].name = d.rename.trim().into();
                    }
                    // Factory tools stay, as in the tool grid's menu.
                    let own = self.custom_tools[i].factory_preset().is_none();
                    if ui.add_enabled(own, egui::Button::new(tr("删除"))).clicked() {
                        d.delete_tool = Some(self.custom_tools[i].uid);
                    }
                });
                if d.delete_tool == Some(self.custom_tools[i].uid) {
                    let text = self.delete_tool_text(i);
                    if let Some(yes) = confirm_delete(ui, &text) {
                        d.delete_tool = None;
                        if yes {
                            self.delete_custom(i);
                            d.tool = None;
                        }
                    }
                }
                if d.tool.is_some() {
                    let pos = indices.iter().position(|(_, n)| *n == i).unwrap();
                    ui.horizontal(|ui| {
                        for (label, next) in [
                            (tr("上移"), pos.checked_sub(1)),
                            (tr("下移"), (pos + 1 < indices.len()).then_some(pos + 1)),
                        ] {
                            if ui
                                .add_enabled(next.is_some(), egui::Button::new(label))
                                .clicked()
                                && let Some(next) = next
                            {
                                let j = indices[next].1;
                                let cell = self.custom_tools[i].cell;
                                self.custom_tools[i].cell = self.custom_tools[j].cell;
                                self.custom_tools[j].cell = cell;
                            }
                        }
                    });
                }
            }
        });
    }
}

/// The question before something is deleted, in the window itself. Returns
/// the answer once a button is clicked.
fn confirm_delete(ui: &mut egui::Ui, text: &str) -> Option<bool> {
    ui.add(egui::Label::new(text).wrap());
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("确认删除")).clicked() {
            Some(true)
        } else if ui.button(tr("取消")).clicked() {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

/// An asset error from sumi-core in the interface language.
fn shown(n: sumi_core::Notice) -> String {
    crate::i18n::error_text(&n)
}

#[cfg(test)]
mod delete_tests {
    use super::*;

    #[test]
    fn reselecting_the_category_clears_a_pending_delete_and_group_fields() {
        let mut manager = AssetManager {
            category: Category::Texture(0),
            selected: Some("A".into()),
            group: "G".into(),
            new_group: "draft".into(),
            tool: Some(1),
            ..Default::default()
        };
        manager.request_delete(Kind::Paper);
        manager.select_category(0);
        assert!(manager.confirm.is_none());
        assert!(manager.selected.is_none());
        assert!(manager.tool.is_none());
        assert!(manager.group.is_empty() && manager.new_group.is_empty());
    }

    #[test]
    fn preview_preserves_small_assets_and_averages_the_last_partial_cell() {
        let mut texture = texture::Texture {
            width: 2,
            height: 1,
            gray: vec![10, 27],
        };
        assert_eq!(preview_pixels(&texture), ([2, 1], vec![10, 27]));
        texture.width = 49;
        texture.gray = vec![0; 49];
        texture.gray[48] = 255;
        let (size, gray) = preview_pixels(&texture);
        assert_eq!(size, [48, 1]);
        assert_eq!(gray[47], 127);
    }

    #[test]
    fn only_pictures_the_brushes_can_use_are_added() {
        let gray = |side: usize| {
            texture::Texture {
                width: side,
                height: side,
                gray: vec![0; side * side],
            }
            .to_bmp()
        };
        // 63 x 63 pixels in 24 bits, all black but for the padding
        let mut bristle = gray(63)[..54].to_vec();
        bristle[10..14].copy_from_slice(&54u32.to_le_bytes());
        bristle[28..30].copy_from_slice(&24u16.to_le_bytes());
        bristle.resize(54 + 192 * 63, 0);
        assert!(check_asset_bmp(Kind::Bristle, &bristle).is_ok());
        assert!(check_asset_bmp(Kind::Bristle, &gray(63)).is_err());
        assert!(check_asset_bmp(Kind::Paper, &bristle).is_err());
        assert!(check_asset_bmp(Kind::Paper, &gray(1025)).is_ok());
        assert!(check_asset_bmp(Kind::BrushTexture, &gray(1024)).is_ok());
        assert!(check_asset_bmp(Kind::BrushTexture, &gray(1025)).is_err());
    }

    #[test]
    fn a_deleted_picture_takes_its_settings_along() {
        let dir = crate::settings_file::tests::TempDir::new("asset-delete");
        let deleted = dir.0.join("deleted");
        std::fs::create_dir(&deleted).unwrap();
        for (round, name) in ["a.b", "a.b-1"].into_iter().enumerate() {
            let source = dir.0.join("a.b.bmp");
            std::fs::write(&source, [round as u8]).unwrap();
            std::fs::write(dir.0.join("a.b.ini"), "Count=2").unwrap();
            let moved = move_to_deleted(Kind::Scatter, "a.b", &source, &deleted).unwrap();
            assert_eq!(moved[0].1, deleted.join(format!("{name}.bmp")));
            assert!(deleted.join(format!("{name}.ini")).is_file());
            assert_eq!(dir.names(), ["deleted"]);
        }
        // a file beside a paper texture has nothing to do with it
        std::fs::write(dir.0.join("p.bmp"), "").unwrap();
        std::fs::write(dir.0.join("p.ini"), "").unwrap();
        move_to_deleted(Kind::Paper, "p", &dir.0.join("p.bmp"), &deleted).unwrap();
        assert_eq!(dir.names(), ["deleted", "p.ini"]);
    }

    #[test]
    fn creating_an_asset_cancels_the_named_deletion() {
        let mut manager = AssetManager::default();
        manager.select_texture(Some("A".into()));
        manager.request_delete(Kind::Paper);
        assert_eq!(manager.confirm, Some((Kind::Paper, "A".into())));
        manager.select_texture(Some("B".into()));
        assert!(manager.confirm.is_none());
        assert_eq!(manager.selected.as_deref(), Some("B"));
    }
}
