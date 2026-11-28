//! Read-only import of tools and command shortcuts from preview-era SAI 2 settings.
//! Such files use VFS-0002, even with the .ssd extension.
mod vfs;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;
use sumi_core::saitool::{self, SaiTool, ToolFolder, ToolGroupEntry};
use vfs::{Vfs, invalid};

/// SAI 2 limits shortcut and tool settings files to fit its 256 KiB buffers.
const MAX_MEMBER: usize = 0x3ffef;

pub struct Settings {
    pub folder: ToolFolder,
    /// Keys are modifier group * 256 + Windows VK, values are command resource names.
    pub shortcuts: BTreeMap<u16, String>,
}

pub fn read(path: &Path) -> io::Result<Settings> {
    parse(File::open(path)?)
}

fn parse(file: impl Read + Seek) -> io::Result<Settings> {
    let (mut fs, root) = Vfs::mount(file)?;
    let root = fs.directory(root)?;
    let mut folder = ToolFolder {
        groups: vec![],
        warnings: vec![],
    };
    let mut shortcuts = BTreeMap::new();
    // Bound aggregate work even if many directory records alias the same chain.
    let mut remaining = 16 * 1024 * 1024usize;
    for (dir, label) in [
        ("nrmtools", sumi_core::names::ver1_tools(0)),
        ("inktools", sumi_core::names::ver1_tools(1)),
        ("shptools", sumi_core::names::ver1_tools(2)),
        ("keycfg", String::new()),
    ] {
        let mut matches = root.iter().filter(|(n, _)| n == dir);
        let Some(&(_, entry)) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            return Err(invalid("SSD root directory has members with the same name"));
        }
        if dir == "keycfg" {
            let result = if entry.directory {
                Err(invalid("shortcut member is a directory"))
            } else {
                fs.contents(entry, MAX_MEMBER)
                    .and_then(|bytes| parse_shortcuts(&bytes))
            };
            match result {
                Ok(keys) => shortcuts = keys,
                Err(e) => folder.warnings.push(format!("/keycfg：{e}")),
            }
            continue;
        }
        let entries = match fs.directory(entry) {
            Ok(entries) => entries,
            Err(e) => {
                folder.warnings.push(format!("/{dir}：{e}"));
                continue;
            }
        };
        let mut tools = BTreeMap::new();
        for (name, member) in entries {
            let path = format!("/{dir}/{name}");
            if member.directory || member.size > MAX_MEMBER {
                folder
                    .warnings
                    .push(format!("{path}: invalid tool member type or length"));
                continue;
            }
            if member.size > remaining {
                folder.warnings.push(format!(
                    "{path}: over this import's 16 MiB tool data budget; skipped"
                ));
                continue;
            }
            remaining -= member.size;
            match fs
                .contents(member, MAX_MEMBER)
                .and_then(|bytes| parse_tool(&bytes))
            {
                Ok((slot, tool)) => match tools.entry(slot) {
                    std::collections::btree_map::Entry::Vacant(cell) => {
                        cell.insert(tool);
                    }
                    _ => folder.warnings.push(format!(
                        "{path}: slot {slot} used twice; the first tool is kept"
                    )),
                },
                Err(e) => folder.warnings.push(format!("{path}：{e}")),
            }
        }
        if !tools.is_empty() {
            folder.groups.push(ToolGroupEntry {
                name: format!("Ver.2 {label}"),
                tools: tools.into_iter().collect(),
            });
        }
    }
    Ok(Settings { folder, shortcuts })
}

fn member_text(bytes: &[u8]) -> io::Result<&str> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).map_err(|_| invalid("invalid SSD text encoding"))
}

fn parse_shortcuts(bytes: &[u8]) -> io::Result<BTreeMap<u16, String>> {
    let mut keys = BTreeMap::new();
    for line in member_text(bytes)?
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (slot, name) = line
            .split_once('=')
            .ok_or_else(|| invalid("shortcut record without '='"))?;
        let slot = slot.trim();
        let n = u32::from_str_radix(slot.trim_start_matches("0x"), 16)
            .map_err(|_| invalid("invalid shortcut slot"))?;
        let name = name.trim();
        if name.is_empty() || !name.is_ascii() || name.len() >= 64 {
            return Err(invalid("invalid shortcut command name"));
        }
        if n < 0x800 {
            keys.insert(n as u16, name.to_owned());
        }
    }
    Ok(keys)
}

// SAI 2 reads UTF-8 (U) and hex-encoded little-endian UTF-16 (W) properties.
// Narrow strings can be plain (S) or hex-encoded (A).
fn value(tag: &str, raw: &str) -> io::Result<String> {
    // F and D store IEEE bit patterns as decimal integers. SAI 2 truncates
    // floating-point values when reading integer tool properties.
    if tag == "F" || tag == "D" {
        let n = match tag {
            "F" => raw.trim().parse().ok().map(f32::from_bits).map(f64::from),
            _ => raw.trim().parse().ok().map(f64::from_bits),
        };
        return n
            .filter(|n| n.is_finite())
            .map(|n| (n as i64).to_string())
            .ok_or_else(|| invalid("invalid tool number encoding"));
    }
    if !matches!(tag, "A" | "W") {
        return Ok(raw.into());
    }
    if !raw.len().is_multiple_of(2) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("invalid hex encoding of a tool string"));
    }
    let bytes: Vec<_> = (0..raw.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&raw[i..i + 2], 16).unwrap())
        .collect();
    if tag == "A" {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        return std::str::from_utf8(&bytes[..end])
            .map(str::to_owned)
            .map_err(|_| invalid("invalid tool id encoding"));
    }
    let (pairs, tail) = bytes.as_chunks::<2>();
    if !tail.is_empty() {
        return Err(invalid("invalid tool wide-string length"));
    }
    let wide: Vec<_> = pairs.iter().map(|p| u16::from_le_bytes(*p)).collect();
    let end = wide.iter().position(|&w| w == 0).unwrap_or(wide.len());
    String::from_utf16(&wide[..end]).map_err(|_| invalid("invalid tool wide-string encoding"))
}

fn parse_tool(bytes: &[u8]) -> io::Result<(usize, SaiTool)> {
    use std::fmt::Write;
    let mut section = 0;
    let mut fields = BTreeMap::new();
    for (i, line) in member_text(bytes)?.lines().enumerate() {
        if i >= 16384 {
            return Err(invalid("too many tool lines"));
        }
        if line == "." {
            section += 1;
            if section == 2 {
                break;
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let (name, typed) = line
            .split_once('=')
            .ok_or_else(|| invalid("tool record without '='"))?;
        let (tag, raw) = typed
            .split_once(':')
            .ok_or_else(|| invalid("tool record without a type"))?;
        let name = name.trim();
        let tag = tag.trim();
        if name.is_empty() || tag.len() != 1 {
            return Err(invalid("invalid tool field"));
        }
        // Each section has its own descriptor table. In particular the second
        // section cannot change the tool type or its grid position.
        let header = matches!(
            name,
            "tidstr" | "name" | "addt" | "idx" | "vkc" | "tabflt" | "bzintf"
        );
        if header != (section == 0) || !matches!(tag, "S" | "U" | "A" | "W" | "I" | "F" | "D" | "R")
        {
            continue;
        }
        if header
            && !match name {
                "tidstr" => matches!(tag, "A" | "S"),
                "name" | "addt" => matches!(tag, "W" | "U"),
                _ => matches!(tag, "I" | "D" | "F"),
            }
        {
            continue;
        }
        let val = value(tag, raw)?;
        if val.contains(['\r', '\n', '\0']) {
            return Err(invalid("tool field contains a line break or NUL"));
        }
        fields.insert(name, val); // The last value wins when a property repeats.
    }
    if fields.get("tidstr").is_none_or(String::is_empty) || section == 0 {
        return Err(invalid("tool without id or parameter section"));
    }
    let slot = fields
        .get("idx")
        .map(String::as_str)
        .unwrap_or("0")
        .trim()
        .parse()
        .ok()
        .filter(|&n| n < 1000)
        .ok_or_else(|| invalid("tool slot outside 0 to 999"))?;
    let mut normalized = String::new();
    for (name, val) in fields {
        writeln!(normalized, "{name}=S:{val}").unwrap();
    }
    let mut tool =
        saitool::parse_tool(&normalized).ok_or_else(|| invalid("tool without tidstr"))?;
    match tool.tid.as_str() {
        "maskpen" => tool.tid = "selpen".into(),
        "maskers" => tool.tid = "selers".into(),
        "binpen" => tool.tid = "dotpen".into(),
        // Other preview tool types listed below keep their IDs.
        "marquee" | "lasso" | "wand" | "newshape" | "newtext" | "move" | "zoom" | "rotate"
        | "hand" | "syringe" | "pencil" | "airbrush" | "eraser" | "brush" | "water" | "marker"
        | "effpen" | "scatter" | "smudge" | "bucket" | "gradation" | "inkpen" | "inkers"
        | "inkcurv" | "inkline" | "inkchg" | "inkprs" | "pathplot" | "pathedit" | "shapepen"
        | "shapechg" | "shapecol" => {}
        id => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown legacy tool id {id}"),
            ));
        }
    }
    Ok((slot, tool))
}

#[cfg(test)]
mod tests;
