//! Ported from GrazySAI (`crates/paint-brush/src/sai2_tool.rs`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//! Reads custom tools without converting, clamping, or discarding unknown SAI settings.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .take_while(|line| *line != "--EOF--")
}

fn untyped(value: &str) -> &str {
    match value.split_once(':') {
        Some((tag, value)) if tag.len() == 1 => value,
        _ => value,
    }
}

/// Flattens `key=T:value` sections, stripping one-character type tags.
/// The first occurrence wins, including across sections; BOM and CRLF are accepted.
pub fn values(text: &str) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    for line in lines(text) {
        if let Some((key, value)) = line.split_once('=') {
            result
                .entry(key.to_owned())
                .or_insert_with(|| untyped(value).to_owned());
        }
    }
    result
}

/// One tool in SAI units. Missing or malformed scalar settings remain `None`.
/// Required nested settings must all be present to expose an aggregate; incomplete
/// aggregates and settings outside this API remain available in `values`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaiTool {
    /// Observed IDs: pencil, airbrush, brush, water, marker, eraser, blur, smudge,
    /// scatter, effpen, bucket, gradation, dotpen, binpen, biners, selpen, selers,
    /// bselpen, bselers, inkpen, inkline, inkcurv, inkers, inkchg, inkprs,
    /// binkpen, binkline, binkcurv, binkers, binkchg, pathedit, pathplot, shapecol.
    /// Unknown IDs are retained so newer SAI versions remain importable.
    pub tid: String,
    pub xid: String,
    pub name: String,
    /// `vkc`, a virtual key code.
    pub key: Option<u32>,
    /// `cursize`, diameter multiplied by ten.
    pub size_x10: Option<u32>,
    /// `minsize`, percent.
    pub min_size: Option<u32>,
    /// `curdens`, percent.
    pub density: Option<u32>,
    /// `mindens`, percent.
    pub min_density: Option<u32>,
    /// `wavno`, 0 (softest) through 4.
    pub hardness_step: Option<u32>,
    pub size_by_pressure: Option<bool>,
    pub density_by_pressure: Option<bool>,
    pub blending: Option<u32>,
    pub dilution: Option<u32>,
    pub persistence: Option<u32>,
    pub blend_by_pressure: Option<bool>,
    /// `blurthres`, percent.
    pub blur_pressure: Option<u32>,
    /// `hardness`, percent, distinct from `wavno`.
    pub sharpness: Option<u32>,
    /// `densamp`, percent.
    pub amplify: Option<u32>,
    pub ver1_density: Option<bool>,
    /// `scatspc`: GrazySAI divides by 100 for its diameter-relative spacing.
    /// Kept as the original integer (100 corresponds to one diameter there).
    pub spacing: Option<u32>,
    pub shape: Option<SaiShape>,
    pub texture: Option<SaiTexture>,
    /// All keys, including mapped keys, with type prefixes stripped.
    pub values: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaiShape {
    /// `fomcat`: 0 none, 1 blotmap, 2 bristle (confirmed by GrazySAI).
    /// 4 also occurs in scatter tools; its precise asset category is unverified.
    /// Category 3 is not established by the reference. No category is remapped.
    pub category: u32,
    pub name: String,
    /// `blotval`, percent; may be inactive for non-blot categories.
    pub strength: u32,
    /// `blotscl`, percent.
    pub scale: u32,
    pub bristle: Option<SaiBristle>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaiBristle {
    pub min: u32,
    pub size: u32,
    pub random: u32,
    /// `brsldir`, an unconverted SAI enum.
    pub direction: u32,
    /// `brslturnf`; the exact turning behavior is not documented by GrazySAI.
    pub turn: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaiTexture {
    /// `texnam`; an empty name alone does not establish layer paper.
    pub name: String,
    /// Interprets `texcat=1` as layer paper; this is provisional: the inspected
    /// files only demonstrate 0 (none) and 2 (named brush texture).
    pub layer_paper: bool,
    /// `texval`, percent.
    pub strength: u32,
    /// `texscl`, percent.
    pub scale: u32,
    /// Provisional mapping of legacy `texscrf` to affect-by-min-density.
    /// GrazySAI does not interpret it; newer files also have numeric `texscr`.
    /// Neither `texscr` nor `texivtf` is silently substituted for this flag.
    pub by_min_density: bool,
}

fn number(v: &BTreeMap<String, String>, key: &str) -> Option<u32> {
    v.get(key)?.trim().parse().ok()
}

fn flag(v: &BTreeMap<String, String>, key: &str) -> Option<bool> {
    Some(v.get(key)?.trim().parse::<i64>().ok()? != 0)
}

fn shape(v: &BTreeMap<String, String>) -> Option<SaiShape> {
    let category = number(v, "fomcat")?;
    let bristle = || {
        Some(SaiBristle {
            min: number(v, "brslmin")?,
            size: number(v, "brslsiz")?,
            random: number(v, "brslrnd")?,
            direction: number(v, "brsldir")?,
            turn: flag(v, "brslturnf")?,
        })
    };
    Some(SaiShape {
        category,
        name: v.get("fomnam")?.clone(),
        strength: number(v, "blotval")?,
        scale: number(v, "blotscl")?,
        bristle: if category == 2 { bristle() } else { None },
    })
}

fn texture(v: &BTreeMap<String, String>) -> Option<SaiTexture> {
    let category = number(v, "texcat")?;
    if !matches!(category, 1 | 2) {
        return None;
    }
    Some(SaiTexture {
        name: v.get("texnam")?.clone(),
        layer_paper: category == 1,
        strength: number(v, "texval")?,
        scale: number(v, "texscl")?,
        // newer files (most of an artist's 2024 set) have no `texscrf` but a
        // numeric `texscr` of unknown meaning: then SAI's default, on
        by_min_density: flag(v, "texscrf").unwrap_or(true),
    })
}

/// Returns `None` if `tidstr` is absent; unknown tool IDs are valid raw tools.
pub fn parse_tool(text: &str) -> Option<SaiTool> {
    let v = values(text);
    Some(SaiTool {
        tid: v.get("tidstr")?.clone(),
        xid: v.get("xidstr").cloned().unwrap_or_default(),
        name: v.get("name").cloned().unwrap_or_default(),
        key: number(&v, "vkc"),
        size_x10: number(&v, "cursize"),
        min_size: number(&v, "minsize"),
        density: number(&v, "curdens"),
        min_density: number(&v, "mindens"),
        hardness_step: number(&v, "wavno"),
        size_by_pressure: flag(&v, "szprsf"),
        density_by_pressure: flag(&v, "dnprsf"),
        blending: number(&v, "blend"),
        dilution: number(&v, "dilution"),
        persistence: number(&v, "persist"),
        blend_by_pressure: flag(&v, "blprsf"),
        blur_pressure: number(&v, "blurthres"),
        sharpness: number(&v, "hardness"),
        amplify: number(&v, "densamp"),
        ver1_density: flag(&v, "v1dnprsf"),
        spacing: number(&v, "scatspc"),
        shape: shape(&v),
        texture: texture(&v),
        values: v,
    })
}

/// A named group and its numerically ordered (cell, tool file number) entries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaiGroup {
    pub name: String,
    pub cells: Vec<(usize, u32)>,
}

fn section(text: &str, index: usize) -> String {
    let mut part = 0;
    lines(text)
        .filter(|line| {
            if *line == "." {
                part += 1;
                false
            } else {
                part == index
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn cells(text: &str) -> Option<Vec<(usize, u32)>> {
    let mut cells: Vec<_> = values(&section(text, 1))
        .into_iter()
        .filter_map(|(k, v)| Some((k.parse().ok()?, v.parse().ok()?)))
        .collect();
    cells.sort_by_key(|&(cell, _)| cell);
    (cells.len() <= 4096 && cells.iter().all(|&(cell, _)| cell < 4096)).then_some(cells)
}

/// Reads the header name and first cell section, ignoring subsequent UI state.
pub fn parse_group(text: &str) -> Option<SaiGroup> {
    Some(SaiGroup {
        name: values(&section(text, 0)).get("name")?.clone(),
        cells: cells(text)?,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolFolder {
    pub groups: Vec<ToolGroupEntry>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolGroupEntry {
    pub name: String,
    pub tools: Vec<(usize, SaiTool)>,
}

fn read(path: &Path, warnings: &mut Vec<String>) -> Option<String> {
    match read_text(path) {
        Ok(text) => Some(text),
        Err(error) => {
            warnings.push(format!("{}: {error}", path.display()));
            None
        }
    }
}

fn read_text(path: &Path) -> std::io::Result<String> {
    // A numbered tool, group, or sibling nrm directory may itself be a link.
    // Never follow it into an unrelated file when importing a settings folder.
    for item in [path.parent().unwrap_or(path), path] {
        let metadata = fs::symlink_metadata(item)?;
        #[cfg(windows)]
        let linked = std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0;
        #[cfg(not(windows))]
        let linked = metadata.is_symlink();
        if linked {
            return Err(std::io::Error::other(crate::Notice::keyed(
                "跳过文件系统链接",
                "Skipped a file system link",
                &[],
            )));
        }
        if item == path && !metadata.is_file() {
            return Err(std::io::Error::other(crate::Notice::keyed(
                "工具设置不是普通文件",
                "The tool settings are not a regular file",
                &[],
            )));
        }
    }
    let text =
        String::from_utf8(crate::io::read_small_file(path)?).map_err(std::io::Error::other)?;
    if text.lines().take(16_385).count() > 16_384 {
        return Err(std::io::Error::other("SAI settings exceed 16384 lines"));
    }
    Ok(text)
}

fn resolve(dir: &Path, id: u32, seen: &mut BTreeSet<PathBuf>) -> Result<SaiTool, String> {
    let data = dir.join(format!("{id}.saitdat"));
    if fs::symlink_metadata(&data).is_ok() {
        let text = read_text(&data).map_err(|e| format!("{}: {e}", data.display()))?;
        return parse_tool(&text).ok_or_else(|| format!("{}: missing tidstr", data.display()));
    }
    let link = dir.join(format!("{id}.saitlnk"));
    if seen.len() >= 64 {
        return Err(format!("{}: more than 64 tool links", link.display()));
    }
    if !seen.insert(link.clone()) {
        return Err(format!("{}: link cycle", link.display()));
    }
    let text = read_text(&link).map_err(|e| format!("{}: {e}", link.display()))?;
    let v = values(&text);
    // All observed links use category 1 and reference the normal-layer tools.
    // Reject other categories rather than inventing a target-folder mapping.
    if number(&v, "tarcat") != Some(1) {
        return Err(format!("{}: unsupported or missing tarcat", link.display()));
    }
    let target = number(&v, "tarid").ok_or_else(|| format!("{}: invalid tarid", link.display()))?;
    let target_dir = if dir.file_name().is_some_and(|name| name == "nrm") {
        dir.to_path_buf()
    } else {
        dir.parent().unwrap_or(dir).join("nrm")
    };
    resolve(&target_dir, target, seen)
}

/// Reads one `custool/<kind>` directory, without descending into backups.
/// Set entries are ordered by numeric cell, then unlisted groups by file number.
/// Category-1 links resolve into sibling `nrm`; unsupported categories, cycles,
/// invalid tools and I/O failures are skipped with warnings. Missing sets are
/// warned about and fall back to numeric group order.
pub fn read_folder(dir: &Path) -> ToolFolder {
    let mut result = ToolFolder {
        groups: Vec::new(),
        warnings: Vec::new(),
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            result.warnings.push(format!("{}: {e}", dir.display()));
            return result;
        }
    };
    let mut groups = BTreeMap::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "saitgrp")
                    && let Some(id) = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|s| s.strip_prefix('_'))
                        .and_then(|s| s.parse::<u32>().ok())
                {
                    groups.insert(id, path);
                    if groups.len() > 256 {
                        result
                            .warnings
                            .push("SAI settings exceed 256 groups".into());
                        return result;
                    }
                }
            }
            Err(e) => result.warnings.push(format!("{}: {e}", dir.display())),
        }
    }
    let mut order: Vec<_> = read(&dir.join("_0.saitset"), &mut result.warnings)
        .and_then(|s| cells(&s).map(|c| c.into_iter().map(|(_, id)| id).collect()))
        .unwrap_or_default();
    order.extend(groups.keys().copied());
    let mut seen = BTreeSet::new();
    let mut tool_count = 0;
    for id in order {
        if !seen.insert(id) {
            continue;
        }
        let Some(path) = groups.get(&id) else {
            result
                .warnings
                .push(format!("{}: missing group _{id}.saitgrp", dir.display()));
            continue;
        };
        let Some(text) = read(path, &mut result.warnings) else {
            continue;
        };
        let Some(group) = parse_group(&text) else {
            result.warnings.push(format!(
                "{}: missing group name or too many tool cells",
                path.display()
            ));
            continue;
        };
        let mut tools = Vec::new();
        for (cell, tool) in group.cells {
            tool_count += 1;
            if tool_count > 4096 {
                result
                    .warnings
                    .push("SAI settings exceed 4096 tool cells".into());
                return result;
            }
            match resolve(dir, tool, &mut BTreeSet::new()) {
                Ok(tool) => tools.push((cell, tool)),
                Err(e) => result.warnings.push(e),
            }
        }
        result.groups.push(ToolGroupEntry {
            name: group.name,
            tools,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_sai_settings_and_long_link_chains_are_rejected() {
        let dir = std::env::temp_dir()
            .join(format!("sumi-saitool-limits-{}", std::process::id()))
            .join("nrm");
        fs::create_dir_all(&dir).unwrap();
        for name in ["_0.saitset", "_0.saitgrp", "1.saitdat", "2.saitlnk"] {
            let path = dir.join(name);
            let file = fs::File::create(&path).unwrap();
            file.set_len(crate::io::MAX_SETTINGS_BYTES + 1).unwrap();
            drop(file);
            assert!(read_text(&path).is_err());
            assert_eq!(
                fs::metadata(&path).unwrap().len(),
                crate::io::MAX_SETTINGS_BYTES + 1
            );
        }
        assert!(
            resolve(&dir, 1, &mut BTreeSet::new())
                .unwrap_err()
                .contains("16 MiB")
        );
        assert!(
            resolve(&dir, 2, &mut BTreeSet::new())
                .unwrap_err()
                .contains("16 MiB")
        );
        assert!(!read_folder(&dir).warnings.is_empty());
        for id in 3..=67 {
            fs::write(
                dir.join(format!("{id}.saitlnk")),
                format!("tarcat=I:1\ntarid=I:{}", id + 1),
            )
            .unwrap();
        }
        assert!(
            resolve(&dir, 3, &mut BTreeSet::new())
                .unwrap_err()
                .contains("64 tool links")
        );
        let path = dir.join("many.saitdat");
        fs::write(&path, "x=I:1\n".repeat(16_385)).unwrap();
        assert!(
            read_text(&path)
                .unwrap_err()
                .to_string()
                .contains("16384 lines")
        );
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn raw_values() {
        let v = values(
            "\u{feff}a=I:12\r\nb=U:中文\r\n.\r\na=I:99\r\nc=F:1.5\r\nd=S:a:b=c\r\ne=raw:value\r\n--EOF--\r\nf=I:1",
        );
        assert_eq!(
            v,
            BTreeMap::from([
                ("a".into(), "12".into()),
                ("b".into(), "中文".into()),
                ("c".into(), "1.5".into()),
                ("d".into(), "a:b=c".into()),
                ("e".into(), "raw:value".into()),
            ])
        );
    }

    #[test]
    fn pencil_in_sai_units() {
        let t = parse_tool("tidstr=S:pencil\nname=U:铅笔测试\nvkc=I:80\n.\ncursize=I:123\nminsize=I:17\ncurdens=I:84\nmindens=I:9\nwavno=I:3\nszprsf=I:1\ndnprsf=I:0\nhardness=I:42\ndensamp=I:130\nv1dnprsf=I:1\nscatspc=I:25\nunknown=I:-7\n--EOF--").expect("tool");
        assert_eq!(
            (t.tid.as_str(), t.xid.as_str(), t.name.as_str()),
            ("pencil", "", "铅笔测试")
        );
        assert_eq!(
            (t.key, t.size_x10, t.min_size),
            (Some(80), Some(123), Some(17))
        );
        assert_eq!(
            (t.density, t.min_density, t.hardness_step),
            (Some(84), Some(9), Some(3))
        );
        assert_eq!(
            (t.size_by_pressure, t.density_by_pressure),
            (Some(true), Some(false))
        );
        assert_eq!(
            (t.sharpness, t.amplify, t.ver1_density, t.spacing),
            (Some(42), Some(130), Some(true), Some(25))
        );
        assert_eq!(t.values["unknown"], "-7");
        assert_eq!((t.blending, t.shape, t.texture), (None, None, None));
        assert!(parse_tool("name=U:no type").is_none());
        let bad = parse_tool("tidstr=S:future\ncursize=I:-2\ncurdens=I:4294967296\nszprsf=S:bad")
            .expect("raw tool");
        assert_eq!(
            (bad.size_x10, bad.density, bad.size_by_pressure),
            (None, None, None)
        );
    }

    #[test]
    fn watercolor_shape_and_texture() {
        let t = parse_tool("tidstr=S:water\nxidstr=S:artwater\nblend=I:51\ndilution=I:32\npersist=I:77\nblprsf=I:1\nblurthres=I:48\nfomcat=I:1\nfomnam=U:Test blots\nblotval=I:64\nblotscl=I:150\ntexcat=I:2\ntexnam=U:Test paper\ntexval=I:82\ntexscl=I:120\ntexscrf=I:1").expect("water");
        assert_eq!(t.xid, "artwater");
        assert_eq!(
            (
                t.blending,
                t.dilution,
                t.persistence,
                t.blend_by_pressure,
                t.blur_pressure
            ),
            (Some(51), Some(32), Some(77), Some(true), Some(48))
        );
        assert_eq!(
            t.shape,
            Some(SaiShape {
                category: 1,
                name: "Test blots".into(),
                strength: 64,
                scale: 150,
                bristle: None
            })
        );
        assert_eq!(
            t.texture,
            Some(SaiTexture {
                name: "Test paper".into(),
                layer_paper: false,
                strength: 82,
                scale: 120,
                by_min_density: true
            })
        );
        let json = serde_json::to_string(&t).expect("serialize");
        assert_eq!(
            serde_json::from_str::<SaiTool>(&json).expect("deserialize"),
            t
        );
    }

    #[test]
    fn bristle_and_provisional_layer_paper() {
        let t = parse_tool("tidstr=S:brush\nfomcat=I:2\nfomnam=U:Test bristle\nblotval=I:50\nblotscl=I:100\nbrslmin=I:3\nbrslsiz=I:61\nbrslrnd=I:12\nbrsldir=I:2\nbrslturnf=I:1\ntexcat=I:1\ntexnam=U:\ntexval=I:40\ntexscl=I:90\ntexscrf=I:0").expect("brush");
        assert_eq!(
            t.shape.expect("shape").bristle,
            Some(SaiBristle {
                min: 3,
                size: 61,
                random: 12,
                direction: 2,
                turn: true
            })
        );
        let texture = t.texture.expect("texture");
        assert!(texture.layer_paper);
        assert!(texture.name.is_empty());
        assert!(!texture.by_min_density);
        let incomplete =
            parse_tool("tidstr=S:brush\nfomcat=I:2\ntexcat=I:2\ntexval=I:40").expect("tool");
        assert!(incomplete.shape.is_none() && incomplete.texture.is_none());
        assert_eq!(incomplete.values["texval"], "40");
    }

    #[test]
    fn group_cells() {
        assert!(parse_group(&format!("name=S:bad\n.\n{}=1", usize::MAX)).is_none());
        let g = parse_group("\u{feff}name=U:测试组\r\n.\r\n10=100\r\n2=I:20\r\n2=99\r\nbad=7\r\n3=bad\r\n.\r\n0=9\r\n--EOF--").expect("group");
        assert_eq!(
            g,
            SaiGroup {
                name: "测试组".into(),
                cells: vec![(2, 20), (10, 100)]
            }
        );
        assert!(parse_group(".\nname=U:wrong section").is_none());
    }

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).expect("remove temporary fixture");
        }
    }

    #[test]
    fn folder_order_links_and_warnings() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let temp = TempDir(
            std::env::temp_dir().join(format!("sumi-saitool-{}-{unique}", std::process::id())),
        );
        let nrm = temp.0.join("nrm");
        let ink = temp.0.join("ink");
        fs::create_dir_all(&nrm).expect("nrm");
        fs::create_dir_all(&ink).expect("ink");
        for (file, text) in [
            ("_0.saitset", "curgid=I:1\n.\n10=1\n2=2\n.\n--EOF--"),
            ("_1.saitgrp", "name=U:First number\n.\n0=1"),
            (
                "_2.saitgrp",
                "\u{feff}name=U:First in set\r\n.\r\n10=2\r\n2=1\r\n3=3\r\n4=4\r\n5=5",
            ),
            ("_3.saitgrp", "name=U:Unlisted\n.\n0=2"),
            ("1.saitdat", "tidstr=S:inkpen\nname=U:Local"),
            ("2.saitlnk", "tarcat=I:1\ntarid=I:7\n.\n--EOF--"),
            ("3.saitdat", "name=U:Broken"),
            ("5.saitlnk", "tarcat=I:99\ntarid=I:7"),
        ] {
            fs::write(ink.join(file), text).expect("fixture");
        }
        fs::write(ink.join("4.saitdat"), [0xff]).expect("invalid UTF-8");
        fs::write(nrm.join("7.saitdat"), "tidstr=S:selpen\nname=U:Linked 中文").expect("target");
        let result = read_folder(&ink);
        assert_eq!(
            result
                .groups
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>(),
            ["First in set", "First number", "Unlisted"]
        );
        assert_eq!(
            result.groups[0]
                .tools
                .iter()
                .map(|(cell, t)| (*cell, t.name.as_str()))
                .collect::<Vec<_>>(),
            [(2, "Local"), (10, "Linked 中文")]
        );
        assert_eq!(result.groups[2].tools[0].1.tid, "selpen");
        assert_eq!(result.warnings.len(), 3);
        assert!(result.warnings.iter().any(|w| w.contains("missing tidstr")));
        assert!(result.warnings.iter().any(|w| w.contains("4.saitdat")));
        assert!(result.warnings.iter().any(|w| w.contains("tarcat")));
        fs::write(nrm.join("7.saitlnk"), "tarcat=I:1\ntarid=I:7").expect("cyclic link");
        fs::remove_file(nrm.join("7.saitdat")).expect("remove target");
        assert!(
            read_folder(&ink)
                .warnings
                .iter()
                .any(|w| w.contains("link cycle"))
        );
        assert!(!read_folder(&temp.0.join("missing")).warnings.is_empty());
    }
}

// ---- to sumi's brush ----

/// Portable bucket options. Enum mappings are inferred from SAI's panel order;
/// `sandbag` is approximated by sumi's outline gap closing. The UI also retains AA and ignore-existing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BucketSettings {
    pub tolerance: u8,
    pub gap: u32,
    pub expand: u32,
    pub merged: bool,
    pub marked: bool,
    pub mode: crate::FillMode,
    pub omissions: bool,
    #[serde(default)]
    pub antialias: bool,
    #[serde(default)]
    pub ignore_existing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GradientSettings {
    pub circular: bool,
    pub to_transparent: bool,
    pub reverse: bool,
    pub s_curve: bool,
}

/// SAI 2 encodes inheritance as 0, plain levels 0..15 as 1..16 and S-1..S-7
/// as 129..135. Return the corresponding index into `Level::all()`.
pub fn smoothing_index(tool: &SaiTool) -> Option<usize> {
    smoothing_code_index(number(&tool.values, "tabflt")?)
}

/// Shared by the per-tool tabflt field and the global Ver.1 StrokeFilter.
pub fn smoothing_code_index(code: u32) -> Option<usize> {
    match code {
        n @ 1..=16 => Some((n - 1) as usize),
        n @ 129..=135 => Some((n - 129 + 16) as usize),
        _ => None,
    }
}

/// Read the tool's stroke correction mode (修正方式) from `tfmode`.
/// A missing field inherits the global compatibility setting.
pub fn stabilizer_mode(tool: &SaiTool) -> crate::stabilizer::StabilizerMode {
    crate::stabilizer::StabilizerMode::from_sai(number(&tool.values, "tfmode").unwrap_or(0))
}

/// `extmode`: enclosed / connected / all similar; `srctype`: current /
/// marked / merged. Thresholds use the corresponding transparency/color key.
pub fn to_bucket(t: &SaiTool) -> Option<BucketSettings> {
    if t.tid != "bucket" {
        return None;
    }
    let v = &t.values;
    let mode = match number(v, "extmode") {
        Some(0) => crate::FillMode::Enclosed,
        Some(2) => crate::FillMode::AllSimilar,
        _ => crate::FillMode::Connected,
    };
    Some(BucketSettings {
        tolerance: number(
            v,
            if mode == crate::FillMode::Enclosed {
                "tthres"
            } else {
                "cthres"
            },
        )
        .unwrap_or(10)
        .min(255) as u8,
        gap: number(v, "sandbag").unwrap_or(0).min(20),
        // No expansion field is established by the available SAI fixtures.
        expand: 0,
        merged: number(v, "srctype") == Some(2),
        marked: number(v, "srctype") == Some(1),
        mode,
        omissions: false,
        // The bucket's `aaf` flag enables antialiasing and `ignexif` ignores existing pixels.
        antialias: flag(v, "aaf").unwrap_or(true),
        ignore_existing: flag(v, "ignexif").unwrap_or(false),
    })
}

/// SAI dithering has no corresponding sumi option.
pub fn to_gradient(t: &SaiTool) -> Option<GradientSettings> {
    (t.tid == "gradation").then(|| GradientSettings {
        circular: number(&t.values, "form") == Some(1),
        to_transparent: number(&t.values, "colm") == Some(1),
        reverse: flag(&t.values, "reversef").unwrap_or(false),
        s_curve: flag(&t.values, "scurvef").unwrap_or(false),
    })
}

/// Selection pens share pencil settings; binary variants retain binary dabs.
pub fn to_selection_pen(t: &SaiTool) -> Option<crate::BrushParams> {
    let tid = match t.tid.as_str() {
        "selpen" => "pencil",
        "selers" => "eraser",
        "bselpen" => "binpen",
        "bselers" => "biners",
        _ => return None,
    };
    let mut brush = t.clone();
    brush.tid = tid.into();
    to_brush(&brush)
}

/// Freehand linework input borrows pencil settings, as in GrazySAI
/// paint-brush/src/sai2_tool.rs (0dece6f). Sumi also has a binary linework group.
pub fn to_freehand_pen(t: &SaiTool) -> Option<crate::BrushParams> {
    if !matches!(t.tid.as_str(), "inkpen" | "binkpen") {
        return None;
    }
    let mut brush = brush_from_settings(t, crate::ToolKind::Pencil);
    brush.details.anti_hook = Some(number(&t.values, "antihook").unwrap_or(6).min(10) as u8);
    Some(brush)
}

/// The sumi tool a SAI tool id becomes (`None`: sumi has no such tool yet).
pub fn tool_kind(tid: &str) -> Option<crate::ToolKind> {
    use crate::ToolKind::*;
    Some(match tid {
        "pencil" => Pencil,
        "airbrush" => Airbrush,
        "brush" => Brush,
        "water" => Watercolor,
        "marker" => Marker,
        "eraser" => Eraser,
        "blur" => Blur,
        "smudge" => Smudge,
        "binpen" => Binary,
        "dotpen" => PixelPen,
        "biners" => BinaryEraser,
        "scatter" => Scatter,
        "effpen" => EffectPen,
        _ => return None,
    })
}

/// A SAI tool as sumi brush settings: the sumi preset of its kind with
/// every setting the file has (GrazySAI `sai2_tool::to_brush`, same
/// conversions). `None` for tools sumi does not have (scatter, binary pens,
/// effect pen, linework tools…).
pub fn to_brush(t: &SaiTool) -> Option<crate::BrushParams> {
    Some(brush_from_settings(t, tool_kind(&t.tid)?))
}

fn brush_from_settings(t: &SaiTool, kind: crate::ToolKind) -> crate::BrushParams {
    use crate::brush::{Bristle, BrushShape, BrushTexture, HARDNESS_STEPS, ShapeKind};
    let mut b = kind.preset();
    let pct = |v: Option<u32>| v.map(|v| (v as f32 / 100.0).clamp(0.0, 1.0));
    if let Some(v) = t.size_x10 {
        b.size = (v as f32 / 10.0).clamp(0.1, 5000.0);
    }
    if let Some(v) = pct(t.min_size) {
        b.min_size = v;
    }
    if let Some(v) = pct(t.density) {
        b.density = v.max(0.01);
    }
    if let Some(v) = pct(t.min_density) {
        b.min_density = v;
    }
    if let Some(i) = t.hardness_step {
        b.hardness = HARDNESS_STEPS[(i as usize).min(4)];
    }
    if let Some(v) = pct(t.sharpness) {
        b.sharpness = v;
    }
    if let Some(v) = t.size_by_pressure {
        b.size_by_pressure = v;
    }
    if let Some(v) = t.density_by_pressure {
        b.density_by_pressure = v;
    }
    if let Some(v) = t.ver1_density {
        b.ver1_density = v;
    }
    if let Some(v) = pct(t.amplify) {
        b.amplify = v;
    }
    if kind.mixes() {
        if let Some(v) = pct(t.blending) {
            b.blending = v;
        }
        if let Some(v) = pct(t.dilution) {
            b.dilution = v;
        }
        if let Some(v) = pct(t.persistence) {
            b.persistence = v;
        }
        if let Some(v) = t.blend_by_pressure {
            b.blend_by_pressure = v;
        }
        if let Some(v) = pct(t.blur_pressure) {
            b.blur_pressure = v;
        }
    }
    let v = &t.values;
    if kind == crate::ToolKind::PixelPen {
        b.details.layer_argb = number(v, "binsyrm") == Some(1);
        if let Some(alpha) = number(v, "opacity") {
            b.details.pixel_opacity = alpha.min(255) as u8;
            // Native dotpen has full binary coverage and a separate source alpha.
            b.density = 1.0;
            b.density_by_pressure = false;
        }
    }
    b.details.stabilizer_mode = stabilizer_mode(t);
    b.details.curve_interpolation = flag(v, "bzintf").unwrap_or(false);
    b.details.detect_turn = flag(v, "brslturnf").unwrap_or(false);
    // SAI stores mixing and blur-width sensitivity in the same tool-specific slot.
    b.details.flatten = flag(v, "flattenf").unwrap_or(false);
    let sensitivity = |key| number(v, key).unwrap_or(100).min(200) as u16;
    b.details.size_sensitivity = sensitivity("szsens");
    b.details.density_sensitivity = sensitivity("dnsens");
    if kind == crate::ToolKind::Blur {
        b.details.blur_sensitivity = sensitivity("blsens");
        b.details.blur_width_by_pressure = flag(v, "blprsf").unwrap_or(false);
    } else if kind.mixes() {
        b.details.blend_sensitivity = sensitivity("blsens");
    }
    b.details.scratch_pressure = pct(number(v, "texscr")).unwrap_or_default();
    b.details.dilution_by_pressure = flag(v, "dlprsf");
    b.details.scatter_placement = kind == crate::ToolKind::Scatter;
    b.details.image_density = pct(number(v, "scatden")).unwrap_or(1.0);
    b.details.invert_blot = flag(v, "blotinvf").unwrap_or(false);
    b.details.invert_blot_transparent = flag(v, "blotivtf").unwrap_or(false);
    // Read `blotsharpf` for blot sharpness and `keepaf` for brush, water and marker
    // opacity retention. A SAI 2 tool always has a blot kernel. A missing `blotsharpf`
    // selects SAI 2's soft default even though older sumi strokes use a sharp blot.
    b.details.sharp_blot = Some(flag(v, "blotsharpf").unwrap_or(false));
    b.details.keep_opacity = kind.mixes() && flag(v, "keepaf").unwrap_or(false);
    b.details.invert_texture = flag(v, "texinvf").unwrap_or(false);
    b.details.invert_texture_transparent = flag(v, "texivtf").unwrap_or(false);
    b.details.smudge_coloring = flag(v, "encolf").unwrap_or(false);
    b.details.smudge_color = pct(number(v, "coloring")).unwrap_or(b.details.smudge_color);
    b.details.smudge_uncolor = pct(number(v, "uncolthres")).unwrap_or(b.details.smudge_uncolor);
    // Unconfirmed: the blur width setting exists, but its key in a saved blur tool is not known.
    b.details.blur_width = pct(number(v, "bluring").or_else(|| number(v, "blurwidth")))
        .unwrap_or(b.details.blur_width)
        .min(0.5);
    if number(v, "fomcat") == Some(3) && !kind.binary() {
        b.details.image_shape = true;
        b.scatter = crate::scatter::from_tool_values(v).map(Box::new);
    }
    let scale = |v: u32| v.clamp(10, 500) as u16;
    b.shape = t
        .shape
        .as_ref()
        .filter(|s| matches!(s.category, 1 | 2) && !s.name.is_empty())
        .map(|s| {
            let pc = |v: u32| (v as f32 / 100.0).clamp(0.0, 1.0);
            BrushShape {
                kind: if s.category == 2 {
                    ShapeKind::Bristle
                } else {
                    ShapeKind::Blot
                },
                name: s.name.clone(),
                strength: pc(s.strength),
                scale: scale(s.scale),
                bristle: s
                    .bristle
                    .as_ref()
                    .map_or_else(Bristle::default, |b| Bristle {
                        hair_size: pc(b.size),
                        hair_min: pc(b.min),
                        randomize: pc(b.random),
                        direction: b.direction.min(2) as u8,
                    }),
            }
        });
    if kind == crate::ToolKind::EffectPen
        && let Some(m) = t
            .values
            .get("modstr")
            .and_then(|v| v.trim().parse::<i64>().ok())
    {
        // the blend tag as a little-endian u32 ("norm" = 1836216174)
        let tag = (m as u32).to_le_bytes();
        let text = String::from_utf8_lossy(&tag).trim_end().to_string();
        b.blend = crate::BlendMode::from_sai_tag(&text).unwrap_or_default();
    }
    if kind == crate::ToolKind::Scatter {
        b.details.scatter_hardness =
            Some(number(&t.values, "scathard").unwrap_or(100).min(100) as u8);
        // the picture and how it is strewn; the round-dab shape fields of
        // the file then describe the picture, not a blotmap
        b.scatter = crate::scatter::from_tool_values(&t.values)
            .map(Box::new)
            .or(b.scatter);
        b.shape = None;
    }
    b.texture = t
        .texture
        .as_ref()
        .filter(|x| x.layer_paper || !x.name.is_empty())
        .map(|x| BrushTexture {
            name: (!x.layer_paper).then(|| x.name.as_str().into()),
            strength: (x.strength as f32 / 100.0).clamp(0.0, 1.0),
            scale: scale(x.scale),
            by_min_density: x.by_min_density,
        });
    b
}

#[cfg(test)]
mod brush_tests {
    use super::*;

    #[test]
    fn scatter_hardness_import_uses_constructor_default() {
        for (line, expected) in [("", 100), ("scathard=I:37", 37), ("scathard=I:140", 100)] {
            let tool = parse_tool(&format!("tidstr=S:scatter\n.\n{line}\n--EOF--")).unwrap();
            let brush = to_brush(&tool).unwrap();
            assert_eq!(brush.details.scatter_hardness, Some(expected));
            let saved = serde_json::to_string(&brush).unwrap();
            assert_eq!(
                serde_json::from_str::<crate::BrushParams>(&saved).unwrap(),
                brush
            );
        }
    }

    #[test]
    fn selection_tools_keep_brush_settings_and_binary_kind() {
        for (tid, kind) in [
            ("selpen", crate::ToolKind::Pencil),
            ("selers", crate::ToolKind::Eraser),
            ("bselpen", crate::ToolKind::Binary),
            ("bselers", crate::ToolKind::BinaryEraser),
        ] {
            let t = parse_tool(&format!(
                "tidstr=S:{tid}\ncursize=I:123\ncurdens=I:65\nwavno=I:2\nminsize=I:30\nszprsf=I:0"
            ))
            .unwrap();
            let b = to_selection_pen(&t).unwrap();
            assert_eq!(b.tool, kind);
            assert_eq!(b.size, 12.3);
            assert_eq!(b.density, 0.65);
            assert_eq!(b.min_size, 0.3);
            assert_eq!(b.hardness, crate::brush::HARDNESS_STEPS[2]);
            assert!(!b.size_by_pressure);
            assert!(b.validate().is_ok());
            assert!(to_bucket(&t).is_none() && to_gradient(&t).is_none());
        }
    }

    #[test]
    fn reads_dotpen_source_and_freehand_curve_fields() {
        let parse = |tid: &str| {
            parse_tool(&format!(
                "tidstr=S:{tid}\nbzintf=I:1\nbinsyrm=I:1\nopacity=I:127\ncurdens=I:0"
            ))
            .unwrap()
        };
        let pixel = to_brush(&parse("dotpen")).unwrap();
        assert!(pixel.details.curve_interpolation && pixel.details.layer_argb);
        assert_eq!((pixel.density, pixel.details.pixel_opacity), (1.0, 127));
        for tid in ["inkpen", "binkpen"] {
            assert!(
                to_freehand_pen(&parse(tid))
                    .unwrap()
                    .details
                    .curve_interpolation
            );
        }
        let binary = to_selection_pen(&parse("bselpen")).unwrap();
        assert!(binary.details.curve_interpolation && !binary.details.layer_argb);
        assert_eq!(binary.details.pixel_opacity, 255);
        let legacy: crate::BrushParams =
            serde_json::from_str(r#"{"tool":"pixel_pen","details":{}}"#).unwrap();
        assert!(!legacy.details.curve_interpolation && !legacy.details.layer_argb);
        assert_eq!(legacy.details.pixel_opacity, 255);
    }

    #[test]
    fn custom_smoothing_uses_the_sai_menu_codes() {
        for (code, expected) in [
            (0, None),
            (1, Some(0)),
            (16, Some(15)),
            (17, None),
            (129, Some(16)),
            (135, Some(22)),
        ] {
            let tool = parse_tool(&format!("tidstr=S:pencil\ntabflt=I:{code}")).unwrap();
            assert_eq!(smoothing_index(&tool), expected);
        }
    }

    #[test]
    fn stabilizer_mode_uses_the_sai_codes() {
        use crate::stabilizer::StabilizerMode::*;
        for (text, expected) in [
            ("tidstr=S:pencil", Inherit),
            ("tidstr=S:pencil\ntfmode=I:0", Inherit),
            ("tidstr=S:pencil\ntfmode=I:1", Normal),
            ("tidstr=S:pencil\ntfmode=I:2", Ver1),
            ("tidstr=S:pencil\ntfmode=I:3", Normal),
        ] {
            let tool = parse_tool(text).unwrap();
            assert_eq!(stabilizer_mode(&tool), expected, "{text}");
            assert_eq!(to_brush(&tool).unwrap().details.stabilizer_mode, expected);
        }
    }

    #[test]
    fn bucket_and_gradient_options() {
        let t = parse_tool(
            "tidstr=S:bucket\nextmode=I:0\ntthres=I:23\ncthres=I:80\nsrctype=I:1\nsandbag=I:4\naaf=I:1\nignexif=I:1",
        )
        .unwrap();
        let b = to_bucket(&t).unwrap();
        assert_eq!(b.mode, crate::FillMode::Enclosed);
        assert_eq!((b.tolerance, b.gap, b.expand), (23, 4, 0));
        assert!(b.marked && !b.merged && b.antialias && b.ignore_existing);
        for (value, mode) in [
            (1, crate::FillMode::Connected),
            (2, crate::FillMode::AllSimilar),
        ] {
            let t = parse_tool(&format!(
                "tidstr=S:bucket\nextmode=I:{value}\ncthres=I:999\nsrctype=I:2\nsandbag=I:100"
            ))
            .unwrap();
            let b = to_bucket(&t).unwrap();
            assert_eq!((b.mode, b.tolerance, b.gap), (mode, 255, 20));
            assert!(b.merged && !b.marked);
        }
        let g = to_gradient(
            &parse_tool("tidstr=S:gradation\nform=I:1\ncolm=I:1\nreversef=I:1\nscurvef=I:1")
                .unwrap(),
        )
        .unwrap();
        assert!(g.circular && g.to_transparent && g.reverse && g.s_curve);
        assert_eq!(
            to_gradient(&parse_tool("tidstr=S:gradation\nform=S:bad\nreversef=S:bad").unwrap()),
            Some(GradientSettings::default())
        );
        assert!(to_selection_pen(&t).is_none());
        assert_eq!(
            to_bucket(&parse_tool("tidstr=S:bucket\ncthres=I:-1\nsandbag=S:bad").unwrap())
                .unwrap()
                .tolerance,
            10
        );
    }

    #[test]
    fn ordinary_picture_keeps_its_placement_and_texture_settings() {
        let t=parse_tool("tidstr=S:pencil\nfomcat=I:3\nfomnam=U:Sample\nscatden=I:65\nscatang=I:-30\nscatspc=I:20\ntexscr=I:25\ntexinvf=I:1").unwrap();
        let b = to_brush(&t).unwrap();
        assert!(b.details.image_shape && b.details.invert_texture);
        assert_eq!(b.details.image_density, 0.65);
        assert_eq!(b.details.scratch_pressure, 0.25);
        let sc = b.scatter.unwrap();
        assert_eq!(sc.shape, "Sample");
        assert_eq!(sc.spacing, 0.2);
        assert!((sc.angle.to_degrees() + 30.0).abs() < 1e-4);
    }

    #[test]
    fn tip_direction_survives_import_for_each_supported_shape() {
        use crate::scatter::AngleControl;
        let bristle = parse_tool(
            "tidstr=S:pencil\nfomcat=I:2\nfomnam=U:Tufts\nblotval=I:100\nblotscl=I:100\nbrslmin=I:20\nbrslsiz=I:50\nbrslrnd=I:0\nbrsldir=I:2\nbrslturnf=I:0",
        )
        .unwrap();
        assert_eq!(
            to_brush(&bristle).unwrap().shape.unwrap().bristle.direction,
            2
        );
        for tool in ["pencil", "scatter"] {
            let picture = parse_tool(&format!(
                "tidstr=S:{tool}\nfomcat=I:3\nfomnam=U:Leaf\nscatanc=I:2"
            ))
            .unwrap();
            assert_eq!(
                to_brush(&picture).unwrap().scatter.unwrap().angle_control,
                AngleControl::Direction
            );
        }
    }

    #[test]
    fn imports_independent_sensitivities_by_tool_kind() {
        let tool = |kind| {
            to_brush(&parse_tool(&format!("tidstr=S:{kind}\nszsens=I:60\ndnsens=I:160\nblsens=I:125\nblprsf=I:1\nflattenf=I:1")).unwrap()).unwrap()
        };
        let brush = tool("brush");
        assert_eq!(
            (
                brush.details.size_sensitivity,
                brush.details.density_sensitivity,
                brush.details.blend_sensitivity
            ),
            (60, 160, 125)
        );
        assert!(brush.details.flatten);
        let blur = tool("blur");
        assert_eq!(
            (
                blur.details.blend_sensitivity,
                blur.details.blur_sensitivity
            ),
            (100, 125)
        );
        assert!(blur.details.blur_width_by_pressure);
    }

    #[test]
    fn a_sai_watercolor_with_shape_and_texture_becomes_a_sumi_brush() {
        let text = "tidstr=S:water\nname=U:水彩\ncursize=I:255\nminsize=I:20\ncurdens=I:80\n\
                    wavno=I:2\nblend=I:40\ndilution=I:10\npersist=I:70\n\
                    fomcat=I:1\nfomnam=U:渗化\nblotval=I:50\nblotscl=I:150\n\
                    texcat=I:2\ntexnam=U:画布\ntexval=I:90\ntexscl=I:100\n--EOF--\n";
        let t = parse_tool(text).unwrap();
        let b = to_brush(&t).unwrap();
        assert_eq!(b.tool, crate::ToolKind::Watercolor);
        assert!((b.size - 25.5).abs() < 1e-4);
        assert!((b.density - 0.8).abs() < 1e-6);
        assert_eq!(b.hardness, crate::brush::HARDNESS_STEPS[2]);
        assert!((b.blending - 0.4).abs() < 1e-6);
        assert!(b.validate().is_ok());
        let shape = b.shape.clone().unwrap();
        assert_eq!((shape.name.as_str(), shape.scale), ("渗化", 150));
        assert!((shape.strength - 0.5).abs() < 1e-6);
        let tex = b.texture.clone().unwrap();
        assert_eq!(tex.name.as_deref(), Some("画布"));
        assert!(to_brush(&parse_tool("tidstr=S:bucket\n").unwrap()).is_none());
        // no blotsharpf / keepaf: SAI's defaults
        assert_eq!(b.details.sharp_blot, Some(false));
        assert!(!b.details.keep_opacity);
    }

    #[test]
    fn reads_sharp_blot_and_keep_opacity() {
        let brush =
            to_brush(&parse_tool("tidstr=S:brush\nblotsharpf=I:1\nkeepaf=I:1\n").unwrap()).unwrap();
        assert_eq!(brush.details.sharp_blot, Some(true));
        assert!(brush.details.keep_opacity);
        // Only mixing tools (brush, watercolor, marker) use `keepaf`.
        let pencil =
            to_brush(&parse_tool("tidstr=S:pencil\nblotsharpf=I:1\nkeepaf=I:1\n").unwrap())
                .unwrap();
        assert_eq!(pencil.details.sharp_blot, Some(true));
        assert!(!pencil.details.keep_opacity);
        let marker = to_brush(&parse_tool("tidstr=S:marker\nkeepaf=I:1\n").unwrap()).unwrap();
        assert!(marker.details.keep_opacity);
    }
}
