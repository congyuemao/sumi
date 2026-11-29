// Shared by the build scripts of sumi-app and sumi-mcp (`include!`d there).
//
// Writes a Windows resource file with the version information that the
// file's Properties → Details tab shows (product name, version, copyright)
// and links it into the crate's executables. Code signing requires the
// product name and version to be set. The resource is written directly, so
// the build needs neither the Windows SDK's resource compiler nor an extra
// crate.

/// Embeds version information into this package's executables.
/// `description` is the file description (shown e.g. in Task Manager),
/// `file_name` the executable's file name.
fn embed_version_info(description: &str, file_name: &str) {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../build/version_resource.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    // MSVC's linker takes a .res file as an input; other toolchains would
    // need a different route.
    if target_os != "windows" || target_env != "msvc" {
        return;
    }
    let part = |name: &str| -> u16 {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    let version = [
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH"),
        0,
    ];
    let version_text = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let strings = [
        ("FileDescription", description),
        ("FileVersion", &version_text),
        ("InternalName", file_name.trim_end_matches(".exe")),
        (
            "LegalCopyright",
            "Copyright (c) 2026 Congyue Mao. MIT License.",
        ),
        ("OriginalFilename", file_name),
        ("ProductName", "sumi"),
        ("ProductVersion", &version_text),
    ];
    let res = version_res(version, &strings);
    let out =
        std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("version.res");
    std::fs::write(&out, res).expect("write version.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// A .res file holding one RT_VERSION resource (ID 1, US English).
fn version_res(version: [u16; 4], strings: &[(&str, &str)]) -> Vec<u8> {
    let data = version_info(version, strings);
    let mut res = Vec::new();
    // A .res file starts with an empty entry that marks the format.
    res_entry(&mut res, 0, 0, &[]);
    res_entry(&mut res, 16, 1, &data); // RT_VERSION
    res
}

/// Appends one resource entry: header (numeric type and name), then data,
/// padded to four bytes.
fn res_entry(res: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    let u16le = |res: &mut Vec<u8>, v: u16| res.extend_from_slice(&v.to_le_bytes());
    let u32le = |res: &mut Vec<u8>, v: u32| res.extend_from_slice(&v.to_le_bytes());
    u32le(res, data.len() as u32); // DataSize
    u32le(res, 32); // HeaderSize
    u16le(res, 0xFFFF); // numeric type
    u16le(res, kind);
    u16le(res, 0xFFFF); // numeric name
    u16le(res, name);
    u32le(res, 0); // DataVersion
    // MemoryFlags (moveable, pure), LanguageId: no flags and language for
    // the empty marker entry.
    u16le(res, if kind == 0 { 0 } else { 0x0030 });
    u16le(res, if kind == 0 { 0 } else { 0x0409 });
    u32le(res, 0); // Version
    u32le(res, 0); // Characteristics
    res.extend_from_slice(data);
    pad4(res);
}

/// The VS_VERSIONINFO block.
fn version_info(version: [u16; 4], strings: &[(&str, &str)]) -> Vec<u8> {
    let ms = (u32::from(version[0]) << 16) | u32::from(version[1]);
    let ls = (u32::from(version[2]) << 16) | u32::from(version[3]);
    let mut fixed = Vec::new();
    for v in [
        0xFEEF_04BD, // signature
        0x0001_0000, // structure version
        ms,          // file version
        ls,
        ms, // product version
        ls,
        0x3F,        // flags mask
        0,           // flags
        0x0004_0004, // VOS_NT_WINDOWS32
        1,           // VFT_APP
        0,           // subtype
        0,           // date
        0,
    ] {
        fixed.extend_from_slice(&u32::to_le_bytes(v));
    }
    let table = strings
        .iter()
        .map(|(key, value)| {
            let text = utf16z(value);
            // Text values count their length in characters, null included.
            node(key, 1, (text.len() / 2) as u16, &text, &[])
        })
        .collect::<Vec<_>>();
    let string_table = node("040904b0", 1, 0, &[], &table); // US English, UTF-16
    let string_info = node("StringFileInfo", 1, 0, &[], &[string_table]);
    let translation = [0x09u8, 0x04, 0xB0, 0x04]; // 0x0409, 1200
    let var = node("Translation", 0, 4, &translation, &[]);
    let var_info = node("VarFileInfo", 1, 0, &[], &[var]);
    node("VS_VERSION_INFO", 0, 52, &fixed, &[string_info, var_info])
}

/// One version-information node: length, value length, type, key, value,
/// children, each part starting on a four-byte boundary.
fn node(key: &str, kind: u16, value_len: u16, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0, 0];
    b.extend_from_slice(&value_len.to_le_bytes());
    b.extend_from_slice(&kind.to_le_bytes());
    b.extend_from_slice(&utf16z(key));
    pad4(&mut b);
    b.extend_from_slice(value);
    for child in children {
        pad4(&mut b);
        b.extend_from_slice(child);
    }
    let len = b.len() as u16;
    b[..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn pad4(b: &mut Vec<u8>) {
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
}
