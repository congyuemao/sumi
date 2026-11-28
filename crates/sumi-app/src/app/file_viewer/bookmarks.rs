use super::*;
use crate::i18n::tr;

pub(super) fn retarget(items: &mut [FileBookmark], old: &Path, new: &Path) {
    for item in items {
        match item {
            FileBookmark::Folder { children, .. } => retarget(children, old, new),
            FileBookmark::Link { target, .. } => {
                if let Some(suffix) = crate::environment::strip_base(target, old) {
                    *target = if suffix.as_os_str().is_empty() {
                        new.to_owned()
                    } else {
                        new.join(suffix)
                    };
                }
            }
        }
    }
}

fn group_mut<'a>(
    mut items: &'a mut Vec<FileBookmark>,
    path: &[usize],
) -> Option<&'a mut Vec<FileBookmark>> {
    for &index in path {
        match items.get_mut(index)? {
            FileBookmark::Folder { children, .. } => items = children,
            FileBookmark::Link { .. } => return None,
        }
    }
    Some(items)
}

pub(super) fn lookup<'a>(
    mut items: &'a [FileBookmark],
    path: &[usize],
) -> Option<&'a FileBookmark> {
    let (&last, parents) = path.split_last()?;
    for &index in parents {
        match items.get(index)? {
            FileBookmark::Folder { children, .. } => items = children,
            FileBookmark::Link { .. } => return None,
        }
    }
    items.get(last)
}

impl FileViewer {
    pub(super) fn bookmark_parent(&self, cfg: &UiConfig) -> Vec<usize> {
        let mut path = self.bookmark.clone();
        if matches!(
            lookup(&cfg.file_bookmarks, &path),
            Some(FileBookmark::Link { .. })
        ) {
            path.pop();
        }
        path
    }

    pub(super) fn add_bookmark(&mut self, cfg: &UiConfig, path: PathBuf) {
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        self.prompt = Some(PromptState::new(
            Prompt::BookmarkAdd(self.bookmark_parent(cfg), path),
            name,
        ));
    }

    pub(super) fn edit_bookmark(
        &mut self,
        p: &PromptState,
        bookmarks: &mut Vec<FileBookmark>,
    ) -> std::io::Result<()> {
        let missing = || std::io::Error::other(tr("找不到收藏夹目录"));
        let name = p.name.trim();
        if name.is_empty() && !matches!(p.action, Prompt::BookmarkRemove(_)) {
            return Err(std::io::Error::other(tr("请输入名称")));
        }
        match &p.action {
            Prompt::BookmarkAdd(parent, _) | Prompt::BookmarkFolder(parent) => {
                let group = group_mut(bookmarks, parent).ok_or_else(missing)?;
                group.push(match &p.action {
                    Prompt::BookmarkAdd(_, path) => FileBookmark::Link {
                        name: name.into(),
                        target: path.clone(),
                    },
                    _ => FileBookmark::Folder {
                        name: name.into(),
                        children: Vec::new(),
                    },
                });
                self.bookmark = parent.clone();
                self.expanded_groups.insert(parent.clone());
                self.bookmark.push(group.len() - 1);
            }
            Prompt::BookmarkRename(path) | Prompt::BookmarkRemove(path) => {
                let (&idx, parent) = path.split_last().ok_or_else(missing)?;
                let group = group_mut(bookmarks, parent).ok_or_else(missing)?;
                match group.get_mut(idx).ok_or_else(missing)? {
                    FileBookmark::Folder { name: label, .. }
                    | FileBookmark::Link { name: label, .. }
                        if matches!(p.action, Prompt::BookmarkRename(_)) =>
                    {
                        *label = name.into()
                    }
                    _ => {
                        group.remove(idx);
                        self.bookmark = parent.to_vec();
                        self.expanded_groups.clear();
                    }
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_directory_keeps_nested_bookmarks_and_aliases() {
        let old = Path::new("work");
        let new = Path::new("archive");
        let mut items = vec![FileBookmark::Folder {
            name: "进行中".into(), // i18n: keep
            children: vec![
                FileBookmark::Link {
                    name: "封面".into(), // i18n: keep
                    target: old.join("art").join("cover.sai2"),
                },
                FileBookmark::Link {
                    name: "备份".into(), // i18n: keep
                    target: PathBuf::from("work-old"),
                },
            ],
        }];
        retarget(&mut items, old, new);
        assert!(
            matches!(lookup(&items, &[0, 0]), Some(FileBookmark::Link { name, target })
            if name == "封面" && target == &new.join("art").join("cover.sai2")) // i18n: keep
        );
        assert!(
            matches!(lookup(&items, &[0, 1]), Some(FileBookmark::Link { target, .. })
            if target == Path::new("work-old"))
        );
    }

    #[test]
    fn viewer_preferences_migrate_and_round_trip_with_bookmarks() {
        let mut cfg: UiConfig = serde_json::from_str("{}").unwrap();
        assert!(cfg.use_file_viewer);
        assert!(!cfg.filesystem_paths);
        cfg.use_file_viewer = false;
        cfg.filesystem_paths = true;
        cfg.viewer_details = true;
        cfg.viewer_sort = ViewerSort::ExtensionModified;
        cfg.file_bookmarks.push(FileBookmark::Folder {
            name: "工作".into(), // i18n: keep
            children: vec![FileBookmark::Link {
                name: "参考".into(), // i18n: keep
                target: PathBuf::from("images"),
            }],
        });
        let read: UiConfig = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert_eq!(read, cfg);
    }
}
