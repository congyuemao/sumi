use super::{ImageType, Kind, Texture};

impl Kind {
    /// The four SAI picker callers initialize the image mode to 1 (white on black).
    /// Bristle files encode black points on a white 63 by 63 grid.
    pub fn default_image_type(self) -> ImageType {
        if self == Self::Bristle {
            ImageType::BlackOnWhite
        } else {
            ImageType::WhiteOnBlack
        }
    }

    /// Modes that produce files the 2024 paint loaders can actually read.
    pub fn image_types(self) -> &'static [ImageType] {
        use ImageType::*;
        match self {
            Self::Bristle => &[BlackOnWhite],
            _ => &[BlackOnWhite, WhiteOnBlack, Alpha],
        }
    }

    /// The picker and picture mipmap loader limit each side to 1024 pixels.
    /// The bristle loader uses a fixed origin in a 63 by 63 grid.
    pub fn validate_asset_size(self, width: u32, height: u32) -> crate::Result<()> {
        if self == Self::Bristle {
            if (width, height) != (63, 63) {
                return Err(crate::Notice::keyed(
                    "鬃毛素材的尺寸必须为 63 × 63 像素",
                    "A bristle asset must be 63 × 63 pixels",
                    &[],
                )
                .into());
            }
        } else if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
            return Err(crate::Notice::keyed(
                "素材每边必须在 1 至 1024 像素之间，当前为 {width} × {height}",
                "An asset must be 1 to 1024 pixels on each side; this one is {width} × {height}",
                &[("width", &width), ("height", &height)],
            )
            .into());
        }
        Ok(())
    }
}

// Sumi uses GrazySAI's luminance weights and integer rounding. The SAI writer's
// exact conversion is unconfirmed. Adapted from paint-app/src/assets.rs at 0dece6f.
fn ink([r, g, b, a]: [u8; 4], mode: ImageType) -> u8 {
    let alpha = u32::from(a);
    let gray = (77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b) + 128) >> 8;
    match mode {
        ImageType::BlackOnWhite => (255 - (gray * alpha + 255 * (255 - alpha)) / 255) as u8,
        ImageType::WhiteOnBlack => (gray * alpha / 255) as u8,
        ImageType::Alpha => a,
        ImageType::Argb => unreachable!("ARGB has no indexed BMP representation"),
    }
}

/// Encode canonical black hair locations in a padded bottom-up 24-bit BMP.
/// Only exactly black BGR pixels count as hairs.
pub(super) fn bristle_bmp(points: &[u8]) -> crate::Result<Vec<u8>> {
    let hairs = points.iter().filter(|&&p| p == 0).count();
    if !(1..=63).contains(&hairs) {
        return Err(crate::Notice::keyed(
            "鬃毛素材需要 1 至 63 个完全不透明的黑色毛点，当前为 {hairs} 个",
            "A bristle asset needs 1 to 63 fully opaque black hair dots; it has {hairs}",
            &[("hairs", &hairs)],
        )
        .into());
    }
    let stride = (63 * 3usize).next_multiple_of(4);
    let mut bmp = vec![0; 54 + stride * 63];
    let size = bmp.len() as u32;
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&size.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&63u32.to_le_bytes());
    bmp[22..26].copy_from_slice(&63u32.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    bmp[34..38].copy_from_slice(&(size - 54).to_le_bytes());
    for (line, pixels) in bmp[54..]
        .chunks_exact_mut(stride)
        .zip(points.as_chunks::<63>().0.iter().rev())
    {
        for (bgr, &value) in line.as_chunks_mut::<3>().0.iter_mut().zip(pixels) {
            bgr.fill(value);
        }
    }
    Ok(bmp)
}

// Sumi follows GrazySAI (paint-app/src/main.rs::layer_rgba, commit 0dece6f)
// for bounds and soft selection. The original SAI export crop is unconfirmed.
pub(super) fn layer_asset_bmp(
    doc: &crate::Document,
    id: crate::LayerId,
    kind: Kind,
    mode: ImageType,
) -> crate::Result<Vec<u8>> {
    if mode == ImageType::Argb {
        return Err(crate::Notice::keyed(
            "散布图案只支持 8 位覆盖率位图，不能使用 ARGB 图像",
            "Scatter patterns support only 8-bit coverage bitmaps. ARGB images cannot be used.",
            &[],
        )
        .into());
    }
    if !kind.image_types().contains(&mode) {
        return Err(crate::Notice::keyed(
            "鬃毛定义使用不透明的黑色毛点",
            "Bristle definitions use opaque black hair dots",
            &[],
        )
        .into());
    }
    let layer = doc.layer(id)?;
    if layer.is_folder() {
        return Err(crate::Notice::keyed(
            "请选择带有绘画内容的图层",
            "Choose a layer with painting on it",
            &[],
        )
        .into());
    }
    let selection = doc.selection_bounds();
    let canvas = (0, 0, doc.width as i32, doc.height as i32);
    let (x0, y0, x1, y1) = selection
        .or_else(|| {
            if kind == Kind::Bristle {
                Some(canvas)
            } else {
                crate::selection::content_bounds(&layer.tiles)
            }
        })
        .ok_or_else(|| {
            crate::Error::from(crate::Notice::keyed(
                "图层没有绘画内容",
                "The layer has no painting on it",
                &[],
            ))
        })?;
    let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(canvas.2), y1.min(canvas.3));
    if x1 <= x0 || y1 <= y0 {
        return Err(crate::Notice::keyed(
            "素材超出画布范围",
            "The asset lies outside the canvas",
            &[],
        )
        .into());
    }
    let (width, height) = ((x1 - x0) as u32, (y1 - y0) as u32);
    kind.validate_asset_size(width, height)?;
    let mut gray = Vec::with_capacity(width as usize * height as usize);
    let mut painted = false;
    for y in y0..y1 {
        for x in x0..x1 {
            let mut px = crate::selection::to_rgba8(layer.pixel(x, y));
            if selection.is_some() {
                px[3] = (f32::from(px[3]) * doc.selection().get(x, y)).round() as u8;
            }
            painted |= px[3] != 0;
            let value = match kind {
                Kind::Bristle => {
                    if px == [0, 0, 0, 255] {
                        0
                    } else {
                        255
                    }
                }
                Kind::BrushShape | Kind::Scatter => ink(px, mode),
                Kind::Paper | Kind::BrushTexture | Kind::Blot => 255 - ink(px, mode),
            };
            gray.push(value);
        }
    }
    if !painted {
        return Err(crate::Notice::keyed(
            "取样范围内没有绘画内容",
            "There is no painting in the sampled area",
            &[],
        )
        .into());
    }
    if kind == Kind::Bristle {
        return bristle_bmp(&gray);
    }
    Ok(Texture {
        width: width as usize,
        height: height as usize,
        gray,
    }
    .to_bmp())
}
