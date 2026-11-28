use super::*;
use crate::i18n::{tr, trf};
use crate::ui::{dialog as dlg, paint, theme};
use eframe::egui::{Id, Rect, Sense, Ui, pos2, vec2};

enum TreeAction {
    Navigate(PathBuf),
    Toggle(PathBuf),
    Create(PathBuf),
    Rename(PathBuf),
    Recycle(PathBuf),
    Add(PathBuf),
    PickBookmark(Vec<usize>),
    ToggleGroup(Vec<usize>),
    NewGroup(Vec<usize>),
    RenameBookmark(Vec<usize>),
    RemoveBookmark(Vec<usize>),
}

impl FileViewer {
    pub(super) fn sidebar(&mut self, ui: &mut Ui, rect: Rect, cfg: &UiConfig, m: &Metrics) {
        paint::sai_box(ui.painter(), rect, &paint::SUNKEN);
        let rect = rect.shrink(2.);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(ui.clip_rect().intersect(rect));
        let mut act = None;
        egui::ScrollArea::both()
            .id_salt(("viewer-left", self.favorites))
            .show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                if self.favorites {
                    let root = tree_row(
                        ui,
                        tr("收藏夹"),
                        Id::unique("viewer-bookmarks-root"),
                        self.bookmark.is_empty(),
                        0,
                        None,
                        m,
                    );
                    if root.0.clicked() {
                        self.bookmark.clear();
                    }
                    root.0.context_menu(|ui| {
                        if ui.button(tr("新建收藏夹目录")).clicked() {
                            act = Some(TreeAction::NewGroup(vec![]));
                            ui.close();
                        }
                        if ui.button(tr("添加到收藏夹")).clicked() {
                            self.bookmark.clear();
                            act = Some(TreeAction::Add(self.dir.clone()));
                            ui.close();
                        }
                    });
                    for (index, node) in cfg.file_bookmarks.iter().enumerate() {
                        self.bookmark_row(ui, node, vec![index], m, &mut act);
                    }
                    let (row, _) = ui.allocate_exact_size(vec2(98., 21.) * m.scale, Sense::hover());
                    if dlg::text_button(
                        ui,
                        row,
                        tr("新建收藏夹目录"),
                        true,
                        Id::unique("viewer-new-group"),
                        m,
                    ) {
                        act = Some(TreeAction::NewGroup(self.bookmark_parent(cfg)));
                    }
                } else {
                    for root in self.roots.clone() {
                        self.folder_row(ui, &root, 0, m, &mut act);
                    }
                }
            });
        match act {
            Some(TreeAction::Navigate(path)) => self.navigate(path, cfg),
            Some(TreeAction::Toggle(path)) => {
                if !self.expanded.remove(&path) {
                    self.expanded.insert(path);
                }
            }
            Some(TreeAction::Create(path)) => {
                self.prompt = Some(PromptState::new(
                    Prompt::Create(path),
                    tr(DEFAULT_FOLDER_NAME),
                ))
            }
            Some(TreeAction::Rename(path)) => self.rename_prompt(path),
            Some(TreeAction::Recycle(path)) => {
                self.prompt = Some(PromptState::new(Prompt::Recycle(path), ""))
            }
            Some(TreeAction::Add(path)) => self.add_bookmark(cfg, path),
            Some(TreeAction::PickBookmark(path)) => {
                if let Some(FileBookmark::Link { target, .. }) =
                    bookmarks::lookup(&cfg.file_bookmarks, &path)
                {
                    if target.is_dir() {
                        self.navigate(target.clone(), cfg);
                    } else if target.is_file() {
                        if let Some(parent) = target.parent() {
                            self.navigate(parent.to_owned(), cfg);
                            self.select_after_read = Some(target.clone());
                        }
                    } else {
                        self.error =
                            trf("找不到收藏夹目标：{path}", &[("path", &target.display())]);
                    }
                }
                self.bookmark = path;
            }
            Some(TreeAction::ToggleGroup(path)) => {
                if !self.expanded_groups.remove(&path) {
                    self.expanded_groups.insert(path);
                }
            }
            Some(TreeAction::NewGroup(path)) => {
                self.prompt = Some(PromptState::new(
                    Prompt::BookmarkFolder(path),
                    tr(DEFAULT_BOOKMARK_FOLDER_NAME),
                ))
            }
            Some(TreeAction::RenameBookmark(path)) => {
                if let Some(node) = bookmarks::lookup(&cfg.file_bookmarks, &path) {
                    self.prompt = Some(PromptState::new(Prompt::BookmarkRename(path), node.name()));
                }
            }
            Some(TreeAction::RemoveBookmark(path)) => {
                self.prompt = Some(PromptState::new(Prompt::BookmarkRemove(path), ""))
            }
            None => {}
        }
    }

    fn folder_row(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        depth: usize,
        m: &Metrics,
        act: &mut Option<TreeAction>,
    ) {
        let open = self.expanded.contains(path);
        let title = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let (resp, toggle) = tree_row(
            ui,
            &title,
            Id::unique(("viewer-folder", path)),
            self.dir == path,
            depth,
            Some(open),
            m,
        );
        if toggle {
            *act = Some(TreeAction::Toggle(path.to_owned()));
        } else if resp.clicked() {
            *act = Some(TreeAction::Navigate(path.to_owned()));
        }
        resp.context_menu(|ui| {
            for (i, label) in [
                tr("新建文件夹"),
                tr("添加到收藏夹"),
                tr("重命名"),
                tr("删除"),
            ]
            .iter()
            .enumerate()
            {
                if ui
                    .add_enabled(i < 2 || path.parent().is_some(), egui::Button::new(*label))
                    .clicked()
                {
                    *act = Some(match i {
                        0 => TreeAction::Create(path.to_owned()),
                        1 => TreeAction::Add(path.to_owned()),
                        2 => TreeAction::Rename(path.to_owned()),
                        _ => TreeAction::Recycle(path.to_owned()),
                    });
                    ui.close();
                }
            }
        });
        if open {
            if let Some(children) = self.children.get(path).cloned() {
                for child in children {
                    self.folder_row(ui, &child, depth + 1, m, act);
                }
            } else {
                self.children.insert(path.to_owned(), vec![]);
                let _ = self
                    .reader
                    .tx
                    .send(ReadRequest::Children(path.to_owned(), self.tree_epoch));
            }
        }
    }

    fn bookmark_row(
        &self,
        ui: &mut Ui,
        node: &FileBookmark,
        path: Vec<usize>,
        m: &Metrics,
        act: &mut Option<TreeAction>,
    ) {
        let folder = matches!(node, FileBookmark::Folder { .. });
        let open = self.expanded_groups.contains(&path);
        let (resp, toggle) = tree_row(
            ui,
            node.name(),
            Id::unique(("viewer-bookmark", &path)),
            self.bookmark == path,
            path.len(),
            folder.then_some(open),
            m,
        );
        if toggle {
            *act = Some(TreeAction::ToggleGroup(path.clone()));
        } else if resp.clicked() {
            *act = Some(TreeAction::PickBookmark(path.clone()));
        }
        resp.context_menu(|ui| {
            if folder && ui.button(tr("新建收藏夹目录")).clicked() {
                *act = Some(TreeAction::NewGroup(path.clone()));
                ui.close();
            }
            if ui.button(tr("重命名")).clicked() {
                *act = Some(TreeAction::RenameBookmark(path.clone()));
                ui.close();
            }
            if ui.button(tr("删除")).clicked() {
                *act = Some(TreeAction::RemoveBookmark(path.clone()));
                ui.close();
            }
        });
        if open && let FileBookmark::Folder { children, .. } = node {
            for (index, child) in children.iter().enumerate() {
                let mut key = path.clone();
                key.push(index);
                self.bookmark_row(ui, child, key, m, act);
            }
        }
    }
}

fn tree_row(
    ui: &mut Ui,
    title: &str,
    id: Id,
    selected: bool,
    depth: usize,
    open: Option<bool>,
    m: &Metrics,
) -> (egui::Response, bool) {
    let s = m.scale;
    let indent = depth as f32 * 12. * s;
    let w = indent + 21. * s + paint::text_width(ui.ctx(), title, m.font);
    let (rect, _) =
        ui.allocate_exact_size(vec2(w.max(ui.clip_rect().width()), 22. * s), Sense::hover());
    let x = rect.left() + indent;
    let name_rect = Rect::from_min_max(pos2(x + 16. * s, rect.top()), rect.max);
    let response = ui.interact(name_rect, id, Sense::click());
    if selected {
        paint::sai_box(ui.painter(), name_rect, &paint::SELECTED);
    }
    paint::text_at(
        ui.painter(),
        name_rect.left() + 2.,
        rect.center().y,
        title,
        m.font,
        theme::TEXT,
    );
    let toggle = open.is_some_and(|expanded| {
        let icon = Rect::from_min_max(pos2(x, rect.top()), pos2(name_rect.left(), rect.bottom()));
        if expanded {
            paint::tri_down(ui.painter(), icon.center(), 7. * s, theme::TEXT);
        } else {
            paint::tri_right(ui.painter(), icon.center(), 7. * s, theme::TEXT);
        }
        ui.interact(icon, id.with("expand"), Sense::click())
            .clicked()
    });
    (response, toggle)
}
