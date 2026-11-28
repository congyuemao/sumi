//! Read-only SAI settings discovery and the exact list applied after confirmation.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sumi_core::saitool::{self, ToolFolder, ToolGroupEntry};
use sumi_core::texture::{self, Kind};

use super::keys_dialog::ReservedKey;
use super::{App, sai_tools::converted_tool};
use crate::i18n::{tr, trf};
use crate::keymap::{Chord, Keymap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SourceVersion {
    Ver1,
    Ver2,
}

/// Whether an older SAI whose settings can be inherited is on this
/// computer. Like SAI 2, the first launch only offers to inherit settings
/// when it finds one; the window self-test never looks (it must not depend
/// on what the test machine has installed).
pub(super) fn sai_found() -> bool {
    std::env::var_os("SUMI_SELFTEST").is_none()
        && [SourceVersion::Ver1, SourceVersion::Ver2]
            .into_iter()
            .any(|v| discover(v).is_some())
}

pub(super) fn discover(version: SourceVersion) -> Option<PathBuf> {
    match version {
        SourceVersion::Ver1 => ver1_install().filter(|dir| {
            [
                "papertex", "blotmap", "elemap", "brushtex", "toolnrm", "toolink",
            ]
            .iter()
            .all(|sub| dir.join(sub).is_dir())
        }),
        SourceVersion::Ver2 => {
            let company = documents()?.join("SYSTEMAX Software Development");
            let demo = company.join("SAI2 Demo");
            if demo.join("settings2.ssd").is_file() {
                return Some(demo);
            }
            let settings = company.join("SAIv2/settings");
            settings.is_dir().then_some(settings)
        }
    }
}

#[cfg(windows)]
fn documents() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::SHGetSpecialFolderPathW;
    let mut buffer = [0u16; 260];
    // SAFETY: CSIDL_PERSONAL writes a MAX_PATH-sized buffer. FALSE avoids creating it.
    let ok = unsafe { SHGetSpecialFolderPathW(std::ptr::null_mut(), buffer.as_mut_ptr(), 5, 0) };
    let end = buffer.iter().position(|&c| c == 0)?;
    (ok != 0 && end > 0).then(|| std::ffi::OsString::from_wide(&buffer[..end]).into())
}

#[cfg(windows)]
fn ver1_install() -> Option<PathBuf> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            key: *mut c_void,
            sub: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let sub = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PaintToolSAI");
    let name = wide("UninstallString");
    let mut buffer = vec![0u16; 32768];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: both names are terminated, the writable buffer has size bytes.
    // Read REG_SZ / REG_EXPAND_SZ in HKLM's 32-bit registry view.
    let status = unsafe {
        RegGetValueW(
            (-2147483646isize) as *mut c_void,
            sub.as_ptr(),
            name.as_ptr(),
            0x20000 | 0x0006,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    buffer.truncate(size as usize / 2);
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let command = OsString::from_wide(&buffer[..end]);
    let command = command.to_string_lossy();
    let exe = if let Some(quoted) = command.trim_start().strip_prefix('"') {
        quoted.split_once('"')?.0
    } else {
        let end = command.to_ascii_lowercase().find(".exe")? + 4;
        command[..end].trim_start()
    };
    Path::new(exe).parent().map(Path::to_path_buf)
}

#[cfg(not(windows))]
fn documents() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"))
}

#[cfg(not(windows))]
fn ver1_install() -> Option<PathBuf> {
    None
}

#[derive(Clone, Debug)]
pub(super) struct ImportPlan {
    pub(super) tools: Vec<String>,
    pub(super) materials: Vec<String>,
    pub(super) warnings: Vec<String>,
    pub(super) shortcuts: Vec<String>,
    pub(super) input: super::migrate_v1::LegacyInput,
    chords: Vec<(usize, Chord)>,
    commands: Vec<(&'static crate::keymap::Action, Chord)>,
    folder: ToolFolder,
    files: Vec<MaterialFile>,
    sources: Vec<PathBuf>,
    protected_roots: Vec<PathBuf>,
    destination: PathBuf,
    has_materials: bool,
}

#[derive(Clone, Debug)]
struct MaterialFile {
    source: PathBuf,
    relative: PathBuf,
    length: u64,
    modified: Option<SystemTime>,
}

fn at(path: &Path, err: impl std::fmt::Display) -> String {
    trf(
        "{path}：{error}",
        &[("path", &path.display()), ("error", &err)],
    )
}

fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

// Only follow the user's chosen root. Below it, reject links and NTFS junctions,
// including intermediate directories such as custool and brushfom.
fn safe_meta(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if linked(&meta) => Err(trf(
            "{path}：跳过文件系统链接",
            &[("path", &path.display())],
        )),
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(at(path, err)),
    }
}

fn subdir(root: &Path, relative: &str) -> Result<Option<PathBuf>, String> {
    let mut path = root.to_owned();
    for part in Path::new(relative) {
        path.push(part);
        if !safe_meta(&path)?.is_some_and(|meta| meta.is_dir()) {
            return Ok(None);
        }
    }
    Ok(Some(path))
}

// Keep read access scoped to the chosen source, but protect its whole SAI
// installation from writes, including sibling settings and material folders.
fn protected_root(version: SourceVersion, source: &Path) -> &Path {
    let named = |dir: &Path, names: &[&str]| {
        dir.file_name()
            .is_some_and(|part| names.iter().any(|n| part.eq_ignore_ascii_case(n)))
    };
    if version == SourceVersion::Ver1 {
        return if named(source, &["toolnrm", "toolink"]) {
            source.parent().unwrap_or(source)
        } else {
            source
        };
    }
    let mut root = source;
    if named(root, &["nrm", "ink"])
        && let Some(parent) = root
            .parent()
            .filter(|dir| named(dir, &["custool", "settings", "init"]))
    {
        root = parent;
    }
    if named(root, &["custool"]) {
        root = root.parent().unwrap_or(root);
    }
    if named(root, &["settings", "init"]) {
        root = root.parent().unwrap_or(root);
    }
    root
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = fs::read_dir(dir)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<Vec<_>>>()
        })
        .map_err(|e| at(dir, e))?;
    paths.sort();
    Ok(paths)
}

fn numbered(path: &Path, ext: &str) -> Option<usize> {
    if !path.extension()?.eq_ignore_ascii_case(ext) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    stem.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| stem.parse().ok())
        .flatten()
}

fn standalone_tools(dir: &Path, version: SourceVersion, name: &str) -> Result<ToolFolder, String> {
    let mut warnings = vec![];
    let mut tools = vec![];
    let mut slots = HashSet::new();
    for path in entries(dir)? {
        let (ext, limit) = match version {
            SourceVersion::Ver1 => ("ini", 1000),
            SourceVersion::Ver2 => ("saitdat", u32::MAX as usize),
        };
        let Some(id) = numbered(&path, ext).filter(|&id| id < limit) else {
            continue;
        };
        if tools.len() >= 4096 {
            return Err(trf("{path}：工具超过 4096 个", &[("path", &dir.display())]));
        }
        let parsed = (|| {
            if !safe_meta(&path)?.is_some_and(|m| m.is_file()) {
                return Err(tr("不是普通文件").into());
            }
            let bytes = sumi_core::io::read_small_file(&path).map_err(|e| e.to_string())?;
            match version {
                SourceVersion::Ver1 => super::migrate_v1::parse_tool(&bytes),
                SourceVersion::Ver2 => {
                    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                    if text.lines().take(16385).count() > 16384 {
                        return Err(tr("工具行数过多").into());
                    }
                    saitool::parse_tool(text).ok_or_else(|| tr("缺少 tidstr").into())
                }
            }
        })();
        match parsed {
            Ok(tool) if slots.insert(id) => tools.push((id, tool)),
            Ok(_) => warnings.push(trf("{path}：工具编号重复", &[("path", &path.display())])),
            Err(err) => warnings.push(at(&path, err)),
        }
    }
    tools.sort_by_key(|(id, _)| *id);
    if version == SourceVersion::Ver2 {
        // The file number is an identifier; standalone files have no grid positions.
        for (cell, (id, _)) in tools.iter_mut().enumerate() {
            *id = cell;
        }
    }
    Ok(ToolFolder {
        groups: vec![ToolGroupEntry {
            name: name.into(),
            tools,
        }],
        warnings,
    })
}

fn read_tools(version: SourceVersion, root: &Path) -> Result<ToolFolder, String> {
    let mut folder = ToolFolder {
        groups: vec![],
        warnings: vec![],
    };
    let dir = if version == SourceVersion::Ver2 {
        subdir(root, "custool")?.unwrap_or_else(|| root.to_owned())
    } else {
        root.to_owned()
    };
    let candidates = match version {
        SourceVersion::Ver1 => [
            ("toolnrm", tr("Ver.1 普通工具")),
            ("toolink", tr("Ver.1 钢笔工具")),
        ],
        SourceVersion::Ver2 => [("nrm", tr("Ver.2 普通工具")), ("ink", tr("Ver.2 钢笔工具"))],
    };
    let mut found_group_dir = false;
    for (kind, name) in candidates {
        let target = if dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(kind))
        {
            dir.clone()
        } else if let Some(child) = subdir(&dir, kind)? {
            child
        } else {
            continue;
        };
        found_group_dir = true;
        let grouped = version == SourceVersion::Ver2
            && entries(&target)?
                .iter()
                .any(|p| p.extension().is_some_and(|s| s == "saitgrp"));
        let mut part = if grouped {
            saitool::read_folder(&target)
        } else {
            standalone_tools(&target, version, name)?
        };
        if version == SourceVersion::Ver2 && kind == "ink" {
            // Normal-layer tools can also appear as links in ink.
            for group in &mut part.groups {
                group
                    .tools
                    .retain(|(_, t)| matches!(t.tid.as_str(), "inkpen" | "binkpen"));
            }
        }
        folder.groups.extend(part.groups);
        folder.warnings.extend(part.warnings);
    }
    if version == SourceVersion::Ver2 && !found_group_dir {
        // A standalone backup has no nrm/ink hierarchy. Conversion routes
        // each numbered tool to the correct panel using its stored type.
        return standalone_tools(&dir, version, tr("Ver.2 工具"));
    }
    Ok(folder)
}

const MATERIALS: [Kind; 6] = [
    Kind::Paper,
    Kind::BrushTexture,
    Kind::Blot,
    Kind::Bristle,
    Kind::BrushShape,
    Kind::Scatter,
];

fn bitmap_fits(path: &Path, kind: Kind, length: u64) -> bool {
    // Read just the header. Sumi's grayscale decoder supports 8/24/32-bit rows.
    let mut header = [0u8; 34];
    if fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_err()
    {
        return false;
    }
    let word = |i| u16::from_le_bytes([header[i], header[i + 1]]);
    let dword = |i| u32::from_le_bytes(header[i..i + 4].try_into().unwrap());
    let w = dword(18);
    let h = (dword(22) as i32).unsigned_abs();
    let bits = word(28);
    let max = match kind {
        Kind::BrushTexture => 1024,
        Kind::Scatter => 4096,
        _ => 8192,
    };
    if &header[..2] != b"BM"
        || dword(14) < 40
        || word(26) != 1
        || !matches!(bits, 8 | 24 | 32)
        || !matches!(dword(30), 0 | 3)
        || !(1..=max).contains(&w)
        || !(1..=max).contains(&h)
        || (kind == Kind::Bristle && (w != 63 || h != 63 || bits == 8))
    {
        return false;
    }
    let offset = u64::from(dword(10));
    let pixels = u64::from((w * u32::from(bits)).div_ceil(32) * 4) * u64::from(h);
    offset >= 54 && offset + pixels <= length && length <= (8192 * 8192 * 4 + 65536)
}

fn eligible_stem(path: &Path) -> Option<&str> {
    let stem = path.file_stem()?.to_str()?;
    let reserved = stem.split('.').next()?.to_ascii_lowercase();
    (!stem.is_empty()
        && !stem.ends_with([' ', '.'])
        && !stem
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        && !matches!(
            reserved.as_str(),
            "license" | "licence" | "con" | "prn" | "nul" | "aux"
        )
        && !stem.split('.').any(|s| s.eq_ignore_ascii_case("slc"))
        && !["com", "lpt"].iter().any(|prefix| {
            reserved.strip_prefix(prefix).is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }))
    .then_some(stem)
}

impl ImportPlan {
    fn read_ssd(&mut self, path: &Path) -> Result<(), String> {
        if !safe_meta(path)?.is_some_and(|m| m.is_file()) {
            return Ok(());
        }
        let settings = sumi_format::ssd::read(path).map_err(|e| at(path, e))?;
        self.folder.groups.extend(settings.folder.groups);
        self.warnings
            .extend(settings.folder.warnings.into_iter().map(|w| at(path, w)));
        for (slot, name) in settings.shortcuts {
            // These sumi-only actions have no SAI 2 shortcut command. SAI can
            // preserve unknown names in keycfg.
            let action = crate::keymap::actions().iter().find(|a| {
                a.id == name
                    && !a.id.starts_with("Tool_")
                    && !a.id.starts_with("ToolGroup_")
                    && !matches!(
                        a.id,
                        "Edit_UndoBatch" | "Edit_RedoBatch" | "Window_OpenReferenceImage"
                    )
            });
            let Some(action) = action else {
                self.warnings.push(trf(
                    "/keycfg [{slot}]：sumi 无法映射命令 {name}",
                    &[("slot", &format_args!("{slot:03X}")), ("name", &name)],
                ));
                continue;
            };
            if let Some(chord) = Chord::from_vk(u32::from(slot & 255), u32::from(slot >> 8)) {
                self.commands.push((action, chord));
            } else {
                self.warnings.push(trf(
                    "/keycfg [{slot}]：不支持的键位（{name}）",
                    &[("slot", &format_args!("{slot:03X}")), ("name", &name)],
                ));
            }
        }
        Ok(())
    }

    fn add_file(&mut self, source: PathBuf, relative: PathBuf, meta: &fs::Metadata) {
        self.materials.push(relative.display().to_string());
        self.files.push(MaterialFile {
            source,
            relative,
            length: meta.len(),
            modified: meta.modified().ok(),
        });
    }

    fn scan_materials(
        &mut self,
        version: SourceVersion,
        root: &Path,
        names: &mut HashMap<(Kind, String), String>,
    ) -> Result<(), String> {
        for kind in MATERIALS {
            let mut existing = HashMap::new();
            for folder in kind.folders() {
                if let Some(dir) = subdir(&self.destination, folder)? {
                    for p in entries(&dir)? {
                        if p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("bmp"))
                            && let Some(stem) = eligible_stem(&p)
                        {
                            existing
                                .entry(stem.to_lowercase())
                                .or_insert_with(|| stem.to_owned());
                        }
                    }
                }
            }
            let dirs = match (version, kind) {
                (SourceVersion::Ver1, Kind::Bristle) => &["elemap"][..],
                (SourceVersion::Ver1, Kind::Blot) => &["blotmap"][..],
                (SourceVersion::Ver1, Kind::BrushShape | Kind::Scatter) => continue,
                _ => kind.folders(),
            };
            for source_subdir in dirs {
                let Some(dir) = subdir(root, source_subdir)? else {
                    continue;
                };
                for path in entries(&dir)? {
                    if !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("bmp"))
                    {
                        continue;
                    }
                    let Some(stem) = eligible_stem(&path) else {
                        continue;
                    };
                    let meta = match safe_meta(&path) {
                        Ok(Some(meta)) => meta,
                        Ok(None) => continue,
                        Err(err) => {
                            self.warnings.push(err);
                            continue;
                        }
                    };
                    if !meta.is_file() || !bitmap_fits(&path, kind, meta.len()) {
                        self.warnings.push(trf(
                            "{path}：sumi 无法读取此 BMP，已跳过",
                            &[("path", &path.display())],
                        ));
                        continue;
                    }
                    let key = (kind, stem.to_lowercase());
                    let existing_stem = existing.get(&key.1);
                    let std::collections::hash_map::Entry::Vacant(name) = names.entry(key) else {
                        continue;
                    };
                    self.has_materials = true;
                    if let Some(existing_stem) = existing_stem {
                        name.insert(existing_stem.clone());
                        self.warnings.push(trf(
                            "{folder} / {name} 已存在，保留现有素材",
                            &[("folder", &kind.folders()[0]), ("name", &existing_stem)],
                        ));
                    } else {
                        name.insert(stem.to_owned());
                        self.queue_material(kind, &path, stem, &meta)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn queue_material(
        &mut self,
        kind: Kind,
        path: &Path,
        stem: &str,
        meta: &fs::Metadata,
    ) -> Result<(), String> {
        let relative = Path::new(kind.folders()[0]).join(format!("{stem}.bmp"));
        self.add_file(path.to_owned(), relative.clone(), meta);
        if matches!(kind, Kind::Scatter | Kind::BrushShape) {
            let ini = path.with_extension("ini");
            let ini_target = relative.with_extension("ini");
            if let Some(meta) = safe_meta(&ini)?
                .filter(|m| m.is_file() && m.len() <= sumi_core::io::MAX_SETTINGS_BYTES)
            {
                if safe_meta(&self.destination.join(&ini_target))?.is_some() {
                    self.warnings.push(trf(
                        "{path} 已存在，保留现有参数",
                        &[("path", &ini_target.display())],
                    ));
                } else {
                    self.add_file(ini, ini_target, &meta);
                }
            }
        }
        Ok(())
    }

    fn collect(
        version: SourceVersion,
        source: &Path,
        materials: Option<&Path>,
        destination: PathBuf,
    ) -> Result<Self, String> {
        let source = fs::canonicalize(source).map_err(|e| at(source, e))?;
        if !source.is_dir() {
            return Err(trf("{path}：请选择目录", &[("path", &source.display())]));
        }
        let root = if version == SourceVersion::Ver2 {
            subdir(&source, "settings")?.unwrap_or_else(|| source.clone())
        } else {
            source.clone()
        };
        let mut folder = read_tools(version, &root)?;
        let mut plan = Self {
            tools: vec![],
            materials: vec![],
            warnings: std::mem::take(&mut folder.warnings),
            shortcuts: vec![],
            input: Default::default(),
            chords: vec![],
            commands: vec![],
            folder,
            files: vec![],
            protected_roots: vec![if root == source {
                protected_root(version, &source).to_owned()
            } else {
                source.clone()
            }],
            sources: vec![source],
            destination,
            has_materials: false,
        };
        if version == SourceVersion::Ver2 {
            let nested = root.join("settings2.ssd");
            let path = if root != plan.sources[0] && matches!(safe_meta(&nested), Ok(None)) {
                plan.sources[0].join("settings2.ssd")
            } else {
                nested
            };
            if let Err(warning) = plan.read_ssd(&path) {
                plan.warnings.push(warning);
            }
        }
        let mut scan = vec![root];
        if plan.sources[0] != scan[0] {
            scan.push(plan.sources[0].clone());
        }
        if let Some(dir) = materials.filter(|_| version == SourceVersion::Ver2) {
            let dir = fs::canonicalize(dir).map_err(|e| at(dir, e))?;
            if !dir.is_dir() {
                return Err(trf("{path}：请选择素材目录", &[("path", &dir.display())]));
            }
            if !plan.sources.contains(&dir) {
                plan.protected_roots
                    .push(protected_root(version, &dir).to_owned());
                plan.sources.push(dir.clone());
            }
            if !scan.contains(&dir) {
                scan.push(dir);
            }
        }
        plan.check_destination()?;
        let mut names = HashMap::new();
        for dir in scan {
            plan.scan_materials(version, &dir, &mut names)?;
            if version == SourceVersion::Ver2
                && let Some(init) = subdir(&dir, "init")?
            {
                plan.scan_materials(version, &init, &mut names)?;
            }
        }
        for group in &mut plan.folder.groups {
            group.tools.retain_mut(|(_, tool)| {
                if version == SourceVersion::Ver1 {
                    super::migrate_v1::bind_materials(tool, |kind, name| {
                        names.get(&(kind, name.to_lowercase())).cloned()
                    });
                }
                if converted_tool(tool).is_some_and(|(p, _, _)| p.validate().is_ok()) {
                    plan.tools.push(format!("{} / {}", group.name, tool.name));
                    true
                } else {
                    plan.warnings.push(trf(
                        "{group} / {name}（{id}）：sumi 无法映射此工具",
                        &[
                            ("group", &group.name),
                            ("name", &tool.name),
                            ("id", &tool.tid),
                        ],
                    ));
                    false
                }
            });
        }
        plan.folder.groups.retain(|g| !g.tools.is_empty());
        Ok(plan)
    }

    fn check_output(&self, path: &Path) -> Result<(), String> {
        // Resolve existing ancestors even on first launch, before the output exists.
        safe_meta(path)?;
        let absolute = std::path::absolute(path).map_err(|e| at(path, e))?;
        // Settings can be temporarily locked for replacement. Only open
        // directories to resolve the path, after rejecting a linked leaf.
        let ancestor = absolute
            .ancestors()
            .find(|p| p.is_dir())
            .ok_or_else(|| trf("{path}：找不到设置目录", &[("path", &absolute.display())]))?;
        let real = fs::canonicalize(ancestor)
            .map_err(|e| at(ancestor, e))?
            .join(absolute.strip_prefix(ancestor).unwrap());
        if self
            .protected_roots
            .iter()
            .any(|root| real.starts_with(root) || root.starts_with(&real))
        {
            return Err(trf(
                "{path}：sumi 的写入目标与 SAI 来源重叠，请选择独立的来源目录。",
                &[("path", &path.display())],
            ));
        }
        Ok(())
    }

    pub(super) fn check_settings_outputs(&self, config: &Path, tools: &Path) -> Result<(), String> {
        let mut broken = config.as_os_str().to_owned();
        broken.push(".broken");
        for path in [
            config,
            tools,
            &config.with_file_name("keys.json"),
            &config.with_extension("json.tmp"),
            &tools.with_extension("json.tmp"),
            Path::new(&broken),
        ] {
            self.check_output(path)?;
        }
        Ok(())
    }

    fn check_destination(&self) -> Result<(), String> {
        self.check_output(&self.destination)?;
        for kind in MATERIALS {
            subdir(&self.destination, kind.folders()[0])?;
        }
        Ok(())
    }

    fn collect_shortcuts(&mut self, keymap: &Keymap) {
        let mut used: HashSet<_> = keymap.bindings.values().flatten().cloned().collect();
        self.commands.retain(|(action, chord)| {
            if let Some(reason) = super::keys_dialog::reserved(chord) {
                self.warnings.push(match reason {
                    ReservedKey::Space => trf(
                        "{action}：跳过快捷键 {key}，空格键固定用于拖动平移、旋转和缩放视图",
                        &[("action", &action.text), ("key", &chord.label())],
                    ),
                    ReservedKey::CtrlTab => trf(
                        "{action}：跳过快捷键 {key}，带 Ctrl 的 Tab 组合固定用于切换画布",
                        &[("action", &action.text), ("key", &chord.label())],
                    ),
                });
                return false;
            }
            if used.insert(chord.clone()) {
                self.shortcuts
                    .push(format!("{} → {}", chord.label(), action.text));
                true
            } else {
                if !keymap.get(action.id).contains(chord) {
                    self.warnings.push(trf(
                        "{action}：快捷键 {key} 已被占用，保留原绑定",
                        &[("action", &action.text), ("key", &chord.label())],
                    ));
                }
                false
            }
        });
        for (i, (_, tool)) in self.folder.groups.iter().flat_map(|g| &g.tools).enumerate() {
            let Some(vk) = tool.key.filter(|&k| k != 0) else {
                continue;
            };
            let Some(chord) = Chord::from_vk(vk, 0) else {
                self.warnings.push(trf(
                    "{name}：不支持的工具热键 {vk}",
                    &[("name", &tool.name), ("vk", &format_args!("{vk:#X}"))],
                ));
                continue;
            };
            if let Some(reason) = super::keys_dialog::reserved(&chord) {
                self.warnings.push(match reason {
                    ReservedKey::Space => trf(
                        "{name}：跳过热键 {key}，空格键固定用于拖动平移、旋转和缩放视图",
                        &[("name", &tool.name), ("key", &chord.label())],
                    ),
                    ReservedKey::CtrlTab => trf(
                        "{name}：跳过热键 {key}，带 Ctrl 的 Tab 组合固定用于切换画布",
                        &[("name", &tool.name), ("key", &chord.label())],
                    ),
                });
                continue;
            }
            if used.insert(chord.clone()) {
                self.shortcuts
                    .push(format!("{} → {}", chord.label(), tool.name));
                self.chords.push((i, chord));
            } else {
                self.warnings.push(trf(
                    "{name}：热键 {key} 已被占用，保留原绑定",
                    &[("name", &tool.name), ("key", &chord.label())],
                ));
            }
        }
        if self.tools.is_empty() && self.materials.is_empty() && self.shortcuts.is_empty() {
            self.warnings
                .push(tr("此目录没有可新增的工具、素材或快捷键。").into());
        }
    }

    fn copy_materials(&self) -> Result<(), String> {
        if self.files.is_empty() {
            return Ok(());
        }
        self.check_destination()?;
        let mut dirs = vec![];
        let mut staging_dir = None;
        let mut cleanup = vec![];
        let mut published = vec![];
        let result = (|| {
            ensure_dir(&self.destination, &mut dirs)?;
            let stage = stage_dir(&self.destination)?;
            staging_dir = Some(stage.clone());
            for (i, file) in self.files.iter().enumerate() {
                let source_root = self
                    .sources
                    .iter()
                    .find(|root| file.source.starts_with(root))
                    .ok_or_else(|| tr("找不到素材来源"))?;
                let mut path = source_root.to_path_buf();
                safe_meta(&path)?;
                for part in file.source.strip_prefix(source_root).unwrap() {
                    path.push(part);
                    safe_meta(&path)?;
                }
                let source = fs::File::open(&file.source).map_err(|e| at(&file.source, e))?;
                let meta = source.metadata().map_err(|e| at(&file.source, e))?;
                if !meta.is_file()
                    || meta.len() != file.length
                    || meta.modified().ok() != file.modified
                {
                    return Err(trf(
                        "{path}：素材自预览后已改变，请重新预览",
                        &[("path", &file.source.display())],
                    ));
                }
                let tmp = stage.join(i.to_string());
                let mut out = fs::File::create_new(&tmp).map_err(|e| at(&tmp, e))?;
                cleanup.push(tmp);
                let copied = io::copy(&mut (&source).take(file.length + 1), &mut out)
                    .map_err(|e| at(&file.source, e))?;
                let after = source.metadata().map_err(|e| at(&file.source, e))?;
                if copied != file.length
                    || after.len() != file.length
                    || after.modified().ok() != file.modified
                {
                    return Err(trf(
                        "{path}：复制时素材改变，请重新预览",
                        &[("path", &file.source.display())],
                    ));
                }
                out.sync_all().map_err(|e| at(&stage, e))?;
            }
            for (i, file) in self.files.iter().enumerate() {
                let target = self.destination.join(&file.relative);
                ensure_dir(target.parent().unwrap(), &mut dirs)?;
                publish(&cleanup[i], &target).map_err(|e| at(&target, e))?;
                published.push(target);
            }
            Ok(())
        })();
        let mut cleanup_errors = vec![];
        if result.is_err() {
            for path in published.iter().rev() {
                if let Err(e) = fs::remove_file(path)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    cleanup_errors.push(trf(
                        "{path}：回滚失败：{error}",
                        &[
                            ("path", &path.display()),
                            ("error", &crate::i18n::error_text(&e)),
                        ],
                    ));
                }
            }
        }
        for path in cleanup {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => cleanup_errors.push(at(&path, e)),
                _ => {}
            }
        }
        if result.is_ok() {
            dirs.clear();
        }
        dirs.extend(staging_dir);
        for path in dirs.iter().rev() {
            if let Err(e) = fs::remove_dir(path)
                && !matches!(
                    e.kind(),
                    io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
                )
            {
                cleanup_errors.push(at(path, e));
            }
        }
        if !cleanup_errors.is_empty() {
            let message = cleanup_errors.join(tr("；"));
            if let Err(e) = result {
                return Err(trf(
                    "{error}；{message}",
                    &[("error", &e), ("message", &message)],
                ));
            }
            // All target files are committed. Report a staging cleanup issue without
            // undoing tool installation or inviting a second import of the same batch.
            eprintln!("迁移临时文件清理：{message}"); // i18n: keep
        }
        result
    }
}

fn bind_tool_shortcuts(keymap: &mut Keymap, chords: &[(usize, Chord)], uids: &[Option<u64>]) {
    for (index, chord) in chords {
        if let Some(Some(uid)) = uids.get(*index) {
            keymap
                .bindings
                .entry(format!("Tool_cell_{uid}"))
                .or_default()
                .push(chord.clone());
        }
    }
}

fn ensure_dir(dir: &Path, created: &mut Vec<PathBuf>) -> Result<(), String> {
    if let Some(meta) = safe_meta(dir)? {
        return if meta.is_dir() {
            Ok(())
        } else {
            Err(trf("{path}：不是目录", &[("path", &dir.display())]))
        };
    }
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_dir(parent, created)?;
    }
    match fs::create_dir(dir) {
        Ok(()) => created.push(dir.to_owned()),
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && safe_meta(dir)?.is_some_and(|m| m.is_dir()) => {}
        Err(e) => return Err(at(dir, e)),
    }
    Ok(())
}

fn stage_dir(root: &Path) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static INDEX: AtomicU64 = AtomicU64::new(0);
    loop {
        let path = root.join(format!(
            ".migrate-{}-{}",
            std::process::id(),
            INDEX.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(at(&path, e)),
        }
    }
}

// Publish complete files exclusively. Windows MoveFileW never replaces a destination.
#[cfg(windows)]
fn publish(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (source, target) = (wide(source), wide(target));
    // SAFETY: both paths are terminated UTF-16 buffers valid for the duration of the call.
    if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn publish(source: &Path, target: &Path) -> io::Result<()> {
    fs::hard_link(source, target)
}

impl App {
    pub(super) fn preview_migration(
        &self,
        version: SourceVersion,
        source: &Path,
        materials: Option<&Path>,
    ) -> Result<ImportPlan, String> {
        let mut plan = ImportPlan::collect(
            version,
            source,
            materials,
            self.ui_cfg_path.with_file_name("assets"),
        )?;
        plan.check_settings_outputs(&self.ui_cfg_path, &self.tools_path)?;
        if version == SourceVersion::Ver1 {
            plan.input = super::migrate_v1::local_input(source, discover(version).as_deref());
        }
        plan.collect_shortcuts(&self.keymap);
        Ok(plan)
    }

    pub(super) fn apply_migration(
        &mut self,
        plan: &ImportPlan,
        restore_operations: bool,
    ) -> Result<String, String> {
        if self.custom_tools.len() + plan.tools.len() > 4096 {
            return Err(tr("合并后超出 4096 个自定义工具的上限。").into());
        }
        if plan
            .chords
            .iter()
            .map(|(_, c)| c)
            .chain(plan.commands.iter().map(|(_, c)| c))
            .any(|c| self.keymap.bindings.values().any(|v| v.contains(c)))
        {
            return Err(tr("快捷键自预览后已改变，请重新预览。").into());
        }
        let mut roots = self.ui_cfg.sai_assets.clone();
        let default_destination =
            roots.is_empty() && texture::write_root().ok().as_ref() == Some(&plan.destination);
        if plan.has_materials && !default_destination {
            roots.retain(|p| p != &plan.destination);
            roots.insert(0, plan.destination.clone());
            if roots.len() > 64 {
                return Err(tr("合并后超出 64 个素材目录的上限。").into());
            }
            let mut cfg = self.ui_cfg.clone();
            cfg.sai_assets.clone_from(&roots);
            if serde_json::to_vec(&cfg).map_err(|e| e.to_string())?.len() as u64
                > sumi_core::io::MAX_SETTINGS_BYTES
            {
                return Err(tr("合并后的界面设置超过 16 MiB。").into());
            }
        }
        let old_tools = self.custom_tools.len();
        let old_sets = self.extra_sets.len();
        let imported = self.import_sai_tools_with_uids(&plan.folder);
        let added = imported.added;
        let skipped = imported.skipped;
        let result = (|| {
            if !skipped.is_empty() {
                return Err(trf(
                    "未能导入：{names}",
                    &[("names", &skipped.join(tr("、")))],
                ));
            }
            if self.extra_sets.len() > 256 {
                return Err(tr("合并后超出 256 个自定义工具组的上限。").into());
            }
            if added != 0
                && serde_json::to_vec_pretty(&self.tools_snapshot())
                    .map_err(|e| e.to_string())?
                    .len() as u64
                    > sumi_core::io::MAX_SETTINGS_BYTES
            {
                return Err(tr("合并后的工具设置超过 16 MiB。").into());
            }
            plan.copy_materials()
        })();
        if let Err(err) = result {
            self.custom_tools.truncate(old_tools);
            self.extra_sets.truncate(old_sets);
            return Err(err);
        }
        bind_tool_shortcuts(&mut self.keymap, &plan.chords, &imported.uids);
        for (action, chord) in &plan.commands {
            self.keymap
                .bindings
                .entry(action.id.into())
                .or_default()
                .push(chord.clone());
        }
        if plan.has_materials {
            self.ui_cfg.sai_assets = roots;
            texture::refresh();
            self.apply_asset_roots();
        }
        let args: &[(&str, &dyn std::fmt::Display)] = &[
            ("tools", &added),
            ("files", &plan.files.len()),
            ("shortcuts", &(plan.chords.len() + plan.commands.len())),
        ];
        Ok(
            match (restore_operations, plan.input != Default::default()) {
                (false, false) => trf(
                    "已导入 {tools} 个工具、{files} 个素材文件和 {shortcuts} 个快捷键。",
                    args,
                ),
                (true, false) => trf(
                    "已导入 {tools} 个工具、{files} 个素材文件和 {shortcuts} 个快捷键。已还原支持的 Ver.1 操作",
                    args,
                ),
                (false, true) => trf(
                    "已导入 {tools} 个工具、{files} 个素材文件和 {shortcuts} 个快捷键。已继承 Ver.1 输入设置",
                    args,
                ),
                (true, true) => trf(
                    "已导入 {tools} 个工具、{files} 个素材文件和 {shortcuts} 个快捷键。已还原支持的 Ver.1 操作。已继承 Ver.1 输入设置",
                    args,
                ),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(test: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("sumi-migration-{test}-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn file(&self, rel: &str, data: impl AsRef<[u8]>) {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        fn plan(&self, version: SourceVersion) -> ImportPlan {
            ImportPlan::collect(
                version,
                &self.0.join("SAI"),
                None,
                self.0.join("sumi/assets"),
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn bmp(gray: u8) -> Vec<u8> {
        texture::Texture {
            width: 1,
            height: 1,
            gray: vec![gray],
        }
        .to_bmp()
    }

    #[test]
    fn migration_shortcuts_use_matched_and_new_tool_uids() {
        let mut keys = Keymap {
            bindings: Default::default(),
        };
        let first = Chord::from_vk(65, 0).unwrap();
        let second = Chord::from_vk(66, 0).unwrap();
        let original = Chord::from_vk(67, 0).unwrap();
        keys.assign("Tool_cell_51", vec![original.clone()]);
        let bindings = [(0, first.clone()), (2, second.clone())];
        bind_tool_shortcuts(&mut keys, &bindings, &[Some(51), None, Some(93)]);
        assert_eq!(keys.get("Tool_cell_51"), &[original, first]);
        assert_eq!(keys.get("Tool_cell_93"), &[second]);
    }

    #[test]
    fn preview_cancel_then_confirm_uses_only_listed_files() {
        let f = Fixture::new("confirm");
        for (file, data) in [
            ("_0.saitset", ".\n0=7"),
            ("_7.saitgrp", "name=U:画具\n.\n2=30\n5=41"),
            ("30.saitdat", "tidstr=S:pencil\nname=U:炭笔\nvkc=I:65"),
            ("41.saitdat", "tidstr=S:future\nname=U:不支持"),
        ] {
            f.file(&format!("SAI/settings/custool/nrm/{file}"), data);
        }
        f.file(
            "SAI/settings/custool/ink/0.saitdat",
            "tidstr=S:inkpen\nname=U:钢笔\nvkc=I:65",
        );
        f.file("SAI/settings/scatter/雪.bmp", bmp(73));
        f.file("SAI/settings/scatter/雪.ini", "[Parameters]\nCount=2");
        f.file("SAI/settings/scatter/unrelated.ini", "ignored");
        f.file("SAI/settings/scatter/license.slc", "test sentinel");
        f.file("SAI/settings/custool/nrm/license.slc", "test sentinel");
        let destination = f.0.join("sumi/assets");
        let plan = f.plan(SourceVersion::Ver2);
        assert_eq!(plan.tools, ["画具 / 炭笔", "Ver.2 钢笔工具 / 钢笔"]);
        assert_eq!(plan.folder.groups[0].tools[0].0, 2);
        assert_eq!(plan.files.len(), 2);
        assert!(plan.warnings.iter().any(|w| w.contains("不支持")));
        assert!(!plan.warnings.iter().any(|w| w.contains("license")));
        drop(plan);
        assert!(!destination.exists());
        let mut plan = f.plan(SourceVersion::Ver2);
        let empty_keys = Keymap {
            bindings: Default::default(),
        };
        plan.collect_shortcuts(&empty_keys);
        assert_eq!(plan.shortcuts, ["A → 炭笔"]);
        assert!(
            plan.warnings
                .iter()
                .any(|w| w.contains("钢笔：热键 A 已被占用"))
        );
        plan.copy_materials().unwrap();
        assert_eq!(
            fs::read(destination.join("scatter/雪.bmp")).unwrap(),
            bmp(73)
        );
        assert_eq!(
            fs::read(f.0.join("SAI/settings/scatter/雪.bmp")).unwrap(),
            bmp(73)
        );
        assert!(destination.join("scatter/雪.ini").is_file());
        assert!(!destination.join("scatter/unrelated.ini").exists());
        assert!(!destination.join("scatter/license.slc").exists());
        assert!(f.plan(SourceVersion::Ver2).files.is_empty());
    }

    #[test]
    fn changed_sources_and_destination_collisions_roll_back_and_can_retry() {
        let f = Fixture::new("rollback");
        f.file("SAI/papertex/a.bmp", bmp(1));
        f.file("SAI/papertex/b.bmp", bmp(2));
        let plan = f.plan(SourceVersion::Ver2);
        f.file("SAI/papertex/b.bmp", "damaged");
        assert!(plan.copy_materials().is_err());
        assert!(!f.0.join("sumi").exists());
        f.file("SAI/papertex/b.bmp", bmp(2));
        let plan = f.plan(SourceVersion::Ver2);
        f.file("sumi/assets/papertex/b.bmp", bmp(3));
        assert!(plan.copy_materials().is_err());
        assert!(!f.0.join("sumi/assets/papertex/a.bmp").exists());
        assert_eq!(
            fs::read(f.0.join("sumi/assets/papertex/b.bmp")).unwrap(),
            bmp(3)
        );
        let retry = f.plan(SourceVersion::Ver2);
        assert_eq!(retry.files.len(), 1);
        retry.copy_materials().unwrap();
        assert_eq!(
            fs::read(f.0.join("sumi/assets/papertex/a.bmp")).unwrap(),
            bmp(1)
        );
        assert_eq!(fs::read(f.0.join("SAI/papertex/b.bmp")).unwrap(), bmp(2));
    }

    #[test]
    fn ver1_tools_use_numbered_slots_and_only_matching_materials() {
        let f = Fixture::new("ver1");
        f.file(
            "SAI/toolnrm/007.ini",
            "[ToolParam]\nid=1\nname=Dry\nbrsize=250\nbrfnam=Fiber",
        );
        f.file("SAI/toolnrm/1000.ini", "[ToolParam]\nid=1\nname=OutOfRange");
        f.file("SAI/toolnrm/license.slc", "test sentinel");
        f.file("SAI/blotmap/Fiber.bmp", bmp(50));
        f.file("SAI/brushtex/license.bmp", "test sentinel");
        f.file("SAI/brushtex/wrong.bmp", "bad");
        let plan = f.plan(SourceVersion::Ver1);
        assert_eq!(plan.tools, ["Ver.1 普通工具 / Dry"]);
        let (cell, tool) = &plan.folder.groups[0].tools[0];
        assert_eq!(*cell, 7);
        assert_eq!(tool.size_x10, Some(250));
        assert_eq!(tool.shape.as_ref().unwrap().name, "Fiber");
        assert_eq!(plan.files.len(), 1);
        assert!(plan.warnings.iter().any(|w| w.contains("wrong.bmp")));
        assert!(!plan.warnings.iter().any(|w| w.contains("license")));
        plan.copy_materials().unwrap();
        assert_eq!(
            fs::read(f.0.join("sumi/assets/brushfom/blotmap/Fiber.bmp")).unwrap(),
            bmp(50)
        );
    }

    #[test]
    fn preview_skips_reserved_command_and_tool_shortcuts() {
        use eframe::egui::{Key, Modifiers};
        let f = Fixture::new("reserved-keys");
        f.file(
            "SAI/settings/custool/nrm/0.saitdat",
            "tidstr=S:pencil\nname=U:炭笔\nvkc=I:32",
        );
        let mut plan = f.plan(SourceVersion::Ver2);
        let action = &crate::keymap::actions()[0];
        plan.commands
            .push((action, Chord::new(Key::Tab, Modifiers::CTRL)));
        plan.collect_shortcuts(&Keymap {
            bindings: Default::default(),
        });
        assert!(plan.commands.is_empty() && plan.chords.is_empty() && plan.shortcuts.is_empty());
        assert!(
            plan.warnings
                .iter()
                .any(|s| s.contains("Ctrl+Tab") && s.contains("切换画布"))
        );
        assert!(
            plan.warnings
                .iter()
                .any(|s| s.contains("炭笔") && s.contains("空格键"))
        );
    }

    #[test]
    fn preview_ssd_uses_stored_slots_and_preserves_existing_shortcut_owners() {
        let f = Fixture::new("preview-ssd");
        const SSD: &[u8] =
            include_bytes!("../../../sumi-format/tests/fixtures/preview-settings2.ssd");
        f.file("SAI/settings2.ssd", SSD);
        let keys = Keymap::defaults();
        let chord = Chord::from_vk(0x7b, 7).unwrap();
        let mut plan = f.plan(SourceVersion::Ver2);
        plan.collect_shortcuts(&keys);
        assert_eq!(plan.tools, ["Ver.2 普通工具 / 墨铅笔"]);
        assert_eq!(plan.folder.groups[0].tools[0].0, 37);
        assert_eq!(plan.commands.len(), 1);
        assert_eq!(plan.commands[0].0.id, "File_New");
        assert_eq!(plan.commands[0].1, chord);
        assert_eq!(plan.shortcuts.len(), 1);
        let mut keys = keys;
        keys.set("File_Open", vec![chord.clone()]);
        let mut conflict = f.plan(SourceVersion::Ver2);
        conflict.collect_shortcuts(&keys);
        assert!(conflict.commands.is_empty() && conflict.shortcuts.is_empty());
        assert!(conflict.warnings.iter().any(|s| s.contains("已被占用")));
        assert_eq!(keys.lookup(&chord), Some("File_Open"));
        assert_eq!(fs::read(f.0.join("SAI/settings2.ssd")).unwrap(), SSD);
    }

    #[test]
    fn demo_container_and_separate_install_materials_have_distinct_sources() {
        let f = Fixture::new("demo");
        f.file("SAI/settings2.ssd", "test marker");
        f.file("Install/brshape/A.bmp", bmp(90));
        let plan = ImportPlan::collect(
            SourceVersion::Ver2,
            &f.0.join("SAI"),
            Some(&f.0.join("Install")),
            f.0.join("sumi/assets"),
        )
        .unwrap();
        assert!(plan.tools.is_empty());
        assert_eq!(plan.files.len(), 1);
        assert!(plan.warnings.iter().any(|s| s.contains("settings2.ssd")));
        assert!(
            ImportPlan::collect(
                SourceVersion::Ver2,
                &f.0.join("SAI"),
                Some(&f.0.join("Install")),
                f.0.join("Install/assets")
            )
            .is_err()
        );
        assert!(!f.0.join("Install/assets").exists());
    }

    #[test]
    fn numbered_tools_in_a_renamed_backup() {
        let fixture = Fixture::new("review-renamed-backup");
        fixture.file("MyBrushes/7.saitdat", "tidstr=S:pencil\nname=U:Charcoal");
        let plan = ImportPlan::collect(
            SourceVersion::Ver2,
            &fixture.0.join("MyBrushes"),
            None,
            fixture.0.join("sumi/assets"),
        )
        .unwrap();
        let names: Vec<_> = plan
            .folder
            .groups
            .iter()
            .flat_map(|g| &g.tools)
            .map(|(_, tool)| tool.name.as_str())
            .collect();
        assert_eq!(names, ["Charcoal"]);
    }

    #[test]
    fn migration_skips_reserved_canvas_shortcut() {
        let fixture = Fixture::new("review-reserved-chord");
        fixture.file("SAI/nrm/0.saitdat", "tidstr=S:pencil\nname=U:Pencil");
        let mut plan = fixture.plan(SourceVersion::Ver2);
        let action = crate::keymap::actions()
            .iter()
            .find(|a| a.id == "File_New")
            .unwrap();
        let chord = Chord::from_vk(0x09, 2).unwrap();
        plan.commands.push((action, chord));

        let mut keys = Keymap::defaults();
        keys.set("View_Next", vec![]);
        plan.collect_shortcuts(&keys);
        assert!(
            plan.commands.is_empty(),
            "Ctrl+Tab is consumed before keymap lookup"
        );
    }

    #[test]
    fn settings_outputs_are_checked_even_when_assets_are_separate() {
        let f = Fixture::new("settings-outputs");
        f.file("backup/settings/custool/nrm/7.saitdat", "tidstr=S:pencil");
        let install = f.0.join("backup");
        assert_eq!(
            protected_root(SourceVersion::Ver2, &install.join("settings/ink")),
            install
        );
        let config = f.0.join("sumi/ui.json");
        let tools = f.0.join("sumi/tools.json");
        let plan = ImportPlan::collect(
            SourceVersion::Ver2,
            &install.join("settings/custool/nrm"),
            None,
            f.0.join("separate-assets"),
        )
        .unwrap();
        assert!(plan.check_settings_outputs(&config, &tools).is_ok());
        assert!(
            plan.check_settings_outputs(&install.join("sumi/ui.json"), &tools)
                .is_err()
        );
        assert!(
            plan.check_settings_outputs(&config, &install.join("sumi/tools.json"))
                .is_err()
        );
        assert!(!install.join("sumi").exists());
    }

    #[test]
    fn renamed_install_keeps_its_sibling_folders_read_only() {
        let fixture = Fixture::new("review-renamed-install");
        fixture.file("SAI2-backup/settings/papertex/paper.bmp", bmp(80));
        let install = fixture.0.join("SAI2-backup");
        let plan = ImportPlan::collect(
            SourceVersion::Ver2,
            &install.join("settings"),
            None,
            install.join("sumi/assets"),
        );
        assert!(
            plan.is_err(),
            "the destination is inside the same SAI backup"
        );
    }
}
