//! Ported from GrazySAI (`crates/paint-formats/src/psd.rs`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//! Plain, straight-pixel PSD/PSB interchange without document or rendering dependencies.
//!
//! The eight "fill" blend modes go as Photoshop keys with `tsly` = 0 and
//! `iOpa`. Folders carry masks, locks go in `lspf`, and an opaque paper
//! becomes a bottom "背景" layer without an alpha channel.

mod read;
mod write;

pub(super) use read::{Channel, LayerEntry, LayerTable, SampleRow, layer_table};
pub use read::{decode, decode_composite};
pub(super) use read::{decode_for_document, decoded_budget};
pub use write::encode;
pub(super) use write::{PutRow, Row, encode_to, packbits};

#[cfg(test)]
use read::{
    BASE_DECODED_BYTES, DecodeBudget, legacy_name, read_channel, read_layers, samples, unpack,
    unpackbits,
};
#[cfg(test)]
use write::{block, put_len};

use sumi_core::{BlendMode, Locks};

#[derive(Clone, Debug, PartialEq)]
pub struct PsdImage {
    pub width: u32,
    pub height: u32,
    /// Bottom to top, so clipping refers to the preceding sibling.
    pub layers: Vec<PsdNode>,
    /// Straight RGBA8 supplied by the caller; the codec does not render layers.
    pub composite: Vec<u8>,
    /// Opaque paper color. Written as SAI does: a bottom "背景" layer with
    /// no alpha channel and an RGB-only composite; read back from such a
    /// full-canvas, single-color bottom layer (which is then left out of
    /// `layers`). `None`: transparent paper, RGBA composite.
    pub background: Option<[u8; 3]>,
    /// Print resolution in `.sai2` units (dots per centimetre × 65536),
    /// stored in the ResolutionInfo resource (0x03ED) as SAI does.
    pub resolution: Option<u32>,
    /// Native canvas unit (1 = inches) and resolution unit (1 = pixels/cm).
    pub display_units: [u8; 2],
}
#[derive(Clone, Debug, PartialEq)]
pub enum PsdNode {
    Layer(PsdLayer),
    Group(PsdGroup),
}
#[derive(Clone, Debug, PartialEq)]
pub struct PsdLayer {
    pub name: String,
    /// Canvas coordinates are retained even outside the canvas.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Straight RGBA8, including colors beneath zero alpha.
    pub rgba: Vec<u8>,
    pub opacity: u8,
    pub blend: BlendMode,
    pub visible: bool,
    pub clipping: bool,
    /// Written to the flags byte (transparency only) and `lspf` (all four).
    pub locks: Locks,
    pub mask: Option<PsdMask>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PsdMask {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Gray samples: 255 means visible.
    pub data: Vec<u8>,
    /// Visibility outside the rectangle (0 or 255).
    pub default: u8,
    pub enabled: bool,
    /// Mask flag bit 0 ("position relative to layer" in Adobe's spec). SAI
    /// stores the inverse of its third `lmsk` flag byte here and, like
    /// GrazySAI, never offsets the rectangle by it; neither does sumi.
    pub relative: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PsdGroup {
    pub name: String,
    pub opacity: u8,
    /// None means pass through, rather than isolated Normal blending.
    pub blend: Option<BlendMode>,
    pub visible: bool,
    pub open: bool,
    pub clipping: bool,
    pub locks: Locks,
    /// SAI writes folder masks on the folder's (`lsct` 1/2) record.
    pub mask: Option<PsdMask>,
    /// Bottom to top, as at the image root.
    pub children: Vec<PsdNode>,
}
#[derive(thiserror::Error, Debug)]
pub enum PsdError {
    #[error("PSD I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid PSD: {0}")]
    Format(String),
    #[error("Unsupported PSD: {0}")]
    Unsupported(String),
}
pub(super) type Res<T> = Result<T, PsdError>;
fn bad(message: &str) -> PsdError {
    PsdError::Format(message.into())
}
fn psd_key(mode: BlendMode) -> &'static [u8; 4] {
    use BlendMode::*;
    match mode {
        Normal => b"norm",
        Multiply => b"mul ",
        Screen => b"scrn",
        Overlay => b"over",
        Darken => b"dark",
        Lighten => b"lite",
        ColorDodge | Dodge => b"div ",
        ColorBurn | Burn => b"idiv",
        LinearDodge | Shine => b"lddg",
        LinearBurn | Shade => b"lbrn",
        HardLight => b"hLit",
        SoftLight => b"sLit",
        Difference | TsDifference => b"diff",
        Exclusion => b"smud",
        Subtract => b"fsub",
        Divide => b"fdiv",
        DarkerColor => b"dkCl",
        LighterColor => b"lgCl",
        VividLight | BurnDodge => b"vLit",
        LinearLight | ShadeShine => b"lLit",
        PinLight => b"pLit",
        HardMix | TsHardMix => b"hMix",
        Hue => b"hue ",
        Saturation => b"sat ",
        Color => b"colr",
        Luminosity => b"lum ",
    }
}

fn mode_of(key: &[u8]) -> BlendMode {
    use BlendMode::*;
    match key {
        b"mul " => Multiply,
        b"scrn" => Screen,
        b"over" => Overlay,
        b"dark" => Darken,
        b"lite" => Lighten,
        b"div " => ColorDodge,
        b"idiv" => ColorBurn,
        b"lddg" => LinearDodge,
        b"lbrn" => LinearBurn,
        b"hLit" => HardLight,
        b"sLit" => SoftLight,
        b"diff" => TsDifference,
        b"smud" => Exclusion,
        b"fsub" => Subtract,
        b"fdiv" => Divide,
        b"dkCl" => DarkerColor,
        b"lgCl" => LighterColor,
        b"vLit" => VividLight,
        b"lLit" => LinearLight,
        b"pLit" => PinLight,
        b"hMix" => TsHardMix,
        b"hue " => Hue,
        b"sat " => Saturation,
        b"colr" => Color,
        b"lum " => Luminosity,
        _ => Normal,
    }
}

/// For these eight modes SAI 2 writes
/// record opacity 255, the layer opacity in `iOpa`, and `tsly` = 0.
/// The key alone means the Photoshop mode, so plain `hMix` / `diff` are
/// SAI's [TS] Hard Mix / [TS] Difference.
const FILL_MODES: [BlendMode; 8] = [
    BlendMode::Shade,
    BlendMode::Shine,
    BlendMode::ShadeShine,
    BlendMode::Burn,
    BlendMode::Dodge,
    BlendMode::BurnDodge,
    BlendMode::HardMix,
    BlendMode::Difference,
];

/// When `tsly` = 0, SAI 2 takes the opacity for the modes with these keys
/// from `iOpa`, defaulting to 255. Fill-mode keys in this range select
/// their corresponding SAI fill modes.
const TSLY_KEYS: [&[u8; 4]; 14] = [
    b"idiv", b"lbrn", b"dkCl", b"lite", b"div ", b"lddg", b"lgCl", b"sLit", b"hLit", b"vLit",
    b"lLit", b"pLit", b"hMix", b"diff",
];

/// `lspf` bits: transparency, composite (pixels), position, all.
fn lspf_bits(l: Locks) -> u32 {
    u32::from(l.alpha)
        | u32::from(l.paint) << 1
        | u32::from(l.position) << 2
        | u32::from(l.all) << 31
}
pub(super) fn lspf_locks(v: u32) -> Locks {
    Locks {
        alpha: v & 1 != 0,
        paint: v & 2 != 0,
        position: v & 4 != 0,
        all: v & 0x8000_0000 != 0,
    }
}

const BIG_KEYS: [&[u8; 4]; 13] = [
    b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2",
    b"FEid", b"FXid", b"PxSD",
];

/// Subreaders bound every section independently, so a corrupt length cannot consume its neighbor.
struct Reader<'a> {
    d: &'a [u8],
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let s = self.d.get(..n).ok_or_else(|| bad("truncated section"))?;
        self.d = &self.d[n..];
        Ok(s)
    }
    fn array<const N: usize>(&mut self) -> Res<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| bad("invalid field"))
    }
    fn u8(&mut self) -> Res<u8> {
        Ok(self.array::<1>()?[0])
    }
    fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.array()?))
    }
    fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }
    fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.array()?))
    }
    fn len(&mut self, big: bool) -> Res<usize> {
        let n = if big {
            u64::from_be_bytes(self.array()?)
        } else {
            self.u32()? as u64
        };
        usize::try_from(n).map_err(|_| bad("section length overflow"))
    }
    fn section(&mut self, big: bool) -> Res<Reader<'a>> {
        let n = self.len(big)?;
        Ok(Reader { d: self.take(n)? })
    }
    fn rect(&mut self) -> Res<[i32; 4]> {
        Ok([self.i32()?, self.i32()?, self.i32()?, self.i32()?])
    }
}

fn area(w: usize, h: usize, channels: usize) -> Res<usize> {
    w.checked_mul(h)
        .and_then(|n| n.checked_mul(channels))
        .ok_or_else(|| bad("pixel size overflow"))
}

pub(super) fn dimensions(w: u32, h: u32, big: bool, canvas: bool) -> Res<()> {
    let limit = if big { 300_000 } else { 30_000 };
    if w > limit || h > limit || (canvas && (w == 0 || h == 0)) {
        return Err(bad("dimensions outside format limits"));
    }
    Ok(())
}
fn rect(left: i32, top: i32, w: u32, h: u32, big: bool) -> Res<[i32; 4]> {
    dimensions(w, h, big, false)?;
    Ok([
        top,
        left,
        top.checked_add(h as i32)
            .ok_or_else(|| bad("rectangle overflow"))?,
        left.checked_add(w as i32)
            .ok_or_else(|| bad("rectangle overflow"))?,
    ])
}
fn rect_size(r: [i32; 4], big: bool) -> Res<(usize, usize)> {
    let w =
        u32::try_from(i64::from(r[3]) - i64::from(r[1])).map_err(|_| bad("reversed rectangle"))?;
    let h =
        u32::try_from(i64::from(r[2]) - i64::from(r[0])).map_err(|_| bad("reversed rectangle"))?;
    dimensions(w, h, big, false)?;
    Ok((w as usize, h as usize))
}

pub(super) struct Record {
    pub(super) rect: [i32; 4],
    pub(super) channels: Vec<(i16, usize)>,
    pub(super) blend: Option<BlendMode>,
    pub(super) opacity: u8,
    pub(super) flags: u8,
    pub(super) clipping: bool,
    pub(super) name: String,
    pub(super) section: u32,
    /// `lspf` value; 0 writes no block (as SAI).
    pub(super) locks: u32,
    pub(super) mask: Option<([i32; 4], u8, u8)>,
}

/// A channel in canvas coordinates, with its index in postorder (folders
/// follow their children). The merged image has no layer index.
pub(super) struct Plane<'a> {
    pub rect: [i32; 4],
    pub layer: Option<usize>,
    pub id: i16,
    pub default: u8,
    data: &'a [u8],
}

#[cfg(test)]
mod tests;
