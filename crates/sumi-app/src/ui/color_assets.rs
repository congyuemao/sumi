//! Swatch and scratch-raster catalogs for the color panel and the asset manager.
use std::collections::HashMap;
use std::io::Write;

use eframe::egui::{self, Rect, vec2};
use sumi_core::io;

use super::{App, AssetManager, Category};
use crate::app::scratchpad::ScratchPad;
use crate::i18n::{tr, trc, trf};
use crate::ui::config::{MAX_SCRATCH_BOOKS, ScratchBook, SwatchSet, UiConfig};

#[derive(Default)]
pub(super) struct ColorAssetManager {
    group: usize,
    group_name: String,
    item_name: String,
    confirm_group: bool,
    pending_delete: Option<(ColorAsset, String)>,
    scratch_previews: HashMap<u64, Option<egui::TextureHandle>>,
}

#[derive(Clone, Copy, PartialEq)]
enum ColorAsset {
    Book(u64),
    Swatch(usize),
}

impl AssetManager {
    pub(super) fn show_color_categories(&mut self, ui: &mut egui::Ui) {
        // The first two rows open separate swatch and scratch book catalogs, as in SAI 2.
        for (category, label) in [
            (Category::Swatches, trc("asset_manager", "色板")),
            (Category::ScratchBooks, tr("便签薄")),
        ] {
            if ui
                .selectable_label(self.category == category, label)
                .clicked()
            {
                self.category = category;
                self.colors.group = 0;
                self.colors.group_name.clear();
                self.colors.item_name.clear();
                self.confirm = None;
                self.colors.pending_delete = None;
                self.colors.confirm_group = false;
                self.message.clear();
            }
        }
    }
}

impl UiConfig {
    fn color_items(&self, books: bool) -> Vec<(&String, usize)> {
        if books {
            self.scratch_books
                .iter()
                .map(|item| (&item.name, item.group))
                .collect()
        } else {
            self.swatch_sets
                .iter()
                .map(|item| (&item.name, item.group))
                .collect()
        }
    }

    fn color_groups(&self, books: bool) -> &[String] {
        if books {
            &self.scratch_groups
        } else {
            &self.swatch_groups
        }
    }

    fn color_groups_mut(&mut self, books: bool) -> &mut Vec<String> {
        if books {
            &mut self.scratch_groups
        } else {
            &mut self.swatch_groups
        }
    }

    fn move_active_color_item(&mut self, books: bool, group: usize) {
        if books {
            self.scratch_books[self.active_scratch_book].group = group;
        } else {
            self.swatch_sets[self.active_swatch_set].group = group;
        }
    }

    // Move the members of a deleted group to group zero, as in SAI 2.
    fn remove_color_group(&mut self, books: bool, group: usize) {
        if group == 0 || group > self.color_groups(books).len() {
            return;
        }
        let update = |old: &mut usize| {
            if *old == group {
                *old = 0;
            } else if *old > group {
                *old -= 1;
            }
        };
        self.color_groups_mut(books).remove(group - 1);
        if books {
            for item in &mut self.scratch_books {
                update(&mut item.group);
            }
        } else {
            for item in &mut self.swatch_sets {
                update(&mut item.group);
            }
        }
    }
}

fn unused_color_asset_name(books: bool, items: &[(&String, usize)]) -> String {
    // named in the interface language of the moment, like new layers
    (1..)
        .map(|n| {
            if books {
                trf("便签薄{n}", &[("n", &n)])
            } else {
                trf("色板{n}", &[("n", &n)])
            }
        })
        .find(|name| items.iter().all(|(old, _)| *old != name))
        .unwrap()
}

fn asset_button(ui: &mut egui::Ui, id: egui::Id, label: &str, selected: bool) -> bool {
    // 90–210 px at 100 % (egui's interact height is 18 px there), wider for
    // a longer label when there is room; a label still too long is fitted
    let k = ui.spacing().interact_size.y / 18.0;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_w = crate::ui::paint::text_width(ui.ctx(), label, font.size);
    let width = ui
        .available_width()
        .min((ui.available_width().clamp(90.0 * k, 210.0 * k)).max(text_w + 10.0 * k));
    let (_, rect) = ui.allocate_space(vec2(width, ui.spacing().interact_size.y));
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let visuals = ui.style().interact_selectable(&response, selected);
    ui.painter().rect_filled(rect, 2.0, visuals.weak_bg_fill);
    let painter = ui.painter().with_clip_rect(rect);
    crate::ui::paint::text_fit(
        &painter,
        rect.left() + 5.0 * k,
        rect.center().y,
        rect.width() - 10.0 * k,
        label,
        font.size,
        visuals.text_color(),
    );
    response.clicked()
}

impl App {
    fn scratch_thumbnail(&self, ctx: &egui::Context, index: usize) -> Option<egui::TextureHandle> {
        let book = &self.ui_cfg.scratch_books[index];
        let active = self.ui_cfg.active_scratch_book == index;
        let mut raster = Vec::new();
        let [width, height] = if active {
            self.scratch_pad.size()
        } else {
            let bytes = std::fs::read(book.path(&self.ui_cfg_path)).ok()?;
            let (width, height, rgba) = io::decode_png(&bytes).ok()?;
            raster = rgba;
            [width, height]
        };
        let scale = 34.0 / width.max(height) as f32;
        let w = (width as f32 * scale).round().max(1.0) as usize;
        let h = (height as f32 * scale).round().max(1.0) as usize;
        let mut pixels = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let col = x * width as usize / w;
                let row = y * height as usize / h;
                if active {
                    let [r, g, b] = self.scratch_pad.pick(egui::pos2(col as f32, row as f32))?.0;
                    pixels.extend([r, g, b, 255]);
                } else {
                    let pos = (row * width as usize + col) * 4;
                    pixels.extend_from_slice(&raster[pos..pos + 4]);
                }
            }
        }
        Some(ctx.load_texture(
            format!("scratch-preview-{}", book.id),
            egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels),
            egui::TextureOptions::LINEAR,
        ))
    }

    fn color_asset_row(
        &self,
        ui: &mut egui::Ui,
        d: &mut AssetManager,
        index: usize,
        name: &str,
        active: bool,
    ) -> bool {
        let s = self.metrics.scale;
        let (_, row) = ui.allocate_space(vec2(ui.available_width().max(110.0 * s), 41.0 * s));
        if !ui.is_rect_visible(row) {
            return false;
        }
        let books = d.category == Category::ScratchBooks;
        let prefix = if books {
            "sumi-manager-pad"
        } else {
            "sumi-manager-swatch"
        };
        let response = ui.interact(
            row,
            egui::Id::unique(format!("{prefix}-{index}")),
            egui::Sense::click(),
        );
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
        let painter = ui.painter().with_clip_rect(row);
        painter.rect_filled(row, 0.0, egui::Color32::WHITE);
        if active || response.hovered() {
            painter.rect_stroke(
                row,
                0.0,
                egui::Stroke::new(1.0, egui::Color32::from_gray(158)),
                egui::StrokeKind::Inside,
            );
        }
        let thumb = Rect::from_min_size(row.left_top() + vec2(3.0, 3.0) * s, vec2(33.0, 34.0) * s);
        if books {
            let id = self.ui_cfg.scratch_books[index].id;
            if let Some(image) = d
                .colors
                .scratch_previews
                .entry(id)
                .or_insert_with(|| self.scratch_thumbnail(ui.ctx(), index))
            {
                let size = image.size_vec2();
                let scale = (thumb.width() / size.x).min(thumb.height() / size.y);
                painter.image(
                    image.id(),
                    Rect::from_center_size(thumb.center(), size * scale),
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
        } else {
            let set = &self.ui_cfg.swatch_sets[index];
            let (columns, rows) = set.size.grid();
            let cell = vec2(thumb.width() / columns as f32, thumb.height() / rows as f32);
            for y in 0..rows {
                for x in 0..columns {
                    let color = set
                        .cells
                        .get(y * columns + x)
                        .copied()
                        .flatten()
                        .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
                        .unwrap_or_else(|| {
                            egui::Color32::from_gray(if (x + y) % 2 == 0 { 230 } else { 243 })
                        });
                    painter.rect_filled(
                        Rect::from_min_size(
                            thumb.min + vec2(x as f32 * cell.x, y as f32 * cell.y),
                            cell,
                        ),
                        0.0,
                        color,
                    );
                }
            }
        }
        painter.rect_stroke(
            thumb,
            0.0,
            egui::Stroke::new(1.0, egui::Color32::from_gray(160)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            thumb.right_top() + vec2(4.0 * s, 0.0),
            egui::Align2::LEFT_TOP,
            name,
            egui::TextStyle::Button.resolve(ui.style()),
            egui::Color32::BLACK,
        );
        response.clicked()
    }

    pub(super) fn manager_color_assets(
        &mut self,
        ui: &mut egui::Ui,
        d: &mut AssetManager,
        height: f32,
    ) {
        let books = d.category == Category::ScratchBooks;
        self.manager_color_groups(ui, d, books, height);
        ui.separator();
        ui.vertical(|ui| {
            let active = if books {
                self.ui_cfg.active_scratch_book
            } else {
                self.ui_cfg.active_swatch_set
            };
            let target = if books {
                ColorAsset::Book(self.ui_cfg.scratch_books[active].id)
            } else {
                ColorAsset::Swatch(active)
            };
            let items = self.ui_cfg.color_items(books);
            if d.colors
                .pending_delete
                .as_ref()
                .is_some_and(|(id, name)| *id != target || name != items[active].0)
            {
                d.colors.pending_delete = None;
            }
            let active_in_group = items[active].1 == d.colors.group;
            let has_replacement = items.len() > 1;
            let mut selected = None;
            egui::ScrollArea::vertical()
                .id_salt("color-manager-items")
                .max_height((height - 160.0).max(50.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (index, (name, group)) in items.iter().enumerate() {
                        if *group != d.colors.group {
                            continue;
                        }
                        if self.color_asset_row(ui, d, index, name, active == index) {
                            selected = Some((index, (*name).clone()));
                        }
                    }
                });
            if let Some((index, name)) = selected {
                let result = if books {
                    self.select_scratch_book(index)
                } else {
                    self.ui_cfg.select_swatch_set(index);
                    Ok(())
                };
                match result {
                    Ok(()) => {
                        d.colors.item_name = name;
                        d.message.clear();
                    }
                    Err(e) => d.message = e,
                }
                d.colors.pending_delete = None;
                return;
            }
            ui.horizontal(|ui| {
                ui.label(tr("名称"));
                ui.add(egui::TextEdit::singleline(&mut d.colors.item_name).desired_width(145.0));
            });
            let name = d.colors.item_name.trim().to_owned();
            let duplicate = items.iter().any(|(existing, _)| existing.as_str() == name);
            let unused_name = if name.is_empty() {
                unused_color_asset_name(books, &items)
            } else {
                name.clone()
            };
            let create_id = if books {
                "sumi-pad-book-create"
            } else {
                "sumi-swatch-set-create"
            };
            if asset_button(
                ui,
                egui::Id::unique(create_id),
                if books {
                    tr("新建便签薄")
                } else {
                    tr("新建色板")
                },
                false,
            ) {
                let result = if duplicate {
                    Err(if books {
                        tr("便签薄名称已存在。")
                    } else {
                        tr("色板名称已存在。")
                    }
                    .into())
                } else if books {
                    self.add_scratch_book(&unused_name)
                } else if self.ui_cfg.add_swatch_set(unused_name.clone()) {
                    Ok(())
                } else {
                    Err(tr("色板数量已达上限。").into())
                };
                match result {
                    Ok(()) => {
                        self.ui_cfg.move_active_color_item(books, d.colors.group);
                        d.colors.item_name = unused_name;
                        d.colors.pending_delete = None;
                        d.message.clear();
                    }
                    Err(e) => d.message = e,
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        active_in_group && !name.is_empty() && !duplicate,
                        egui::Button::new(tr("重命名")),
                    )
                    .clicked()
                {
                    if books {
                        self.ui_cfg.scratch_books[active].name.clone_from(&name);
                    } else {
                        self.ui_cfg.swatch_sets[active].name.clone_from(&name);
                    }
                }
                let delete = ui.scope_builder(
                    egui::UiBuilder::new().scope_id(egui::Id::unique("color-asset-delete")),
                    |ui| {
                        ui.add_enabled(
                            active_in_group && has_replacement,
                            egui::Button::new(tr("删除")),
                        )
                    },
                );
                if delete.inner.clicked() {
                    let name = self.ui_cfg.color_items(books)[active].0.clone();
                    d.colors.pending_delete = Some((target, name));
                }
                if !books
                    && ui.button(tr("导入色板…")).clicked()
                    && let Some(path) = self
                        .file_dialog(false)
                        .add_filter(tr("SAI 2 色板"), &["saiswat"])
                        .pick_file()
                {
                    match SwatchSet::import(&path) {
                        Ok(mut set) => {
                            set.group = d.colors.group;
                            let imported = set.name.clone();
                            if self.ui_cfg.insert_swatch_set(set) {
                                d.colors.item_name = imported;
                                d.colors.pending_delete = None;
                                d.message.clear();
                            } else {
                                d.message = tr("色板数量已达上限。").into();
                            }
                        }
                        Err(e) => d.message = e,
                    }
                }
                if active_in_group && !self.ui_cfg.color_groups(books).is_empty() {
                    ui.menu_button(tr("移动到分组"), |ui| {
                        let mut target = None;
                        for (group, label) in std::iter::once(tr("【未整理】"))
                            .chain(self.ui_cfg.color_groups(books).iter().map(String::as_str))
                            .enumerate()
                        {
                            if ui
                                .selectable_label(d.colors.group == group, label)
                                .clicked()
                            {
                                target = Some(group);
                                ui.close();
                            }
                        }
                        if let Some(group) = target {
                            self.ui_cfg.move_active_color_item(books, group);
                            d.colors.group = group;
                            d.colors.pending_delete = None;
                            d.colors.confirm_group = false;
                            d.colors.group_name = self
                                .ui_cfg
                                .color_groups(books)
                                .get(group.wrapping_sub(1))
                                .cloned()
                                .unwrap_or_default();
                        }
                    });
                }
            });
            if let Some((requested, name)) = &d.colors.pending_delete {
                let requested = *requested;
                ui.label(if books {
                    trf("删除便签薄“{name}”？", &[("name", name)])
                } else {
                    trf("删除色板“{name}”？", &[("name", name)])
                });
                ui.horizontal(|ui| {
                    let confirm = ui.scope_builder(
                        egui::UiBuilder::new().scope_id(egui::Id::unique("color-asset-confirm")),
                        |ui| ui.button(tr("确认删除")),
                    );
                    if confirm.inner.clicked() {
                        match requested {
                            ColorAsset::Book(id) => {
                                d.message = self.delete_scratch_book(id).err().unwrap_or_default();
                                d.colors.scratch_previews.remove(&id);
                            }
                            ColorAsset::Swatch(index) => {
                                self.ui_cfg.remove_swatch_set(index);
                            }
                        }
                        d.colors.item_name.clear();
                        d.colors.pending_delete = None;
                    }
                    if ui.button(tr("取消")).clicked() {
                        d.colors.pending_delete = None;
                    }
                });
            }
        });
    }

    fn manager_color_groups(
        &mut self,
        ui: &mut egui::Ui,
        d: &mut AssetManager,
        books: bool,
        height: f32,
    ) {
        ui.vertical(|ui| {
            ui.set_width(157.0 * self.metrics.scale);
            let groups = self.ui_cfg.color_groups(books);
            egui::ScrollArea::vertical()
                .id_salt("color-manager-groups")
                .max_height((height - 140.0).max(50.0))
                .show(ui, |ui| {
                    for (index, label) in std::iter::once(tr("【未整理】"))
                        .chain(groups.iter().map(String::as_str))
                        .enumerate()
                    {
                        if ui
                            .selectable_label(d.colors.group == index, label)
                            .clicked()
                        {
                            d.colors.group = index;
                            d.colors.group_name = if index == 0 {
                                String::new()
                            } else {
                                label.into()
                            };
                            d.colors.item_name.clear();
                            d.colors.pending_delete = None;
                            d.colors.confirm_group = false;
                        }
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut d.colors.group_name)
                    .hint_text(tr("分组名称"))
                    .desired_width(ui.available_width()),
            );
            let name = d.colors.group_name.trim();
            let valid = !name.is_empty()
                && name.encode_utf16().count() <= 31
                && !groups.iter().any(|item| item == name);
            let can_add = valid && groups.len() < 256;
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(can_add, egui::Button::new(tr("新建分组")))
                    .clicked()
                {
                    let groups = self.ui_cfg.color_groups_mut(books);
                    groups.push(name.into());
                    d.colors.group = groups.len();
                    d.colors.item_name.clear();
                    d.colors.pending_delete = None;
                    d.colors.confirm_group = false;
                }
                if ui
                    .add_enabled(
                        valid && d.colors.group != 0,
                        egui::Button::new(tr("重命名分组")),
                    )
                    .clicked()
                {
                    self.ui_cfg.color_groups_mut(books)[d.colors.group - 1] = name.into();
                }
                if ui
                    .add_enabled(d.colors.group != 0, egui::Button::new(tr("删除分组")))
                    .clicked()
                {
                    d.colors.confirm_group = true;
                }
            });
            if d.colors.confirm_group {
                ui.label(tr("删除分组并将组内素材移回【未整理】？"));
                ui.horizontal(|ui| {
                    if ui.button(tr("确认删除分组")).clicked() {
                        self.ui_cfg.remove_color_group(books, d.colors.group);
                        d.colors.group = 0;
                        d.colors.group_name.clear();
                        d.colors.item_name.clear();
                        d.colors.confirm_group = false;
                        d.colors.pending_delete = None;
                    }
                    if ui.button(tr("取消")).clicked() {
                        d.colors.confirm_group = false;
                    }
                });
            }
        });
    }

    pub(in crate::app) fn open_swatch_manager(&mut self, create: bool) {
        self.open_color_asset_manager(Category::Swatches, create);
    }

    fn open_color_asset_manager(&mut self, category: Category, create: bool) {
        self.open_asset_manager();
        let books = category == Category::ScratchBooks;
        let active = if books {
            self.ui_cfg.active_scratch_book
        } else {
            self.ui_cfg.active_swatch_set
        };
        let items = self.ui_cfg.color_items(books);
        let (current_name, group) = items[active];
        let name = if create {
            unused_color_asset_name(books, &items)
        } else {
            current_name.clone()
        };
        if let Some(d) = &mut self.asset_manager {
            d.category = category;
            d.colors.group = group;
            d.colors.group_name = group
                .checked_sub(1)
                .and_then(|i| {
                    (if books {
                        &self.ui_cfg.scratch_groups
                    } else {
                        &self.ui_cfg.swatch_groups
                    })
                    .get(i)
                })
                .cloned()
                .unwrap_or_default();
            d.colors.item_name = name;
        }
    }

    /// The scratch pad's arrow opens the asset picker, as in SAI 2.
    pub(in crate::app) fn scratch_book_menu(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let response = ui.interact(
            rect,
            egui::Id::unique("sumi-pad-books"),
            egui::Sense::click(),
        );
        crate::ui::paint::tri_down(
            ui.painter(),
            rect.center(),
            6.0 * self.metrics.scale,
            crate::ui::theme::TEXT,
        );
        let response = response.on_hover_text(trf(
            "便签薄：{name}",
            &[(
                "name",
                &self.ui_cfg.scratch_books[self.ui_cfg.active_scratch_book].name,
            )],
        ));
        if self.mcp_running() {
            return;
        }
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(140.0 * self.metrics.scale);
            let mut choice = None;
            egui::ScrollArea::vertical()
                .max_height(240.0 * self.metrics.scale)
                .show(ui, |ui| {
                    let mut books: Vec<_> = self.ui_cfg.scratch_books.iter().enumerate().collect();
                    books.sort_by_key(|(_, book)| book.group);
                    let mut previous_group = None;
                    for (index, book) in books {
                        if !self.ui_cfg.scratch_groups.is_empty()
                            && previous_group != Some(book.group)
                        {
                            let label = book
                                .group
                                .checked_sub(1)
                                .and_then(|i| self.ui_cfg.scratch_groups.get(i))
                                .map_or(tr("【未整理】"), String::as_str);
                            ui.label(label);
                            previous_group = Some(book.group);
                        }
                        let id = egui::Id::unique(format!("sumi-pad-book-{index}"));
                        if asset_button(
                            ui,
                            id,
                            &book.name,
                            index == self.ui_cfg.active_scratch_book,
                        ) {
                            choice = Some(index);
                        }
                    }
                });
            if let Some(index) = choice {
                if let Err(e) = self.select_scratch_book(index) {
                    self.status = e;
                }
                ui.close();
            }
            ui.separator();
            if asset_button(
                ui,
                egui::Id::unique("sumi-pad-book-new"),
                tr("新建便签薄…"),
                false,
            ) {
                self.open_color_asset_manager(Category::ScratchBooks, true);
                ui.close();
            }
            if ui.button(tr("管理便签薄…")).clicked() {
                self.open_color_asset_manager(Category::ScratchBooks, false);
                ui.close();
            }
        });
    }

    pub(in crate::app) fn save_scratch_book(&mut self) -> Result<(), String> {
        let book = &self.ui_cfg.scratch_books[self.ui_cfg.active_scratch_book];
        self.scratch_pad
            .save(&book.path(&self.ui_cfg_path))
            .map_err(|e| e.to_string())
    }

    /// Use the selected scratch book as the pad's current raster, as in SAI 2.
    fn activate_scratch_book(&mut self, index: usize, mut next: ScratchPad) {
        let previous = self.ui_cfg.scratch_books[self.ui_cfg.active_scratch_book].id;
        let id = self.ui_cfg.scratch_books[index].id;
        if let Some(history) = self.scratch_pad.take_history() {
            self.scratch_histories.insert(previous, history);
        }
        if let Some(history) = self.scratch_histories.remove(&id) {
            next.set_history(history);
        }
        self.scratch_pad = next;
        self.ui_cfg.active_scratch_book = index;
    }

    pub(crate) fn select_scratch_book(&mut self, index: usize) -> Result<(), String> {
        if self.ui_cfg.active_scratch_book == index && self.scratch_pad.load_error.is_none() {
            return Ok(());
        }
        let book = self
            .ui_cfg
            .scratch_books
            .get(index)
            .ok_or(tr("找不到便签薄。"))?;
        let path = book.path(&self.ui_cfg_path);
        let next = ScratchPad::read(&path, book.id == 0)
            .map_err(|error| ScratchPad::read_error_text(&error).to_owned())?;
        self.save_scratch_book()?;
        self.activate_scratch_book(index, next);
        Ok(())
    }

    /// Create a named scratch raster, save it and make it active, as in SAI 2.
    pub(crate) fn add_scratch_book(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty()
            || self
                .ui_cfg
                .scratch_books
                .iter()
                .any(|book| book.name == name)
        {
            return Err(tr("请输入未使用的便签薄名称。").into());
        }
        if self.ui_cfg.scratch_books.len() >= MAX_SCRATCH_BOOKS {
            return Err(tr("便签薄数量已达上限。").into());
        }
        self.save_scratch_book()?;
        if let Some(parent) = self.ui_cfg_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut id = self
            .ui_cfg
            .scratch_books
            .iter()
            .map(|book| book.id)
            .max()
            .unwrap_or(0);
        let png = io::encode_png(&[255; 4], 1, 1).map_err(|e| e.to_string())?;
        loop {
            id = id.checked_add(1).ok_or(tr("便签薄编号已用尽。"))?;
            let book = ScratchBook {
                id,
                name: name.into(),
                group: 0,
            };
            let path = book.path(&self.ui_cfg_path);
            match std::fs::File::create_new(&path) {
                Ok(mut file) => {
                    if let Err(e) = file.write_all(&png) {
                        drop(file);
                        let _ = std::fs::remove_file(path);
                        return Err(e.to_string());
                    }
                    let index = self.ui_cfg.scratch_books.len();
                    self.ui_cfg.scratch_books.push(book);
                    self.activate_scratch_book(index, ScratchPad::blank());
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    pub(in crate::app) fn delete_scratch_book(&mut self, id: u64) -> Result<(), String> {
        let index = self
            .ui_cfg
            .scratch_books
            .iter()
            .position(|book| book.id == id)
            .ok_or(tr("找不到便签薄。"))?;
        if self.ui_cfg.scratch_books.len() < 2 {
            return Err(tr("至少保留一本便签薄。").into());
        }
        if self.ui_cfg.active_scratch_book == index {
            self.select_scratch_book(if index == 0 { 1 } else { index - 1 })?;
        }
        let mut remaining = self.ui_cfg.clone();
        let removed = remaining.scratch_books.remove(index);
        if remaining.active_scratch_book > index {
            remaining.active_scratch_book -= 1;
        }
        // Keep the original PNG until its removal from the catalog is on disk.
        remaining
            .save(&self.ui_cfg_path)
            .map_err(|e| e.to_string())?;
        self.ui_cfg = remaining;
        self.scratch_histories.remove(&removed.id);
        match std::fs::remove_file(removed.path(&self.ui_cfg_path)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(trf(
                "已移除便签薄，无法删除图像文件：{error}",
                &[("error", &crate::i18n::error_text(&e))],
            )),
        }
    }
}
