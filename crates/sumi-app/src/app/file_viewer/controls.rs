use super::*;
use crate::i18n::{tr, trc, trf};
use crate::ui::{dialog as dlg, paint, theme, widgets};
use eframe::egui::{Color32, Id, Rect, Sense, Ui, pos2, vec2};
use std::path::Path;

fn combo(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    choices: &[&str],
    current: usize,
    m: &Metrics,
) -> Option<usize> {
    let items = choices
        .iter()
        .map(|s| widgets::DropItem::Text((*s).into()))
        .collect::<Vec<_>>();
    widgets::combo(
        ui,
        rect,
        Id::unique(id),
        choices[current],
        &items,
        Some(current),
        choices.len() > 1,
        m,
    )
}

fn button(ui: &mut Ui, rect: Rect, id: &str, label: &str, enabled: bool, m: &Metrics) -> bool {
    dlg::text_button(ui, rect, label, enabled, Id::unique(id), m)
}

fn label(ui: &Ui, rect: Rect, text: &str, m: &Metrics) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    paint::text_at(
        &painter,
        rect.left() + 3.0 * m.scale,
        rect.center().y,
        text,
        m.font,
        theme::TEXT,
    );
}

const SORTS: [ViewerSort; 4] = [
    ViewerSort::Name,
    ViewerSort::Extension,
    ViewerSort::Modified,
    ViewerSort::ExtensionModified,
];

#[derive(Clone, Copy)]
enum FileCommand {
    Create,
    Rename,
    Recycle,
    Bookmark,
    Refresh,
    RefreshAll,
}

fn file_commands() -> [(FileCommand, &'static str, &'static str); 6] {
    [
        (FileCommand::Create, tr("新建文件夹"), "viewer-new"),
        (FileCommand::Rename, tr("重命名"), "viewer-rename"),
        (FileCommand::Recycle, tr("删除"), "viewer-delete"),
        (FileCommand::Bookmark, tr("添加到收藏夹"), "viewer-add"),
        (FileCommand::Refresh, tr("刷新缩略图"), "viewer-refresh"),
        (
            FileCommand::RefreshAll,
            tr("刷新全部缩略图"),
            "viewer-refresh-all",
        ),
    ]
}

impl FileCommand {
    fn enabled(self, selected: Option<&Entry>) -> bool {
        match self {
            Self::Rename | Self::Recycle => selected.is_some(),
            Self::Refresh => selected.is_some_and(|entry| !entry.is_dir),
            _ => true,
        }
    }
}

impl FileViewer {
    fn file_command(&mut self, cmd: FileCommand, target: Option<PathBuf>, cfg: &UiConfig) {
        match cmd {
            FileCommand::Create => {
                self.prompt = Some(PromptState::new(
                    Prompt::Create(self.dir.clone()),
                    tr(DEFAULT_FOLDER_NAME),
                ))
            }
            FileCommand::Rename => {
                if let Some(path) = target {
                    self.rename_prompt(path);
                }
            }
            FileCommand::Recycle => {
                if let Some(path) = target {
                    self.prompt = Some(PromptState::new(Prompt::Recycle(path), ""));
                }
            }
            FileCommand::Bookmark => {
                self.add_bookmark(cfg, target.unwrap_or_else(|| self.dir.clone()))
            }
            FileCommand::Refresh => {
                if let Some(path) = target {
                    self.preview.refresh(&path);
                }
            }
            FileCommand::RefreshAll => {
                self.preview.clear();
                self.reload(cfg);
            }
        }
    }
    pub(super) fn browser(
        &mut self,
        ctx: &egui::Context,
        cfg: &mut UiConfig,
        m: &Metrics,
        document: &sumi_core::Document,
    ) -> Option<Answer> {
        let size = (ctx.content_rect().size() - vec2(16., 16.)) / m.scale;
        let size = size.min(vec2(900., 600.)).max(vec2(320., 272.));
        let mut navigated = false;
        let answer = dlg::show(
            ctx,
            "sumi-file-viewer",
            self.destination.title(),
            size,
            true,
            m,
            |ui, c| {
                let s = m.scale;
                let area = c.shrink(5. * s);
                let rect = |x: f32, y: f32, w: f32, h: f32| {
                    Rect::from_min_size(area.min + vec2(x, y) * s, vec2(w, h) * s)
                };
                let w = area.width() / s;
                let h = area.height() / s;
                let left = cfg.viewer_tree_width.clamp(88., (w * 0.48).max(88.));
                let right = left + 5.;
                // SAI's widths fit Chinese; labels and buttons grow to fit a
                // longer language (unscaled pixels)
                let tw = |text: &str| paint::text_width(ctx, text, m.font) / s;
                let fit = |base: f32, texts: &[&str], pad: f32| {
                    texts
                        .iter()
                        .map(|t| tw(t) + pad)
                        .fold(base, f32::max)
                        .ceil()
                };
                let loc_w = fit(46., &[trc("file_viewer", "位置：")], 6.);
                let go_w = fit(32., &[tr("转到")], 12.);
                let up_w = fit(30., &[tr("向上")], 12.);
                label(
                    ui,
                    rect(0., 0., loc_w, 22.),
                    trc("file_viewer", "位置："),
                    m,
                );
                let loc = dlg::text_box(
                    ui,
                    rect(loc_w, 0., w - loc_w - go_w - up_w - 4., 22.),
                    Id::unique("viewer-location"),
                    &mut self.location,
                    false,
                    m,
                );
                if loc.gained_focus() {
                    self.location = self.dir.display().to_string();
                }
                let go = loc.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
                if go
                    || button(
                        ui,
                        rect(w - up_w - 2. - go_w, 0., go_w, 22.),
                        "viewer-go",
                        tr("转到"),
                        true,
                        m,
                    )
                {
                    let target = if self.location == self.display_location {
                        self.dir.clone()
                    } else {
                        self.dir.join(self.location.trim())
                    };
                    self.navigate(target, cfg);
                    navigated = true;
                }
                if loc.lost_focus() && self.location == self.dir.to_string_lossy() {
                    self.location.clone_from(&self.display_location);
                }
                let parent = self.dir.parent().map(Path::to_owned);
                if button(
                    ui,
                    rect(w - up_w, 0., up_w, 22.),
                    "viewer-up",
                    tr("向上"),
                    parent.is_some(),
                    m,
                ) && let Some(p) = parent
                {
                    self.navigate(p, cfg);
                }
                for (i, text) in [tr("文件夹"), tr("收藏夹")].iter().enumerate() {
                    let cell = rect(i as f32 * left / 2., 29., left / 2., 22.);
                    let resp = widgets::flat_button(
                        ui,
                        cell,
                        self.favorites == (i == 1),
                        Id::unique(("viewer-tab", i)),
                    );
                    label(ui, cell, text, m);
                    if resp.clicked() {
                        self.favorites = i == 1;
                    }
                }
                let rw = w - right;
                let view_w = (rw * 0.31).min(130.);
                if let Some(i) = combo(
                    ui,
                    rect(right, 29., view_w, 22.),
                    "viewer-mode",
                    &[tr("缩略图"), tr("详细")],
                    cfg.viewer_details as usize,
                    m,
                ) {
                    cfg.viewer_details = i == 1;
                }
                let sort_w = fit(39., &[tr("排序")], 6.);
                label(
                    ui,
                    rect(right + view_w + 3., 29., sort_w, 22.),
                    tr("排序"),
                    m,
                );
                let sort_id = SORTS
                    .iter()
                    .position(|v| *v == cfg.viewer_sort)
                    .unwrap_or(0);
                if let Some(i) = combo(
                    ui,
                    rect(
                        right + view_w + 3. + sort_w,
                        29.,
                        (rw - view_w - 3. - sort_w).min(166.),
                        22.,
                    ),
                    "viewer-sort",
                    &[
                        tr("文件名"),
                        tr("扩展名"),
                        tr("修改日期"),
                        tr("扩展名和修改日期"),
                    ],
                    sort_id,
                    m,
                ) {
                    cfg.viewer_sort = SORTS[i];
                    self.navigate(self.dir.clone(), cfg);
                }
                let export_options = matches!(
                    self.destination,
                    Destination::Export(Export::Bitmap(_) | Export::Jpeg)
                );
                let commands = file_commands();
                // each button as wide as its label needs (at least SAI's
                // width), on one row, or on two when the window is too narrow
                // for one; only a window too narrow for two squeezes them
                let natural: Vec<f32> = commands
                    .iter()
                    .enumerate()
                    .map(|(i, (_, title, _))| {
                        fit([78., 66., 52., 99., 84., 102.][i], &[title], 12.)
                    })
                    .collect();
                let mut rows_at = vec![(0., 0.); commands.len()];
                let (mut bx, mut row) = (0., 0.);
                for (i, b) in natural.iter().enumerate() {
                    if bx > 0. && bx + b > w {
                        bx = 0.;
                        row += 1.;
                    }
                    rows_at[i] = (bx, row);
                    bx += b + 3.;
                }
                let flowing = row <= 1.;
                let extra_row = if flowing { row * 23. } else { 0. };
                let bottom = h - if export_options { 130. } else { 103. } - extra_row;
                let drag = widgets::splitter(
                    ui,
                    rect(left + 2., 54., 1., bottom - 54.),
                    Id::unique("viewer-splitter"),
                    true,
                    m,
                );
                if drag != 0. {
                    cfg.viewer_tree_width = (left + drag / s).clamp(88., w * 0.48);
                }
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F5)) {
                    self.reload(cfg);
                }
                self.sidebar(ui, rect(0., 54., left, bottom - 54.), cfg, m);
                self.files(ui, rect(right, 54., rw, bottom - 54.), cfg, m);

                let file = self.selected.clone();
                let mut x = 0.;
                let selected = file
                    .as_ref()
                    .and_then(|p| self.entries.iter().position(|e| &e.path == p));
                for (i, (cmd, title, id)) in commands.into_iter().enumerate() {
                    let enabled = cmd.enabled(selected.and_then(|index| self.entries.get(index)));
                    let (bw, by) = if flowing {
                        x = rows_at[i].0;
                        (natural[i], bottom + 3. + rows_at[i].1 * 23.)
                    } else {
                        (
                            ((w / 6.) - 3.).min([78., 66., 52., 99., 84., 102.][i]),
                            bottom + 3.,
                        )
                    };
                    let caption = if !flowing && w < 505. {
                        [
                            tr("新建"),
                            tr("改名"),
                            tr("删除"),
                            tr("收藏"),
                            tr("刷新"),
                            tr("全刷"),
                        ][i]
                    } else {
                        title
                    };
                    if button(
                        ui,
                        rect(x, by, bw, 20.),
                        id,
                        caption,
                        enabled && !self.loading,
                        m,
                    ) {
                        self.file_command(cmd, file.clone(), cfg);
                    }
                    x += bw + 3.;
                }
                let mut y = bottom + 28. + extra_row;
                if export_options {
                    match self.destination {
                        Destination::Export(Export::Bitmap(_)) => {
                            if widgets::check_box(
                                ui,
                                rect(5., y, 1., 20.).min,
                                tr("保存透明度（32 位）"),
                                self.alpha,
                                true,
                                Id::unique("viewer-alpha"),
                                m,
                            )
                            .0
                            .clicked()
                            {
                                self.alpha = !self.alpha;
                            }
                        }
                        Destination::Export(Export::Jpeg) => {
                            let q_w = fit(43., &[tr("质量")], 6.);
                            label(ui, rect(0., y, q_w, 21.), tr("质量"), m);
                            if let Some(f) = widgets::value_bar(
                                ui,
                                rect(q_w, y, 100., 20.),
                                Id::unique("viewer-quality"),
                                (self.jpeg_quality - 1) as f32 / 99.,
                                &self.jpeg_quality.to_string(),
                                true,
                                m,
                            ) {
                                self.jpeg_quality = (1. + f * 99.).round() as u8;
                            }
                            let (mut horizontal, mut vertical) = self.sampling.axes();
                            let x1 = q_w + 109.;
                            let x2 = x1 + fit(83., &[tr("水平抽样")], 30.);
                            for (x, axis, text) in [
                                (x1, &mut horizontal, "水平抽样"), // i18n: key
                                (x2, &mut vertical, "垂直抽样"),   // i18n: key
                            ] {
                                if widgets::check_box(
                                    ui,
                                    rect(x, y, 1., 20.).min,
                                    tr(text),
                                    *axis,
                                    true,
                                    Id::unique(("viewer-sampling", text)),
                                    m,
                                )
                                .0
                                .clicked()
                                {
                                    *axis = !*axis;
                                }
                            }
                            self.sampling =
                                sumi_format::Subsampling::from_axes(horizontal, vertical);
                            if button(
                                ui,
                                rect(w - 60., y, 60., 21.),
                                "viewer-jpeg-preview-open",
                                tr("预览"),
                                true,
                                m,
                            ) {
                                match jpeg::JpegPreview::new(
                                    ctx,
                                    document,
                                    self.jpeg_quality,
                                    self.sampling,
                                ) {
                                    Ok(preview) => self.jpeg_preview = Some(preview),
                                    Err(error) => self.error = error,
                                }
                            }
                        }
                        _ => {}
                    }
                    y += 27.;
                }
                let field_x = fit(61., &[tr("文件名："), tr("筛选：")], 6.) + 1.;
                let format_w = fit(63., &[tr("保存格式：")], 6.);
                let verb = match self.destination {
                    Destination::Open => tr("打开"),
                    Destination::Save { .. } => tr("保存"),
                    Destination::Export(_) => tr("导出"),
                };
                let ok_w = fit(70., &[verb, tr("取消")], 12.);
                label(ui, rect(0., y, field_x - 1., 21.), tr("文件名："), m);
                let name_w = if self.destination == Destination::Open {
                    w - field_x - 3.
                } else {
                    w - field_x - 83. - format_w
                };
                if dlg::text_box(
                    ui,
                    rect(field_x, y, name_w, 21.),
                    Id::unique("viewer-name"),
                    &mut self.name,
                    false,
                    m,
                )
                .changed()
                {
                    self.selected = None;
                    self.picked.clear();
                }
                if let Some(ext) = self.destination.extension() {
                    label(
                        ui,
                        rect(w - 80. - format_w, y, format_w, 21.),
                        tr("保存格式："),
                        m,
                    );
                    self.format_combo(ui, rect(w - 79., y, 79., 21.), ext, m);
                }
                label(ui, rect(0., y + 25., field_x - 1., 21.), tr("筛选："), m);
                let labels = self
                    .destination
                    .filters()
                    .map(|(label, _)| label)
                    .collect::<Vec<_>>();
                if let Some(i) = combo(
                    ui,
                    rect(
                        field_x,
                        y + 25.,
                        (w - field_x - 2. * ok_w - 18.).clamp(69., 220.),
                        21.,
                    ),
                    "viewer-filter",
                    &labels,
                    self.filter,
                    m,
                ) {
                    self.filter = i;
                    self.navigate(self.dir.clone(), cfg);
                }
                let ok = button(
                    ui,
                    rect(w - 2. * ok_w - 5., y + 25., ok_w, 21.),
                    "viewer-accept",
                    verb,
                    !self.loading,
                    m,
                );
                if button(
                    ui,
                    rect(w - ok_w - 2., y + 25., ok_w, 21.),
                    "viewer-cancel",
                    tr("取消"),
                    true,
                    m,
                ) {
                    return Some(Answer::Cancel);
                }
                let info = if self.loading {
                    tr("正在读取目录…")
                } else {
                    &self.error
                };
                label(ui, rect(0., h - 20., w, 20.), info, m);
                ok.then_some(Answer::Ok)
            },
        );
        if answer == Some(Answer::Ok) && !navigated && self.ready.is_none() && self.prompt.is_none()
        {
            self.choose(cfg);
        }
        answer
    }

    pub(super) fn rename_prompt(&mut self, path: PathBuf) {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.prompt = Some(PromptState::new(Prompt::Rename(path), name));
    }

    fn files(&mut self, ui: &mut Ui, rect: Rect, cfg: &UiConfig, m: &Metrics) {
        paint::sai_box(ui.painter(), rect, &paint::SUNKEN);
        if self.loading {
            return;
        }
        let rect = rect.shrink(2.);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let s = m.scale;
        if cfg.viewer_details {
            let (header, _) =
                child.allocate_exact_size(vec2(rect.width(), 21. * s), Sense::hover());
            paint::fill(child.painter(), header, theme::PANEL);
            detail_row(
                &child,
                header,
                [tr("文件名"), tr("像素"), tr("修改日期"), tr("大小")],
                m,
            );
        }
        let cols = if cfg.viewer_details {
            1
        } else {
            ((rect.width() - 14. * s) / (104. * s)).floor().max(1.) as usize
        };
        let height = if cfg.viewer_details { 23. } else { 100. } * s;
        let cell_width = (rect.width() - 14. * s) / cols as f32;
        let mut open = None;
        let mut command = None;
        let mut pick: Option<(PathBuf, egui::Modifiers)> = None;
        let anchor = self.selected.clone();
        egui::ScrollArea::vertical()
            .id_salt(("viewer-files", &self.dir, cfg.viewer_details))
            .show_rows(
                &mut child,
                height,
                self.entries.len().div_ceil(cols),
                |ui, range| {
                    for row in range {
                        let (line, _) = ui.allocate_exact_size(
                            vec2(cell_width * cols as f32, height),
                            Sense::hover(),
                        );
                        for col in 0..cols {
                            let Some(e) = self.entries.get(row * cols + col) else {
                                break;
                            };
                            let cell = Rect::from_min_size(
                                line.min + vec2(col as f32 * cell_width, 0.),
                                vec2(cell_width, height),
                            );
                            let resp = ui.interact(
                                cell,
                                Id::unique(("viewer-entry", &e.name)),
                                Sense::click(),
                            );
                            if self.selected.as_ref() == Some(&e.path)
                                || self.picked.contains(&e.path)
                            {
                                paint::sai_box(ui.painter(), cell, &paint::SELECTED);
                            } else if resp.hovered() {
                                paint::fill(ui.painter(), cell, Color32::from_gray(241));
                            }
                            let title = if e.is_dir {
                                format!("▸ {}", e.name)
                            } else {
                                e.name.clone()
                            };
                            if cfg.viewer_details {
                                let size = if e.is_dir {
                                    String::new()
                                } else {
                                    format!("{} B", e.size)
                                };
                                let dimensions = if e.is_dir {
                                    String::new()
                                } else {
                                    self.dimensions
                                        .entry(e.path.clone())
                                        .or_insert_with(|| {
                                            let _ = self.reader.tx.send(ReadRequest::Dimensions(
                                                e.path.clone(),
                                                self.serial,
                                            ));
                                            None
                                        })
                                        .map(|(w, h)| format!("{w}×{h}"))
                                        .unwrap_or_default()
                                };
                                detail_row(
                                    ui,
                                    cell,
                                    [
                                        &title,
                                        &dimensions,
                                        &filesystem::format_modified(e.modified),
                                        &size,
                                    ],
                                    m,
                                );
                            } else {
                                let (pic, caption) =
                                    cell.split_top_bottom_at_y(cell.bottom() - 22. * s);
                                if !e.is_dir
                                    && let Some(tex) =
                                        self.preview.texture(ui.ctx(), &e.path, e.modified, e.size)
                                {
                                    let ratio = (pic.shrink(4. * s).size() / tex.size_vec2())
                                        .min_elem()
                                        .min(s);
                                    let draw = Rect::from_center_size(
                                        pic.center(),
                                        tex.size_vec2() * ratio,
                                    );
                                    ui.painter().image(
                                        tex.id(),
                                        draw,
                                        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    let icon =
                                        Rect::from_center_size(pic.center(), vec2(29., 24.) * s);
                                    if e.is_dir {
                                        paint::fill(
                                            ui.painter(),
                                            Rect::from_min_size(
                                                icon.min - vec2(0., 3. * s),
                                                vec2(13., 5.) * s,
                                            ),
                                            Color32::from_rgb(195, 158, 83),
                                        );
                                        paint::fill(
                                            ui.painter(),
                                            icon,
                                            Color32::from_rgb(226, 194, 124),
                                        );
                                    } else {
                                        paint::frame(ui.painter(), icon, theme::TEXT_DISABLED);
                                    }
                                }
                                label(ui, caption, &title, m);
                            }
                            if resp.clicked() {
                                pick = Some((e.path.clone(), ui.input(|i| i.modifiers)));
                            } else if resp.secondary_clicked() {
                                if !e.is_dir || self.destination == Destination::Open {
                                    self.name.clone_from(&e.name);
                                }
                                self.selected = Some(e.path.clone());
                            }
                            if resp.double_clicked() {
                                open = Some(e.path.clone());
                            }
                            resp.context_menu(|ui| {
                                for (cmd, text, _) in file_commands() {
                                    if ui
                                        .add_enabled(cmd.enabled(Some(e)), egui::Button::new(text))
                                        .clicked()
                                    {
                                        command = Some((cmd, e.path.clone()));
                                        ui.close();
                                    }
                                }
                            });
                            resp.on_hover_text(&e.name);
                        }
                    }
                },
            );
        if let Some((path, modifiers)) = pick {
            self.pick(path, modifiers, anchor);
        }
        if let Some((cmd, path)) = command {
            self.file_command(cmd, Some(path), cfg);
        } else if let Some(path) = open {
            self.selected = Some(path);
            self.picked.clear();
            self.choose(cfg);
        }
    }

    fn format_combo(&mut self, ui: &mut Ui, rect: Rect, ext: &str, m: &Metrics) {
        let formats = [
            Export::Sai2,
            Export::Photoshop(false),
            Export::Photoshop(true),
            Export::Bitmap(sumi_format::BitmapFormat::Bmp),
            Export::Jpeg,
            Export::Png,
            Export::Bitmap(sumi_format::BitmapFormat::Tga),
        ];
        if matches!(self.destination, Destination::Export(_)) {
            let idx = formats
                .iter()
                .position(|f| f.extension() == ext)
                .unwrap_or(0);
            if let Some(i) = combo(
                ui,
                rect,
                "viewer-format",
                &["SAI2", "PSD", "PSB", "BMP", "JPEG", "PNG", "TGA"],
                idx,
                m,
            ) {
                let f = formats[i];
                self.destination = Destination::Export(f);
                if !self.name.is_empty() {
                    self.name = Path::new(&self.name)
                        .with_extension(f.extension())
                        .to_string_lossy()
                        .into_owned();
                }
                self.selected = None;
            }
        } else {
            combo(ui, rect, "viewer-format", &["SAI2"], 0, m);
        }
    }
}

fn detail_row(ui: &Ui, rect: Rect, fields: [&str; 4], m: &Metrics) {
    let mut remaining = rect;
    for (end, value) in [0.36, 0.54, 0.83, 1.].into_iter().zip(fields) {
        let (cell, rest) = remaining.split_left_right_at_x(rect.left() + rect.width() * end);
        label(ui, cell, value, m);
        remaining = rest;
    }
}

pub(super) fn prompt(
    ctx: &egui::Context,
    m: &Metrics,
    p: &mut PromptState,
    favorites: &[FileBookmark],
) -> Option<Answer> {
    let fav_name = |path: &[usize]| {
        bookmarks::lookup(favorites, path)
            .map(FileBookmark::name)
            .unwrap_or(tr("收藏夹"))
    };
    let (title, message, edit) = match &p.action {
        Prompt::Create(dir) => (tr("新建文件夹"), dir.display().to_string(), true),
        Prompt::Rename(path) => (
            if path.is_dir() {
                tr("重命名文件夹")
            } else {
                tr("重命名文件")
            },
            path.display().to_string(),
            true,
        ),
        Prompt::Recycle(path) => (
            tr("删除"),
            trf("将此项目移到回收站？\n{path}", &[("path", &path.display())]),
            false,
        ),
        Prompt::Overwrite(path) => (
            tr("确认覆盖"),
            trf("替换已有文件？\n{path}", &[("path", &path.display())]),
            false,
        ),
        Prompt::BookmarkFolder(parent) => (tr("新建收藏夹目录"), fav_name(parent).to_owned(), true),
        Prompt::BookmarkAdd(_, path) => (
            tr("添加到收藏夹"),
            trf("目标：{path}", &[("path", &path.display())]),
            true,
        ),
        Prompt::BookmarkRename(path) => (
            if matches!(
                bookmarks::lookup(favorites, path),
                Some(FileBookmark::Folder { .. })
            ) {
                tr("重命名收藏夹目录")
            } else {
                tr("重命名收藏夹")
            },
            fav_name(path).to_owned(),
            true,
        ),
        Prompt::BookmarkRemove(path) => (
            tr("删除收藏夹"),
            trf("从收藏夹中移除“{name}”？", &[("name", &fav_name(path))]),
            false,
        ),
    };
    let width = (ctx.content_rect().width() / m.scale - 12.).clamp(290., 500.);
    dlg::show(
        ctx,
        "viewer-confirm",
        title,
        vec2(width, 184.),
        true,
        m,
        |ui, c| {
            let s = m.scale;
            dlg::note(
                ui,
                c.min + vec2(10., 7.) * s,
                c.width() - 20. * s,
                &message,
                theme::TEXT,
                m,
            );
            if edit {
                let rect = Rect::from_min_size(
                    c.min + vec2(10., 61.) * s,
                    vec2(c.width() - 20. * s, 22. * s),
                );
                dlg::text_box(
                    ui,
                    rect,
                    Id::unique("viewer-confirm-name"),
                    &mut p.name,
                    false,
                    m,
                );
            }
            if !p.error.is_empty() {
                label(
                    ui,
                    Rect::from_min_size(
                        c.min + vec2(10., 87.) * s,
                        vec2(c.width() - 20. * s, 20. * s),
                    ),
                    &p.error,
                    m,
                );
            }
            dlg::ok_cancel(ui, c, m)
        },
    )
}
