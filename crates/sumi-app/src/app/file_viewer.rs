//! In-window file picker for opening a canvas or choosing a write destination.
#[path = "file_viewer/bookmarks.rs"]
mod bookmarks;
#[path = "file_viewer/controls.rs"]
mod controls;
#[path = "file_viewer/dimensions.rs"]
mod dimensions;
#[path = "file_viewer/filesystem.rs"]
mod filesystem;
#[path = "file_viewer/jpeg.rs"]
mod jpeg;
#[path = "file_viewer/sidebar.rs"]
mod sidebar;
#[path = "file_viewer/thumbnails.rs"]
mod thumbnails;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use crate::app::{Act, App, Pending};
use crate::i18n::{tr, trf};
use crate::ui::config::{FileBookmark, UiConfig, ViewerSort};
use crate::ui::dialog::Answer;
use crate::ui::theme::Metrics;
use eframe::egui;
use filesystem::Entry;

const DEFAULT_FOLDER_NAME: &str = "新建文件夹"; // i18n: key
const DEFAULT_BOOKMARK_FOLDER_NAME: &str = "新建收藏夹目录"; // i18n: key

const SUPPORTED: &[&str] = &[
    "sai2", "sai", "psd", "psb", "png", "jpg", "jpeg", "bmp", "tga",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Open,
    Save { as_new: bool },
    Export(Export),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Export {
    Sai2,
    Photoshop(bool),
    Png,
    Jpeg,
    Bitmap(sumi_format::BitmapFormat),
}

impl Export {
    fn extension(self) -> &'static str {
        match self {
            Self::Sai2 => "sai2",
            Self::Photoshop(false) => "psd",
            Self::Photoshop(true) => "psb",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Bitmap(format) => format.extension(),
        }
    }
}

impl Destination {
    fn filters(self) -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
        const WRITABLE: &[&str] = &["sai2", "psd", "psb", "png", "jpg", "jpeg", "bmp", "tga"];
        let supported = if self == Self::Open {
            SUPPORTED
        } else {
            WRITABLE
        };
        let filters: [(&str, &'static [&str]); 9] = [
            (tr("所有支持的文件"), supported),
            ("SAI Ver.2", &["sai2"]),
            ("SAI Ver.1", &["sai"]),
            ("Photoshop", &["psd", "psb"]),
            ("JPEG", &["jpg", "jpeg"]),
            ("PNG", &["png"]),
            ("BMP", &["bmp"]),
            ("TARGA", &["tga"]),
            (tr("所有文件"), &[]),
        ];
        filters
            .into_iter()
            .filter(move |&(_, ext)| self == Self::Open || ext != ["sai"])
    }

    fn extension(self) -> Option<&'static str> {
        match self {
            Self::Open => None,
            Self::Save { .. } => Some("sai2"),
            Self::Export(format) => Some(format.extension()),
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Open => tr("打开画布"),
            Self::Save { as_new: false } => tr("保存画布"),
            Self::Save { as_new: true } => tr("另存画布"),
            Self::Export(_) => tr("导出"),
        }
    }
}

/// `path` with the extension `ext` added when it names no picture format.
/// What follows the last dot is often part of the name (`Sketch 1.5`), so an
/// unknown ending is kept and not taken for an extension. A format's own
/// ending is left alone, or swapped for `ext` with `swap`.
fn with_format_extension(path: &Path, ext: &str, swap: bool) -> PathBuf {
    let known = path
        .extension()
        .is_some_and(|e| SUPPORTED.iter().any(|s| e.eq_ignore_ascii_case(s)));
    if !known {
        let mut name = path.as_os_str().to_owned();
        name.push(".");
        name.push(ext);
        name.into()
    } else if swap {
        path.with_extension(ext)
    } else {
        path.to_owned()
    }
}

impl App {
    pub(crate) fn route_viewer_export(&mut self, act: &Act, ctx: &egui::Context) -> bool {
        if !self.ui_cfg.use_file_viewer {
            return false;
        }
        let mode = match *act {
            Act::ExportSai2 => Destination::Export(Export::Sai2),
            Act::ExportPng => Destination::Export(Export::Png),
            Act::ExportPsd(big) => Destination::Export(Export::Photoshop(big)),
            Act::ExportJpeg => Destination::Export(Export::Jpeg),
            Act::ExportBitmap(format) => Destination::Export(Export::Bitmap(format)),
            _ => return false,
        };
        self.show_file_viewer(ctx, mode, None);
        true
    }
}

enum Prompt {
    Create(PathBuf),
    Rename(PathBuf),
    Recycle(PathBuf),
    Overwrite(PathBuf),
    BookmarkFolder(Vec<usize>),
    BookmarkAdd(Vec<usize>, PathBuf),
    BookmarkRename(Vec<usize>),
    BookmarkRemove(Vec<usize>),
}

struct PromptState {
    action: Prompt,
    name: String,
    error: String,
}

impl PromptState {
    fn new(action: Prompt, name: impl Into<String>) -> Self {
        Self {
            action,
            name: name.into(),
            error: String::new(),
        }
    }
}

type Directory = std::io::Result<(Vec<Entry>, String)>;
enum ReadRequest {
    List {
        dir: PathBuf,
        sort: ViewerSort,
        filter: &'static [&'static str],
        raw_paths: bool,
        serial: u64,
    },
    Children(PathBuf, u64),
    Dimensions(PathBuf, u64),
}
enum ReadResult {
    List {
        dir: PathBuf,
        result: Directory,
        serial: u64,
    },
    Children(PathBuf, std::io::Result<Vec<PathBuf>>, u64),
    Dimensions(PathBuf, Option<(u32, u32)>, u64),
}

struct Reader {
    latest: Arc<AtomicU64>,
    tx: mpsc::Sender<ReadRequest>,
    rx: mpsc::Receiver<ReadResult>,
}
/// Do what `request` asks for, on the reader's thread.
fn read(request: ReadRequest) -> ReadResult {
    match request {
        ReadRequest::List {
            dir,
            sort,
            filter,
            raw_paths,
            serial,
        } => {
            let result = filesystem::list(&dir, filter, sort)
                .map(|entries| (entries, filesystem::display_path(&dir, raw_paths)));
            ReadResult::List {
                dir,
                result,
                serial,
            }
        }
        ReadRequest::Children(dir, epoch) => {
            let children = filesystem::subdirs(&dir);
            ReadResult::Children(dir, children, epoch)
        }
        ReadRequest::Dimensions(path, serial) => {
            let size = dimensions::read(&path);
            ReadResult::Dimensions(path, size, serial)
        }
    }
}

/// `read`, answering also when it panics: the thread serves every folder
/// until the viewer closes, and a request without an answer would leave the
/// viewer loading for good.
fn respond(request: ReadRequest, read: fn(ReadRequest) -> ReadResult) -> ReadResult {
    let stopped = || std::io::Error::other(tr("计算线程异常退出"));
    let failed = match &request {
        ReadRequest::List { dir, serial, .. } => ReadResult::List {
            dir: dir.clone(),
            result: Err(stopped()),
            serial: *serial,
        },
        ReadRequest::Children(dir, epoch) => {
            ReadResult::Children(dir.clone(), Err(stopped()), *epoch)
        }
        ReadRequest::Dimensions(path, serial) => {
            ReadResult::Dimensions(path.clone(), None, *serial)
        }
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(request))).unwrap_or(failed)
}

impl Reader {
    fn new(ctx: &egui::Context) -> Self {
        let (tx, requests) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let latest = Arc::new(AtomicU64::new(0));
        let generation = Arc::clone(&latest);
        // If the thread cannot start, `requests` is dropped and the first
        // folder reports that the reader has stopped.
        let _ = std::thread::Builder::new()
            .name("folder list".into())
            .spawn(move || {
                for request in requests {
                    if let ReadRequest::List { serial, .. } | ReadRequest::Dimensions(_, serial) =
                        &request
                        && *serial != generation.load(Ordering::Relaxed)
                    {
                        continue;
                    }
                    if results.send(respond(request, read)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        Self { tx, rx, latest }
    }
}

pub(crate) struct FileViewer {
    destination: Destination,
    after_save: Option<Pending>,
    dir: PathBuf,
    location: String,
    display_location: String,
    name: String,
    entries: Vec<Entry>,
    dimensions: HashMap<PathBuf, Option<(u32, u32)>>,
    selected: Option<PathBuf>,
    /// Opening: every file picked with Ctrl / Shift, in list order
    /// (`selected` is the last one clicked). Empty for one file.
    picked: Vec<PathBuf>,
    /// Opening several: the files opened before `ready`, in order.
    open_more: Vec<PathBuf>,
    select_after_read: Option<PathBuf>,
    filter: usize,
    roots: Vec<PathBuf>,
    children: HashMap<PathBuf, Vec<PathBuf>>,
    expanded: HashSet<PathBuf>,
    tree_epoch: u64,
    favorites: bool,
    bookmark: Vec<usize>,
    expanded_groups: HashSet<Vec<usize>>,
    preview: thumbnails::Thumbnails,
    reader: Reader,
    serial: u64,
    loading: bool,
    error: String,
    prompt: Option<PromptState>,
    ready: Option<PathBuf>,
    /// `ready` did not exist when chosen (save it without replacing).
    ready_new: bool,
    jpeg_quality: u8,
    jpeg_preview: Option<jpeg::JpegPreview>,
    sampling: sumi_format::Subsampling,
    alpha: bool,
}

impl FileViewer {
    pub(super) fn for_document(
        ctx: &egui::Context,
        app: &App,
        destination: Destination,
        after_save: Option<Pending>,
    ) -> Self {
        let cfg = &app.ui_cfg;
        let export = matches!(destination, Destination::Export(_));
        let (prefer_last, last) = if export {
            (
                cfg.remember_export_folder,
                cfg.last_export_folder.as_deref(),
            )
        } else {
            (cfg.remember_open_folder, cfg.last_open_folder.as_deref())
        };
        let current = app
            .doc
            .file
            .as_deref()
            .or(app.doc.imported_from.as_deref())
            .and_then(Path::parent);
        let dir = (if prefer_last {
            [last, current]
        } else {
            [current, last]
        })
        .into_iter()
        .flatten()
        .find(|p| p.is_dir())
        .map(Path::to_owned)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
        let name = destination
            .extension()
            .map(|ext| format!("{}.{ext}", app.doc_name()))
            .unwrap_or_default();
        let mut viewer = Self::new(ctx, destination, dir, name, cfg);
        viewer.after_save = after_save;
        viewer.alpha = app.doc.editor.document().background.is_none();
        viewer
    }

    pub(super) fn finish(&mut self, app: &mut App, choice: Result<PathBuf, ()>) {
        match (self.destination, choice) {
            (Destination::Open, Ok(path)) => {
                app.remember_folder(&path, false);
                let mut paths = std::mem::take(&mut self.open_more);
                if paths.is_empty() {
                    app.open_path(&path);
                } else {
                    paths.push(path);
                    app.open_paths(paths);
                }
            }
            (Destination::Save { .. }, choice) => {
                if let Ok(path) = &choice {
                    app.remember_folder(path, false);
                }
                let new = std::mem::take(&mut self.ready_new);
                app.save_chosen_path_as(choice.ok(), self.after_save.take(), new);
            }
            (Destination::Export(format), Ok(path)) => {
                let doc = app.doc.editor.document();
                let result: Result<Vec<String>, String> = match format {
                    Export::Sai2 => sumi_format::save(doc, &path)
                        .map(|()| vec![])
                        .map_err(|e| crate::i18n::error_text(&e)),
                    Export::Photoshop(big) => sumi_format::save_psd(doc, &path, big)
                        .map(|notes| crate::i18n::notices(&notes))
                        .map_err(|e| crate::i18n::error_text(&e)),
                    Export::Jpeg => {
                        sumi_format::export_jpeg(doc, &path, self.jpeg_quality, self.sampling)
                            .map(|()| vec![])
                            .map_err(|e| crate::i18n::error_text(&e))
                    }
                    Export::Bitmap(format) => format
                        .export(doc, &path, Some(self.alpha))
                        .map(|()| vec![])
                        .map_err(|e| crate::i18n::error_text(&e)),
                    Export::Png => sumi_core::io::write_png(doc, &path)
                        .map(|()| vec![])
                        .map_err(|e| crate::i18n::error_text(&e)),
                };
                match result {
                    Ok(notes) => {
                        if format == Export::Sai2 {
                            app.claim_file(&path);
                        }
                        app.remember_folder(&path, true);
                        app.ui_cfg.add_recent(&path);
                        app.status = if notes.is_empty() {
                            trf("已导出 {path}", &[("path", &path.display())])
                        } else {
                            trf(
                                "已导出 {path}（{notes}）",
                                &[("path", &path.display()), ("notes", &notes.join(tr("；")))],
                            )
                        };
                    }
                    Err(error) => app.status = trf("⚠ 导出失败：{error}", &[("error", &error)]),
                }
            }
            (_, Err(())) => {}
        }
    }

    pub(crate) fn new(
        ctx: &egui::Context,
        destination: Destination,
        dir: PathBuf,
        name: String,
        cfg: &UiConfig,
    ) -> Self {
        let mut viewer = Self {
            destination,
            after_save: None,
            roots: filesystem::roots(&dir),
            location: dir.display().to_string(),
            display_location: dir.display().to_string(),
            dir: dir.clone(),
            name,
            entries: Vec::new(),
            dimensions: HashMap::new(),
            selected: None,
            picked: Vec::new(),
            open_more: Vec::new(),
            select_after_read: None,
            filter: 0,
            children: HashMap::new(),
            expanded: dir.ancestors().skip(1).map(Path::to_owned).collect(),
            tree_epoch: 0,
            favorites: false,
            bookmark: vec![],
            expanded_groups: HashSet::new(),
            preview: Default::default(),
            reader: Reader::new(ctx),
            serial: 0,
            loading: false,
            error: String::new(),
            prompt: None,
            ready: None,
            ready_new: false,
            jpeg_quality: 90,
            jpeg_preview: None,
            sampling: Default::default(),
            alpha: true,
        };
        viewer.navigate(dir, cfg);
        viewer
    }

    fn navigation_failed(&mut self, message: String) {
        self.loading = false;
        self.location.clone_from(&self.display_location);
        self.error = message;
    }

    fn navigate(&mut self, dir: PathBuf, cfg: &UiConfig) {
        let dir = match std::path::absolute(&dir) {
            Ok(path) => path,
            Err(error) => {
                self.location.clone_from(&self.display_location);
                self.error = error.to_string();
                return;
            }
        };
        self.serial += 1;
        self.reader.latest.store(self.serial, Ordering::Relaxed);
        self.loading = true;
        self.error.clear();
        self.selected = None;
        self.picked.clear();
        self.select_after_read = None;
        let filter = self
            .destination
            .filters()
            .nth(self.filter)
            .map_or(SUPPORTED, |(_, extensions)| extensions);
        if self
            .reader
            .tx
            .send(ReadRequest::List {
                dir,
                sort: cfg.viewer_sort,
                filter,
                raw_paths: cfg.filesystem_paths,
                serial: self.serial,
            })
            .is_err()
        {
            self.navigation_failed(tr("目录读取线程已停止").into());
        }
    }

    fn install_list(&mut self, dir: PathBuf, entries: Vec<Entry>, label: String) {
        if dir != self.dir && self.destination == Destination::Open {
            self.name.clear();
        }
        self.expanded
            .extend(dir.ancestors().skip(1).map(Path::to_owned));
        self.location = label;
        self.display_location.clone_from(&self.location);
        self.entries = entries;
        self.dimensions.clear();
        if let Some(root) = dir.ancestors().last()
            && root.is_absolute()
            && !self.roots.iter().any(|p| p == root)
        {
            self.roots.push(root.to_owned());
        }
        self.dir = dir;
        let selection = self
            .select_after_read
            .take()
            .or_else(|| self.selected.take());
        self.selected = selection.filter(|p| self.entries.iter().any(|e| &e.path == p));
        self.picked.clear();
        if let Some(path) = &self.selected {
            self.name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
    }

    fn poll(&mut self) {
        while let Ok(result) = self.reader.rx.try_recv() {
            match result {
                ReadResult::List {
                    dir,
                    result,
                    serial,
                } if self.serial == serial => {
                    self.loading = false;
                    match result {
                        Ok((entries, label)) => self.install_list(dir, entries, label),
                        Err(error) => self.navigation_failed(trf(
                            "无法打开 {path}：{error}",
                            &[
                                ("path", &dir.display()),
                                ("error", &crate::i18n::error_text(&error)),
                            ],
                        )),
                    }
                }
                ReadResult::Dimensions(path, size, serial) if serial == self.serial => {
                    self.dimensions.insert(path, size);
                }
                ReadResult::Children(path, result, epoch) if epoch == self.tree_epoch => {
                    match result {
                        Ok(items) => {
                            self.children.insert(path, items);
                        }
                        Err(error) => {
                            self.error = trf(
                                "无法列出 {path}：{error}",
                                &[
                                    ("path", &path.display()),
                                    ("error", &crate::i18n::error_text(&error)),
                                ],
                            )
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn reload(&mut self, cfg: &UiConfig) {
        self.tree_epoch += 1;
        self.children.clear();
        self.navigate(self.dir.clone(), cfg);
    }

    /// A right click in the file list. On one of several picked files it keeps
    /// them; on any other entry that one becomes the selection, as in Windows'
    /// own file lists. The picked files must go then: `choose` opens those, so
    /// the window would show one name and open others.
    fn pick_for_menu(&mut self, path: PathBuf) {
        if !self.picked.contains(&path) {
            self.pick(path, egui::Modifiers::NONE, None);
        }
    }

    /// A click in the file list. Opening, Ctrl adds or removes a file and
    /// Shift picks the files from `anchor` (the one clicked before) to
    /// this one; a plain click, or any click when saving, picks just it.
    fn pick(&mut self, path: PathBuf, modifiers: egui::Modifiers, anchor: Option<PathBuf>) {
        let Some(clicked) = self.entries.iter().find(|e| e.path == path) else {
            return;
        };
        self.selected = Some(path.clone());
        let multi = self.destination == Destination::Open && !clicked.is_dir;
        if multi && modifiers.command {
            if self.picked.is_empty()
                && let Some(a) = anchor.filter(|a| {
                    a != &path && self.entries.iter().any(|e| &e.path == a && !e.is_dir)
                })
            {
                self.picked.push(a);
            }
            if let Some(i) = self.picked.iter().position(|p| p == &path) {
                self.picked.remove(i);
                self.selected = self.picked.last().cloned();
            } else {
                self.picked.push(path);
            }
        } else if multi
            && modifiers.shift
            && let Some(a) = anchor
            && let Some(from) = self.entries.iter().position(|e| e.path == a)
            && let Some(to) = self.entries.iter().position(|e| e.path == path)
        {
            let (lo, hi) = (from.min(to), from.max(to));
            self.picked = self.entries[lo..=hi]
                .iter()
                .filter(|e| !e.is_dir)
                .map(|e| e.path.clone())
                .collect();
            // keep the anchor for the next Shift-click
            self.selected = Some(a);
        } else {
            self.picked.clear();
            if !clicked.is_dir || self.destination == Destination::Open {
                self.name.clone_from(&clicked.name);
            }
            return;
        }
        // list order, so they open in the order they are shown
        let order = |p: &PathBuf| self.entries.iter().position(|e| &e.path == p);
        self.picked.sort_by_key(order);
        match self.picked.as_slice() {
            [] => self.name.clear(),
            [only] => {
                self.selected = Some(only.clone());
                self.name = only
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
            _ => {
                self.name = self
                    .picked
                    .iter()
                    .filter_map(|p| p.file_name())
                    .map(|n| format!("\"{}\"", n.to_string_lossy()))
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        }
    }

    fn choose(&mut self, cfg: &UiConfig) {
        if self.loading {
            return;
        }
        if self.destination == Destination::Open && self.picked.len() > 1 {
            let files: Vec<PathBuf> = self
                .picked
                .iter()
                .filter(|p| p.is_file())
                .cloned()
                .collect();
            if let Some((last, rest)) = files.split_last() {
                self.open_more = rest.to_vec();
                self.ready = Some(last.clone());
                return;
            }
        }
        let input = self.name.as_str();
        let mut path = if let Some(p) = self.selected.as_deref() {
            p.to_owned()
        } else {
            if input.is_empty() {
                self.error = tr("请选择文件或输入文件名").into();
                return;
            }
            // Navigate with the location field. A typed leaf is validated before writing.
            match filesystem::child_path(&self.dir, input) {
                Ok(p) => p,
                Err(e) => {
                    self.error = e.to_string();
                    return;
                }
            }
        };
        if path.is_dir() {
            self.navigate(path, cfg);
            return;
        }
        if let Some(ext) = self.destination.extension() {
            path = with_format_extension(&path, ext, false);
            let actual = path.extension().unwrap_or_default();
            if !(actual.eq_ignore_ascii_case(ext)
                || (ext == "jpg" && actual.eq_ignore_ascii_case("jpeg")))
            {
                self.error = trf("当前格式要求 .{ext} 扩展名", &[("ext", &ext)]);
                return;
            }
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => self.navigate(path, cfg),
                Ok(_) => self.prompt = Some(PromptState::new(Prompt::Overwrite(path), "")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.ready = Some(path);
                    self.ready_new = true;
                }
                Err(e) => self.error = e.to_string(),
            }
        } else if path.is_file() {
            self.ready = Some(path);
            self.ready_new = false;
        } else {
            self.error = trf("找不到文件：{path}", &[("path", &path.display())]);
        }
    }

    fn apply_prompt(&mut self, p: &PromptState, app: &mut App) -> std::io::Result<()> {
        let mut dir = self.dir.clone();
        match &p.action {
            Prompt::Create(parent) => {
                filesystem::create_folder(parent, &p.name)?;
                dir.clone_from(parent);
            }
            Prompt::Rename(path) => {
                let renamed = filesystem::rename(path, &p.name)?;
                if let Some(suffix) = crate::environment::strip_base(&self.dir, path) {
                    dir = renamed.join(suffix);
                }
                bookmarks::retarget(&mut app.ui_cfg.file_bookmarks, path, &renamed);
                app.viewer_path_changed(path, Some(&renamed), &mut self.after_save);
            }
            Prompt::Recycle(path) => {
                filesystem::recycle(path)?;
                app.viewer_path_changed(path, None, &mut self.after_save);
                if self.dir.starts_with(path)
                    && let Some(parent) = path.parent()
                {
                    dir = parent.to_owned();
                }
            }
            Prompt::Overwrite(path) => {
                self.ready = Some(path.clone());
                self.ready_new = false;
                return Ok(());
            }
            _ => {
                self.edit_bookmark(p, &mut app.ui_cfg.file_bookmarks)?;
                return Ok(());
            }
        }
        if self.destination == Destination::Open || matches!(p.action, Prompt::Recycle(_)) {
            self.name.clear();
        } else if let Prompt::Rename(path) = &p.action
            && path
                .file_name()
                .is_some_and(|old| old == self.name.as_str())
        {
            self.name.clone_from(&p.name);
        }
        if dir != self.dir {
            self.entries.clear();
            self.display_location = dir.display().to_string();
            self.location.clone_from(&self.display_location);
        }
        self.dir = dir;
        self.reload(&app.ui_cfg);
        Ok(())
    }

    pub(crate) fn show(
        &mut self,
        ctx: &egui::Context,
        app: &mut App,
    ) -> Option<Result<PathBuf, ()>> {
        self.poll();
        if let Some(preview) = &mut self.jpeg_preview {
            if preview.show(ctx, &app.metrics) {
                self.jpeg_preview = None;
            }
            return None;
        }
        if let Some(mut prompt) = self.prompt.take() {
            match controls::prompt(ctx, &app.metrics, &mut prompt, &app.ui_cfg.file_bookmarks) {
                Some(Answer::Ok) => {
                    if let Err(error) = self.apply_prompt(&prompt, app) {
                        prompt.error = error.to_string();
                        self.prompt = Some(prompt);
                    }
                }
                None => self.prompt = Some(prompt),
                Some(Answer::Cancel) => {}
            }
        } else if self.browser(
            ctx,
            &mut app.ui_cfg,
            &app.metrics,
            app.doc.editor.document(),
        ) == Some(Answer::Cancel)
        {
            return Some(Err(()));
        }
        self.ready.take().map(Ok)
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    fn viewer(dir: &Path) -> FileViewer {
        FileViewer::new(
            &egui::Context::default(),
            Destination::Open,
            dir.into(),
            String::new(),
            &UiConfig::default(),
        )
    }

    #[test]
    fn a_failed_folder_request_is_answered_and_the_next_one_works() {
        let request = |serial| ReadRequest::List {
            dir: std::env::temp_dir(),
            sort: ViewerSort::Name,
            filter: &[],
            raw_paths: true,
            serial,
        };
        let failed = respond(request(3), |_| panic!("a damaged folder"));
        assert!(matches!(
            failed,
            ReadResult::List {
                result: Err(_),
                serial: 3,
                ..
            }
        ));
        assert!(matches!(
            respond(request(4), read),
            ReadResult::List {
                result: Ok(_),
                serial: 4,
                ..
            }
        ));
    }

    #[test]
    fn a_dot_in_a_name_is_not_an_extension() {
        let add = |name: &str| with_format_extension(Path::new(name), "sai2", false);
        assert_eq!(add("Sketch"), Path::new("Sketch.sai2"));
        assert_eq!(add("Sketch 1.5"), Path::new("Sketch 1.5.sai2"));
        assert_eq!(add("Sketch.SAI2"), Path::new("Sketch.SAI2"));
        // another format's name is refused later, not turned into a.png.sai2
        assert_eq!(add("a.png"), Path::new("a.png"));
        let swap = |name: &str| with_format_extension(Path::new(name), "psd", true);
        assert_eq!(swap("Sketch 1.5.sai2"), Path::new("Sketch 1.5.psd"));
        assert_eq!(swap("Sketch 1.5"), Path::new("Sketch 1.5.psd"));
    }

    #[test]
    fn failed_navigation_restores_the_effective_location() {
        let dir = Path::new("current");
        let mut v = viewer(dir);
        v.install_list(dir.into(), vec![], "当前目录".into()); // i18n: keep
        v.location = "missing".into();
        v.loading = true;
        v.navigation_failed("无法打开 missing".into()); // i18n: keep
        assert_eq!(v.dir, dir);
        assert_eq!(v.location, "当前目录"); // i18n: keep
        assert_eq!(v.error, "无法打开 missing"); // i18n: keep
        assert!(!v.loading);
    }

    #[test]
    fn new_listing_rejects_stale_rows_and_filtered_bookmarks() {
        let old = Path::new("A");
        let new = Path::new("B");
        let mut v = viewer(old);
        let entry = Entry {
            name: "art.sai2".into(),
            path: new.join("art.sai2"),
            is_dir: false,
            size: 1,
            modified: None,
        };
        v.selected = Some(old.join("art.sai2"));
        v.install_list(new.into(), vec![entry.clone()], "B".into());
        assert!(v.selected.is_none());
        v.select_after_read = Some(new.join("hidden.png"));
        v.install_list(new.into(), vec![entry.clone()], "B".into());
        assert!(v.selected.is_none());
        v.select_after_read = Some(entry.path.clone());
        v.install_list(new.into(), vec![entry.clone()], "B".into());
        assert_eq!(v.selected.as_ref(), Some(&entry.path));
        assert_eq!(v.name, entry.name);
    }

    #[test]
    fn removing_last_pick_clears_the_filename() {
        let dir = std::env::temp_dir().join("sumi-review-viewer-pick");
        let file = dir.join("A.sai2");
        let mut v = viewer(&dir);
        v.install_list(
            dir,
            vec![Entry {
                name: "A.sai2".into(),
                path: file.clone(),
                is_dir: false,
                size: 0,
                modified: None,
            }],
            "dir".into(),
        );

        // Exercise the same clicks with the filename field already populated.
        for _ in 0..2 {
            let anchor = v.selected.replace(file.clone());
            v.name = "A.sai2".into();
            v.pick(file.clone(), egui::Modifiers::COMMAND, anchor);
        }
        assert!(v.selected.is_none() && v.picked.is_empty());
        assert!(v.name.is_empty(), "deselected name is still {}", v.name);
    }

    #[test]
    fn ctrl_and_shift_pick_several_files_to_open_in_list_order() {
        let dir = std::env::temp_dir().join(format!("sumi-viewer-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let mut entries = vec![Entry {
            name: "sub".into(),
            path: dir.join("sub"),
            is_dir: true,
            size: 0,
            modified: None,
        }];
        for name in ["a.sai2", "b.sai2", "c.sai2", "d.sai2"] {
            std::fs::write(dir.join(name), b"x").unwrap();
            entries.push(Entry {
                name: name.into(),
                path: dir.join(name),
                is_dir: false,
                size: 1,
                modified: None,
            });
        }
        let mut v = viewer(&dir);
        v.install_list(dir.clone(), entries, "dir".into());
        let p = |n: &str| dir.join(n);
        let ctrl = egui::Modifiers::COMMAND;
        let shift = egui::Modifiers::SHIFT;
        // plain click, then Ctrl adds (in list order whatever the click order)
        v.pick(p("c.sai2"), egui::Modifiers::NONE, None);
        assert!(v.picked.is_empty());
        assert_eq!(v.name, "c.sai2");
        v.pick(p("a.sai2"), ctrl, Some(p("c.sai2")));
        assert_eq!(v.picked, [p("a.sai2"), p("c.sai2")]);
        assert_eq!(v.name, "\"a.sai2\" \"c.sai2\"");
        // Ctrl again takes one away
        v.pick(p("a.sai2"), ctrl, Some(p("a.sai2")));
        assert_eq!(v.picked, [p("c.sai2")]);
        assert_eq!(v.name, "c.sai2");
        // Shift takes the range, skipping folders
        v.pick(p("sub"), shift, Some(p("d.sai2")));
        assert!(v.picked.is_empty(), "a folder is never picked");
        v.pick(p("b.sai2"), shift, Some(p("d.sai2")));
        assert_eq!(v.picked, [p("b.sai2"), p("c.sai2"), p("d.sai2")]);
        // the menu on a picked file keeps them, on another file replaces them
        v.pick_for_menu(p("c.sai2"));
        assert_eq!(v.picked.len(), 3);
        let kept = v.picked.clone();
        v.pick_for_menu(p("a.sai2"));
        assert!(v.picked.is_empty());
        assert_eq!(
            (v.name.as_str(), &v.selected),
            ("a.sai2", &Some(p("a.sai2")))
        );
        v.picked = kept;
        // OK opens them one after another, the last one last
        v.loading = false;
        v.choose(&UiConfig::default());
        assert_eq!(v.open_more, [p("b.sai2"), p("c.sai2")]);
        assert_eq!(v.ready.as_ref(), Some(&p("d.sai2")));
        // saving picks one file only
        let mut s = viewer(&dir);
        s.destination = Destination::Save { as_new: true };
        s.pick(p("a.sai2"), ctrl, Some(p("b.sai2")));
        assert!(s.picked.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
