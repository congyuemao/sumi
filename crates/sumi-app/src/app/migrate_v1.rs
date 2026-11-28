//! Ver.1 toolnrm and toolink INI files are imported by
//! numeric tool ID, which determines how their settings are read.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::i18n::{tr, trf};
use sumi_core::saitool::{self, SaiBristle, SaiShape, SaiTexture, SaiTool};
use sumi_core::stabilizer::Level;
use sumi_core::texture::Kind;

/// Values actually present in this Windows user's Ver.1 profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LegacyInput {
    pub(super) spring_tool: Option<bool>,
    pub(super) spring_drag: Option<bool>,
    pub(super) min_pressure_percent: Option<u32>,
    pub(super) spring_min_ms: Option<u32>,
    pub(super) modifier_suppress_ms: Option<u32>,
    pub(super) move_distance: Option<u8>,
    pub(super) zoom_distance: Option<u8>,
    pub(super) layer_auto_select: Option<bool>,
    pub(super) pick_merged: Option<bool>,
    pub(super) stabilizer: Option<Level>,
}

/// A copied installation has no associated local registry profile. `installed`
/// is the verified result of the same Ver.1 discovery used by the directory picker.
pub(super) fn local_input(source: &Path, installed: Option<&Path>) -> LegacyInput {
    let Some(registered) = installed.and_then(|p| p.canonicalize().ok()) else {
        return LegacyInput::default();
    };
    if source.canonicalize().ok().as_ref() != Some(&registered) {
        return LegacyInput::default();
    }
    read_input(profile_dword)
}

// SAI 2 reads these input settings as unsigned 32-bit integers. Preview
// only explicit values that fit sumi's settings controls.
fn read_input(query: impl Fn(&str) -> Option<u32>) -> LegacyInput {
    let switch = |name| query(name).filter(|&v| v <= 1).map(|v| v == 1);
    let distance = |name| query(name).filter(|&px| px <= 50).map(|px| px as u8);
    LegacyInput {
        spring_tool: switch("EnableToolShift"),
        spring_drag: switch("ForceToolShift"),
        min_pressure_percent: query("MinPressure").filter(|&v| v <= 50),
        spring_min_ms: query("ToolShiftAcceptTime").filter(|&v| v <= 10_000),
        modifier_suppress_ms: query("MoveLayerBlockTime").filter(|&v| v <= 10_000),
        move_distance: distance("ToolDragCount"),
        zoom_distance: distance("ViewDragCount"),
        layer_auto_select: switch("LayerAutoSelect"),
        stabilizer: query("StrokeFilter")
            .and_then(saitool::smoothing_code_index)
            .and_then(|index| Level::all().get(index).copied()),
        pick_merged: match query("ColorPickerSource") {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        },
    }
}

#[cfg(windows)]
fn profile_dword(value: &str) -> Option<u32> {
    use std::ffi::c_void;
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
    let sub: Vec<_> = r"Software\SYSTEMAX Software Development\Sai"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<_> = value.encode_utf16().chain([0]).collect();
    let mut number = 0u32;
    let mut size = 4;
    // SAFETY: HKCU is a predefined handle, both strings are NUL-terminated,
    // and RRF_RT_REG_DWORD restricts the result to the supplied four-byte buffer.
    let status = unsafe {
        RegGetValueW(
            -2_147_483_647isize as *mut c_void,
            sub.as_ptr(),
            name.as_ptr(),
            0x10,
            std::ptr::null_mut(),
            (&raw mut number).cast(),
            &mut size,
        )
    };
    (status == 0 && size == 4).then_some(number)
}

#[cfg(not(windows))]
fn profile_dword(_: &str) -> Option<u32> {
    None
}

/// The native INI reader uses the Windows ANSI code page for unmarked files.
#[cfg(windows)]
fn decode_ansi(bytes: &[u8]) -> Result<String, String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            bytes: *const u8,
            byte_count: i32,
            wide: *mut u16,
            wide_count: i32,
        ) -> i32;
    }
    let n = i32::try_from(bytes.len()).map_err(|_| tr("工具 INI 过大"))?;
    let mut wide = vec![0; bytes.len()];
    // SAFETY: both buffers are valid for n elements and do not overlap.
    let written = unsafe { MultiByteToWideChar(0, 8, bytes.as_ptr(), n, wide.as_mut_ptr(), n) };
    if written == 0 {
        return Err(tr("无法按当前 Windows 代码页解码工具 INI").into());
    }
    String::from_utf16(&wide[..written as usize]).map_err(|_| tr("无效的工具 INI 编码").into())
}

#[cfg(not(windows))]
fn decode_ansi(_: &[u8]) -> Result<String, String> {
    Err(tr("此工具 INI 需要 Windows 本地代码页，请使用 UTF-8 或带 BOM 的 UTF-16LE 副本").into())
}

fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, String> {
    if let Some(body) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (pairs, trailing) = body.as_chunks::<2>();
        if !trailing.is_empty() {
            return Err(tr("UTF-16LE 工具 INI 长度无效").into());
        }
        let wide: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        String::from_utf16(&wide)
            .map(Cow::Owned)
            .map_err(|_| tr("无效的 UTF-16LE 工具 INI").into())
    } else {
        let body = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        match std::str::from_utf8(body) {
            Ok(s) => Ok(Cow::Borrowed(s)),
            Err(_) if body.len() == bytes.len() => decode_ansi(bytes).map(Cow::Owned),
            Err(_) => Err(tr("无效的 UTF-8 工具 INI").into()),
        }
    }
}

fn tool_params(text: &str) -> Result<BTreeMap<String, &str>, String> {
    let mut in_tool = false;
    let mut fields = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        if i == 16_384 || line.contains('\0') {
            return Err(tr("无效的工具 INI").into());
        }
        let line = line.trim();
        if line.starts_with('[') {
            if in_tool {
                break;
            }
            in_tool = line.eq_ignore_ascii_case("[ToolParam]");
        } else if in_tool
            && !line.starts_with(';')
            && let Some((k, v)) = line.split_once('=')
        {
            let v = v.trim();
            let unquoted = |quote| v.strip_prefix(quote).and_then(|s| s.strip_suffix(quote));
            fields
                .entry(k.trim().to_ascii_lowercase())
                .or_insert_with(|| unquoted('"').or_else(|| unquoted('\'')).unwrap_or(v));
        }
    }
    Ok(fields)
}

/// Read one selected Ver.1 tool, without opening paths from the source file.
pub(super) fn parse_tool(bytes: &[u8]) -> Result<SaiTool, String> {
    let text = decode(bytes)?;
    let fields = tool_params(&text)?;
    let value = |k: &str| fields.get(k).copied().unwrap_or_default();
    let number = |k: &str, default: u32| value(k).parse::<u32>().unwrap_or(default);
    let id = value("id")
        .parse::<u32>()
        .map_err(|_| tr("缺少有效的 [ToolParam] id"))?;
    // Only types which can become a sumi custom tool. Type 24 has no private
    // parameter reader in SAI: only its identity and display metadata migrate.
    let factory = match id {
        1..=5 => sumi_core::presets::builtin_preset(2, (id - 1) as usize),
        16..=18 => sumi_core::presets::builtin_preset(2, (id - 11) as usize),
        23 => sumi_core::presets::builtin_preset(2, 9),
        24 | 48 => None,
        _ => return Err(trf("未支持的 Ver.1 工具类型 {id}", &[("id", &id)])),
    };
    let defaults = match id {
        24 => "tidstr=bucket".into(),
        // Linework has no raster factory cell. Supply the Ver.1 compatibility
        // defaults before validating its settings, as in SAI 2.
        48 => "tidstr=inkpen\nxidstr=v1inkpen\nhardness=50\ndensamp=100\nv1dnprsf=1".into(),
        _ => factory
            .ok_or_else(|| tr("缺少对应 Ver.1 原厂工具"))?
            .sai_text(),
    };
    let mut data = format!("name=U:{}\ndesc=U:{}\n", value("name"), value("desc"));
    // Names, descriptions and material names are single INI values. Supply
    // explicit type prefixes so a colon in a name survives the SAI 2 parser.
    if let Some(key) = value("key")
        .bytes()
        .next()
        .filter(|key| key.is_ascii_uppercase() || key.is_ascii_digit())
    {
        writeln!(data, "vkc=I:{key}").unwrap();
    }
    if id != 24 {
        let size = number("brsize", 10).clamp(if id == 23 { 10 } else { 1 }, 50_000);
        let feel = number("prsfeel", 100).min(200);
        let scale = match number("brsizesc", 10) / 10 {
            0 if id == 23 => 1,
            n @ (0 | 1 | 5 | 10 | 50) => n,
            _ => 1,
        };
        for (key, n) in [
            ("tabflt", number("tabflt", 0)),
            ("tfmode", 2),
            ("bzintf", 1),
            ("curszscl", scale),
            ("cursize", size),
            ("minsize", number("szmin", 0).min(100)),
            ("szprsf", number("f_prs2sz", 0).min(1)),
            ("szsens", feel),
        ] {
            writeln!(data, "{key}=I:{n}").unwrap();
        }
        if id == 23 {
            // The Ver.1 binary tool's algorithm and eyedropper values are reversed.
            for (key, n) in [
                ("opacity", number("opacity", 255).min(255)),
                ("binmode", u32::from(number("algorithm", 0) != 1)),
                ("binsyrm", u32::from(number("syringe", 0) != 1)),
            ] {
                writeln!(data, "{key}=I:{n}").unwrap();
            }
        } else {
            // SAI 2 validates these brush settings after converting them from Ver.1.
            let wave = number("brwav", 0);
            for (key, n) in [
                ("wavno", if wave == 3 { 4 } else { wave.min(4) }),
                ("curdens", number("depth", 100).min(100)),
                ("mindens", number("dpmin", 0).min(100)),
                ("dnprsf", number("f_prs2dp", 0).min(1)),
                (
                    "dnsens",
                    150u32
                        .saturating_sub(number("dpmax", 100))
                        .saturating_mul(2)
                        .clamp(100, 200),
                ),
            ] {
                writeln!(data, "{key}=I:{n}").unwrap();
            }
            if matches!(id, 3..=5) {
                for (key, n) in [
                    ("blend", number("blend", 0).min(100)),
                    ("dilution", number("water", 0).min(100)),
                    ("persist", number("stretch", 0).min(100)),
                    ("blurthres", number("smooth", 0).min(100)),
                    ("blprsf", number("f_prs2bl", 0).min(1)),
                    ("blsens", feel),
                ] {
                    writeln!(data, "{key}=I:{n}").unwrap();
                }
            }
            // Validation clears material selections from linework brushes.
            if id != 48 {
                writeln!(
                    data,
                    "fomnam=U:{}\ntexnam=U:{}",
                    value("brfnam"),
                    value("texnam")
                )
                .unwrap();
                let strength = number("bfval", 0).min(100);
                writeln!(
                    data,
                    "blotval=I:{strength}\nbrslsiz=I:{strength}\ntexval=I:{}",
                    number("txval", 0).min(100)
                )
                .unwrap();
            }
        }
    }
    // The SAI 2 parser keeps the first value, so INI values (and its native
    // defaults for absent keys) take precedence over the factory subtype.
    data.push_str(&defaults);
    saitool::parse_tool(&data).ok_or_else(|| tr("工具参数无效").into())
}

/// Ver.1 records a material name without its category. Match names in the
/// migration plan without regard to case. As in SAI 2, bristles take
/// precedence when both collections contain the same name.
pub(super) fn bind_materials(tool: &mut SaiTool, lookup: impl Fn(Kind, &str) -> Option<String>) {
    let n = |k: &str| tool.values.get(k).and_then(|s| s.parse().ok()).unwrap_or(0);
    let strength = n("blotval");
    tool.shape = tool
        .values
        .get("fomnam")
        .filter(|s| !s.is_empty())
        .and_then(|name| {
            let (category, stem) = lookup(Kind::Bristle, name)
                .map(|s| (2, s))
                .or_else(|| lookup(Kind::Blot, name).map(|s| (1, s)))?;
            Some(SaiShape {
                category,
                name: stem,
                strength,
                scale: 100,
                bristle: (category == 2).then_some(SaiBristle {
                    min: 0,
                    size: strength,
                    random: 0,
                    direction: 1,
                    turn: true,
                }),
            })
        });
    tool.texture = tool
        .values
        .get("texnam")
        .filter(|s| !s.is_empty())
        .and_then(|name| lookup(Kind::BrushTexture, name))
        .map(|name| SaiTexture {
            name,
            layer_paper: false,
            strength: n("texval"),
            scale: 100,
            by_min_density: true,
        });
    if let Some(shape) = &tool.shape {
        tool.values
            .insert("fomcat".into(), shape.category.to_string());
        tool.values.insert("fomnam".into(), shape.name.clone());
    }
    if let Some(texture) = &tool.texture {
        tool.values.insert("texcat".into(), "2".into());
        tool.values.insert("texnam".into(), texture.name.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_only_explicit_valid_input_values_for_the_local_install() {
        let input = read_input(|name| match name {
            "EnableToolShift" => Some(0),
            "ForceToolShift" => Some(1),
            "MinPressure" => Some(40),
            "ToolShiftAcceptTime" => Some(10_001),
            "MoveLayerBlockTime" => Some(375),
            "ToolDragCount" => Some(0),
            "ViewDragCount" => Some(51),
            "LayerAutoSelect" => Some(1),
            "ColorPickerSource" => Some(2),
            "StrokeFilter" => Some(129),
            _ => panic!("unexpected profile value {name}"),
        });
        assert_eq!(
            input,
            LegacyInput {
                spring_tool: Some(false),
                spring_drag: Some(true),
                min_pressure_percent: Some(40),
                spring_min_ms: None,
                modifier_suppress_ms: Some(375),
                move_distance: Some(0),
                zoom_distance: None,
                layer_auto_select: Some(true),
                pick_merged: Some(false),
                stabilizer: Some(Level::S(1)),
            }
        );
        assert_eq!(read_input(|_| None), LegacyInput::default());
        assert_eq!(local_input(Path::new("."), None), LegacyInput::default());
        assert_eq!(
            local_input(Path::new("."), Some(Path::new(file!()))),
            LegacyInput::default()
        );
    }

    #[test]
    fn reads_the_old_type_table_and_only_the_tool_section() {
        let t = parse_tool(b"[Other]\nid=23\n[TOOLPARAM]\r\nId=4\nname=\"a:b\"\nkey=W\nBrSize=275\nDepth=62\nbrwav=3\nprsfeel=123\ndpmax=75\nf_prs2sz=1\nblend=27\nwater=38\nstretch=49\nsmooth=35\n[Other]\nBrSize=1").unwrap();
        assert_eq!(
            (&*t.tid, &*t.xid, &*t.name, t.key),
            ("water", "v1water", "a:b", Some(87))
        );
        let b = saitool::to_brush(&t).unwrap();
        assert_eq!(
            (b.size, b.density, b.hardness),
            (27.5, 0.62, sumi_core::brush::HARDNESS_STEPS[4])
        );
        assert!(b.size_by_pressure && b.ver1_density && b.details.curve_interpolation);
        assert_eq!(
            (b.blending, b.dilution, b.persistence, b.blur_pressure),
            (0.27, 0.38, 0.49, 0.35)
        );
        assert_eq!(
            (
                b.details.size_sensitivity,
                b.details.density_sensitivity,
                b.details.blend_sensitivity
            ),
            (123, 150, 123)
        );
        assert!(parse_tool(b"[ToolParam]\nid=9").is_err());
        assert!(parse_tool(b"[Other]\nid=1").is_err());
    }

    #[test]
    fn reads_utf16_dotpen_and_reverses_legacy_enums() {
        let text = "[ToolParam]\nname=像素\nid=23\nopacity=123\nalgorithm=1\nsyringe=0";
        let bytes: Vec<_> = std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let t = parse_tool(&bytes).unwrap();
        assert_eq!((&*t.name, &*t.values["binmode"]), ("像素", "0"));
        let b = saitool::to_brush(&t).unwrap();
        assert_eq!(b.details.pixel_opacity, 123);
        assert!(b.details.layer_argb);
        assert!(parse_tool(&[0xff, 0xfe, 1]).is_err());
    }

    #[test]
    fn binds_only_available_names_and_prefers_bristle() {
        let mut t = parse_tool(b"[ToolParam]\nid=3\nbrfnam=hair\nbfval=72\ntexnam=linen\ntxval=25")
            .unwrap();
        bind_materials(&mut t, |_, _| None);
        assert!(t.shape.is_none() && t.texture.is_none());
        bind_materials(&mut t, |kind, name| match (kind, name) {
            (Kind::Bristle | Kind::Blot, "hair") => Some("Hair".into()),
            (Kind::BrushTexture, "linen") => Some("Linen".into()),
            _ => None,
        });
        let b = saitool::to_brush(&t).unwrap();
        let form = b.shape.unwrap();
        assert_eq!(form.kind, sumi_core::brush::ShapeKind::Bristle);
        assert_eq!((&*form.name, form.bristle.hair_size), ("Hair", 0.72));
        let tex = b.texture.unwrap();
        assert_eq!((tex.name.as_deref(), tex.strength), (Some("Linen"), 0.25));
    }
}
