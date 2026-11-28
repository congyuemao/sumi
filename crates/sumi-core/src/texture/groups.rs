//! Native asset metadata. The BMP stem stays stable when its group changes.
//! SAI 2 writes the group order and loose items in the set file.
//! Each named group has its own file.
use super::assets::{natural_cmp, picker_names};
use super::{Kind, roots, write_root};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AssetGroup {
    /// Empty for loose assets.
    pub name: String,
    pub items: Vec<String>,
}

impl Kind {
    fn catalog(self) -> (&'static str, &'static str) {
        match self {
            Self::Paper => ("papertex", "ptex"),
            Self::BrushTexture => ("brushtex", "btex"),
            Self::Scatter => ("scatter", "scat"),
            Self::Blot => ("brushfom", "blot"),
            Self::Bristle => ("brushfom", "brsl"),
            Self::BrushShape => ("brushfom", "bshp"),
        }
    }
}

// Keep unedited header properties, unknown item types and the relative order of records.
#[derive(Default)]
struct Records {
    header: Vec<String>,
    order: Vec<String>,
    items: Vec<String>,
}

impl Records {
    fn parse(text: &str, set: bool) -> Option<Self> {
        let mut lines = text.lines();
        let mut block = || {
            let mut values = Vec::new();
            loop {
                let line = lines.next()?;
                if line == "." {
                    return Some(values);
                }
                values.push(line.to_owned());
            }
        };
        let header = block()?;
        let order = if set { block()? } else { Vec::new() };
        let items = block()?;
        if lines.next()? != "--EOF--" || lines.next().is_some() {
            return None;
        }
        Some(Self {
            header,
            order,
            items,
        })
    }

    fn encode(&self, set: bool) -> String {
        let mut text = String::new();
        let mut block = |values: &[String]| {
            for s in values {
                text.push_str(s);
                text.push('\n');
            }
            text.push_str(".\n");
        };
        block(&self.header);
        if set {
            block(&self.order);
        }
        block(&self.items);
        text.push_str("--EOF--\n");
        text
    }

    fn name(&self) -> Option<&str> {
        self.header
            .iter()
            .find_map(|s| s.strip_prefix("name=U:"))
            .filter(|s| !s.is_empty())
    }
}

fn read_records(path: &Path, set: bool) -> io::Result<Records> {
    let parse = |path: &Path| {
        if fs::metadata(path)?.len() >= 0x40000 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                crate::Notice::keyed(
                    "素材分组文件过大。",
                    "The asset group file is too large.",
                    &[],
                ),
            ));
        }
        let bytes = fs::read_to_string(path)?;
        Records::parse(&bytes, set).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                crate::Notice::keyed(
                    "素材分组文件损坏：{path}",
                    "The asset group file is damaged: {path}",
                    &[("path", &path.display())],
                ),
            )
        })
    };
    match parse(path) {
        // Retry truncated records using the copy in `bak`, as in SAI 2.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            let backup = path
                .parent()
                .unwrap_or(path)
                .join("bak")
                .join(path.file_name().unwrap());
            parse(&backup).map_err(|_| e)
        }
        result => result,
    }
}

struct Catalog {
    dir: PathBuf,
    groups: Vec<(u16, Records)>,
    loose: Records,
}

impl Catalog {
    fn load(
        dir: PathBuf,
        mut on_error: impl FnMut(&Path, io::Error) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut groups = Vec::new();
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(e) => {
                            on_error(&dir, e)?;
                            continue;
                        }
                    };
                    let path = entry.path();
                    if !path
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("saiagrp"))
                    {
                        continue;
                    }
                    let Some(id) = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|s| s.strip_prefix('_'))
                        .and_then(|s| s.parse::<u16>().ok())
                        .filter(|&id| id != 0)
                    else {
                        continue;
                    };
                    match entry.file_type() {
                        Ok(ty) if ty.is_file() => match read_records(&path, false) {
                            Ok(records) => groups.push((id, records)),
                            Err(e) => on_error(&path, e)?,
                        },
                        Ok(_) => {}
                        Err(e) => on_error(&path, e)?,
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let set_path = dir.join("_0.saiaset");
        let loose = match read_records(&set_path, true) {
            Ok(records) => records,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Records::default(),
            Err(e) => {
                on_error(&set_path, e)?;
                Records::default()
            }
        };
        let mut order = BTreeMap::new();
        for row in &loose.order {
            if let Some((position, id)) = row.split_once('=')
                && let (Ok(position), Ok(id)) = (position.parse::<usize>(), id.parse::<u16>())
                && position < 100
            {
                order.entry(id).or_insert(position);
            }
        }
        // List numbered group files missing from the set after the listed groups, followed by loose items.
        groups.sort_by_key(|(id, _)| (order.get(id).copied().unwrap_or(usize::MAX), *id));
        Ok(Self { dir, groups, loose })
    }

    fn path(&self, id: u16) -> PathBuf {
        if id == 0 {
            self.dir.join("_0.saiaset")
        } else {
            self.dir.join(format!("_{id}.saiagrp"))
        }
    }

    fn add(&mut self, name: &str) -> Result<u16, crate::Notice> {
        if name.trim().is_empty()
            || name.contains(char::is_control)
            || name.encode_utf16().count() > 31
        {
            return Err(crate::Notice::keyed(
                "请输入 1 至 31 个 UTF-16 字符的组名。",
                "Enter a group name of 1 to 31 UTF-16 characters.",
                &[],
            ));
        }
        if self.groups.len() >= 99 {
            return Err(crate::Notice::keyed(
                "素材分组已满。",
                "There is no room for another asset group.",
                &[],
            ));
        }
        let id = (1..=u16::MAX)
            .find(|id| self.groups.iter().all(|(n, _)| n != id))
            .unwrap();
        self.groups.push((
            id,
            Records {
                header: vec![format!("name=U:{name}")],
                ..Default::default()
            },
        ));
        self.loose.order = self
            .groups
            .iter()
            .enumerate()
            .map(|(index, (id, _))| format!("{index}={id}"))
            .collect();
        Ok(id)
    }

    fn records(&self) -> impl Iterator<Item = (u16, &Records)> {
        self.groups
            .iter()
            .map(|(id, r)| (*id, r))
            .chain(std::iter::once((0, &self.loose)))
    }
}

/// Preserve SAI's item order. Unlisted BMPs follow in Sumi's natural order.
pub fn groups(kind: Kind) -> Vec<AssetGroup> {
    groups_with_warnings(kind).0
}

/// List usable groups and report files that could not be loaded.
pub fn groups_with_warnings(kind: Kind) -> (Vec<AssetGroup>, Vec<String>) {
    let mut warnings = Vec::new();
    let roots = roots();
    let mut available = picker_names(&roots, kind);
    let (folder, tag) = kind.catalog();
    let mut out = Vec::<AssetGroup>::new();
    let mut loose = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        let dir = root.join(folder);
        let catalog = match Catalog::load(dir.clone(), |path, e| {
            warnings.push(format!("{}: {e}", path.display()));
            Ok(())
        }) {
            Ok(catalog) => catalog,
            Err(e) => {
                warnings.push(format!("{}: {e}", dir.display()));
                continue;
            }
        };
        for (id, records) in catalog.records() {
            let items = if id == 0 {
                &mut loose
            } else {
                let Some(name) = records.name() else { continue };
                let i = out
                    .iter()
                    .position(|group| group.name == name)
                    .unwrap_or_else(|| {
                        out.push(AssetGroup {
                            name: name.into(),
                            items: Vec::new(),
                        });
                        out.len() - 1
                    });
                &mut out[i].items
            };
            for row in &records.items {
                let Some((category, name)) = row.split_once(',') else {
                    continue;
                };
                if category != tag {
                    continue;
                }
                let key = name.to_lowercase();
                // A higher-priority root may organize assets in its read-only fallback.
                // A lower-priority root cannot redirect a shadowing local BMP.
                if available
                    .get(&key)
                    .is_some_and(|(owner, _)| index <= *owner)
                    && let Some((_, name)) = available.remove(&key)
                {
                    items.push(name);
                }
            }
        }
    }
    let mut rest: Vec<_> = available.into_values().map(|(_, name)| name).collect();
    rest.sort_by(|a, b| natural_cmp(a, b).then_with(|| a.cmp(b)));
    loose.extend(rest);
    out.push(AssetGroup {
        name: String::new(),
        items: loose,
    });
    (out, warnings)
}

fn lock_catalog(dir: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(dir)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let file = options.open(dir.join(".sumi-groups.lock"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: std::ffi::c_int, operation: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: the file remains open until the edit ends. LOCK_EX | LOCK_NB
        // acquires the same exclusive lock used by Sumi's history writer.
        if unsafe { flock(file.as_raw_fd(), 2 | 4) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(file)
}

fn replace_file(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temp, mut file) = loop {
        let temp = path.with_extension(format!(
            "{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::File::create_new(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let wrote = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    let result = wrote.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn edit(
    kind: Kind,
    change: impl FnOnce(&mut Catalog) -> Result<Option<u16>, crate::Notice>,
) -> Result<(), crate::Notice> {
    let dir = write_root()?.join(kind.catalog().0);
    let _lock = lock_catalog(&dir).map_err(|e| {
        crate::Notice::keyed(
            "无法修改素材分组：{error}",
            "The asset groups cannot be changed: {error}",
            &[("error", &e)],
        )
    })?;
    let mut catalog = Catalog::load(dir, |_, e| Err(e)).map_err(|e| e.to_string())?;
    let before: BTreeMap<_, _> = catalog
        .records()
        .map(|(id, r)| (id, r.encode(id == 0)))
        .collect();
    let publish_first = change(&mut catalog)?.map(|id| catalog.path(id));
    let mut changes = Vec::new();
    for (id, records) in catalog.records() {
        let data = records.encode(id == 0);
        if before.get(&id) == Some(&data) {
            continue;
        }
        if data.len() >= 0x40000 {
            return Err(crate::Notice::keyed(
                "素材分组文件已满。",
                "The asset group file is full.",
                &[],
            ));
        }
        let path = catalog.path(id);
        let original = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        changes.push((path, original, data));
    }
    // Publish the receiving group before removing any old memberships.
    if let Some(i) = changes
        .iter()
        .position(|(path, _, _)| Some(path) == publish_first.as_ref())
    {
        changes[..=i].rotate_right(1);
    }
    // Save the previous healthy primary in `bak`. If it was truncated, keep the
    // good backup that supplied its contents.
    for (path, original, _) in &changes {
        if let Some(bytes) = original
            && std::str::from_utf8(bytes)
                .ok()
                .and_then(|text| {
                    Records::parse(text, path.extension().is_some_and(|e| e == "saiaset"))
                })
                .is_some()
        {
            let dir = catalog.dir.join("bak");
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let backup = dir.join(path.file_name().expect("catalog file"));
            replace_file(&backup, bytes).map_err(|e| e.to_string())?;
        }
    }
    for (index, (path, _, data)) in changes.iter().enumerate() {
        if let Err(e) = replace_file(path, data.as_bytes()) {
            for (path, original, _) in changes[..index].iter().rev() {
                let undo = if let Some(bytes) = original {
                    replace_file(path, bytes)
                } else {
                    fs::remove_file(path)
                };
                if let Err(undo) = undo {
                    return Err(crate::Notice::keyed(
                        "分组保存失败（{error}），无法恢复 {path}：{undo}",
                        "Saving the groups failed ({error}), and {path} cannot be restored: {undo}",
                        &[("error", &e), ("path", &path.display()), ("undo", &undo)],
                    ));
                }
            }
            return Err(e.into());
        }
    }
    if !changes.is_empty() {
        super::refresh();
    }
    Ok(())
}

pub fn create_group(kind: Kind, group: &str) -> Result<(), crate::Notice> {
    edit(kind, |catalog| {
        if groups(kind).iter().any(|g| g.name == group) {
            return Err(crate::Notice::keyed(
                "同名素材分组已存在。",
                "A group with this name already exists.",
                &[],
            ));
        }
        catalog.add(group).map(Some)
    })
}

fn forget(catalog: &mut Catalog, tag: &str, name: &str) {
    let key = name.to_lowercase();
    for records in catalog
        .groups
        .iter_mut()
        .map(|(_, r)| r)
        .chain(std::iter::once(&mut catalog.loose))
    {
        records.items.retain(|row| {
            !row.split_once(',')
                .is_some_and(|(category, n)| category == tag && n.to_lowercase() == key)
        });
    }
}

/// Remove stale references when a managed BMP is deleted.
pub fn remove_group_membership(kind: Kind, name: &str) -> Result<(), crate::Notice> {
    edit(kind, |catalog| {
        forget(catalog, kind.catalog().1, name);
        Ok(None)
    })
}

/// Place one resolved BMP in a named group or back in the loose group.
pub fn move_to_group(kind: Kind, asset: &str, group: &str) -> Result<(), crate::Notice> {
    edit(kind, |catalog| {
        let current = groups(kind);
        let key = asset.to_lowercase();
        let (old_group, name) = current
            .iter()
            .find_map(|g| {
                g.items
                    .iter()
                    .find(|n| n.to_lowercase() == key)
                    .map(|n| (g.name.as_str(), n))
            })
            .ok_or_else(|| crate::Notice::keyed("素材不存在", "Asset not found", &[]))?;
        if !current.iter().any(|g| g.name == group) {
            return Err(crate::Notice::keyed(
                "找不到目标素材分组。",
                "The target asset group was not found.",
                &[],
            ));
        }
        if old_group == group {
            return Ok(None);
        }
        let name = super::asset_stem(name).map_err(|e| e.to_string())?;
        let tag = kind.catalog().1;
        forget(catalog, tag, name);
        let (id, target) = if group.is_empty() {
            (0, &mut catalog.loose)
        } else {
            // A group from a fallback root can receive a local membership override.
            let id = match catalog
                .groups
                .iter()
                .find(|(_, records)| records.name() == Some(group))
            {
                Some((id, _)) => *id,
                None => catalog.add(group)?,
            };
            (
                id,
                &mut catalog.groups.iter_mut().find(|(n, _)| *n == id).unwrap().1,
            )
        };
        target.items.push(format!("{tag},{name}"));
        Ok(Some(id))
    })
}
