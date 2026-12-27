//! Portions ported from GrazySAI (`crates/paint-core/src/paper.rs`, `crates/paint-app/src/assets.rs`,
//! `crates/paint-app/src/main.rs`; commit 0dece6f, MIT License, Copyright (c) 2026 grazyping).
//! See THIRD-PARTY-NOTICES.md.

mod assets;
mod bitmap;
pub mod builtin;
mod effects;
mod groups;
mod layer_bmp;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

pub use assets::{
    bristle, create_from_layer, generation, names, own_root, path, refresh, roots, set_roots,
    texture, use_builtin, write_root,
};
pub use bitmap::{hairs_from_bmp, sample};
pub use effects::{apply, apply_q14, apply_q14_fx, fx_of, fx_tag};
pub(crate) use effects::{dense_q14_fx, mult_q14, toward_q14, ver1_q14};
pub use groups::{
    AssetGroup, create_group, groups, groups_with_warnings, move_to_group, remove_group_membership,
};

/// Grayscale texture; requires nonzero dimensions and width * height samples.
#[derive(Clone)]
pub struct Texture {
    pub width: usize,
    pub height: usize,
    pub gray: Vec<u8>,
}

impl std::fmt::Debug for Texture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Texture({}×{})", self.width, self.height)
    }
}

fn le16(b: &[u8], o: usize) -> Option<u32> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as u32)
}

fn le32(b: &[u8], o: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// Asset categories use separate namespaces even when names coincide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Paper,
    BrushTexture,
    Blot,
    Bristle,
    BrushShape,
    Scatter,
}
impl Kind {
    /// Prefer SAI 2 settings folders, then the install init layout.
    pub fn folders(self) -> &'static [&'static str] {
        match self {
            Self::Paper => &["papertex"],
            Self::BrushTexture => &["brushtex"],
            Self::Blot => &["brushfom/blotmap", "blotmap"],
            Self::Bristle => &["brushfom/bristle", "bristle"],
            Self::BrushShape => &["brushfom/brshape", "brshape"],
            Self::Scatter => &["scatter"],
        }
    }
}

/// How the SAI 2 asset dialog interprets the source image.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ImageType {
    BlackOnWhite,
    WhiteOnBlack,
    Alpha,
    Argb,
}

type Hairs = Arc<Vec<(f32, f32)>>;
#[derive(Default)]
struct Assets {
    roots: Option<Vec<PathBuf>>,
    textures: HashMap<(Kind, String), Arc<Texture>>,
    bristles: HashMap<String, Hairs>,
}
fn assets() -> std::sync::MutexGuard<'static, Assets> {
    static ASSETS: OnceLock<Mutex<Assets>> = OnceLock::new();
    ASSETS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn asset_stem(name: &str) -> crate::Result<&str> {
    if name.len() > 255 {
        return Err(crate::Error::Invalid(
            "素材名超过 255 个 UTF-8 字节。".into(),
        ));
    }
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|&prefix| {
        device.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if name.trim().is_empty()
        || name.ends_with(['.', ' '])
        || name.encode_utf16().count() > 251
        || reserved
        || name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    {
        return Err(crate::Error::Invalid(
            "请输入有效的素材名称，名称不能包含路径或保留字符".into(),
        ));
    }
    Ok(name)
}

/// Tests that change the asset folders, or read assets while they could
/// change, run one at a time.
#[cfg(test)]
pub(crate) static ROOT_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
