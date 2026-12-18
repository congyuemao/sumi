//! PNG export and import.

use std::path::Path;

use crate::document::Document;
use crate::error::Result;
use crate::selection::Mask;

/// Existing budget for decoders that materialize the whole image.
/// Independent of the dimensions supported by sparse documents.
pub const MAX_IMAGE_PIXELS: usize = 16_384 * 16_384;
pub const MAX_SETTINGS_BYTES: u64 = 16 * 1024 * 1024;

/// Bound both the initial file and growth during the read.
pub fn read_small_file(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let too_large = || std::io::Error::other("settings file exceeds 16 MiB");
    if file.metadata()?.len() > MAX_SETTINGS_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

fn image_pixels(w: usize, h: usize, max_bytes: usize) -> Result<usize> {
    w.checked_mul(h)
        .filter(|&n| n <= MAX_IMAGE_PIXELS && n <= max_bytes / 4)
        .ok_or_else(|| {
            crate::error::Error::Invalid(format!(
                "image exceeds the {MAX_IMAGE_PIXELS}-pixel or decoded-byte limit"
            ))
        })
}

/// Encode straight RGBA8 pixels as PNG bytes.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(rgba)?;
    }
    Ok(out)
}

/// Decode PNG bytes to straight RGBA8: (width, height, pixels). Gray,
/// gray+alpha, RGB, palette and 16-bit images are converted.
/// Decode a PNG or JPEG (told apart by their signatures) to straight
/// RGBA8: `(width, height, pixels)`.
pub fn decode_image(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    decode_image_with_limit(bytes, MAX_IMAGE_PIXELS * 4)
}

/// A caller restoring several images can share an RGBA byte budget.
pub fn decode_image_with_limit(bytes: &[u8], max_bytes: usize) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg_with_limit(bytes, max_bytes)
    } else {
        png_with_limit(bytes, max_bytes)
    }
}

/// Decode a JPEG to straight RGBA8.
pub fn decode_jpeg(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    jpeg_with_limit(bytes, MAX_IMAGE_PIXELS * 4)
}

fn jpeg_with_limit(bytes: &[u8], max_bytes: usize) -> Result<(u32, u32, Vec<u8>)> {
    use zune_core::bytestream::ZCursor;
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    let bad = |e: zune_jpeg::errors::DecodeErrors| {
        crate::error::Error::Invalid(format!("not a readable JPEG: {e:?}"))
    };
    let options = DecoderOptions::default()
        .set_max_width(MAX_IMAGE_PIXELS)
        .set_max_height(MAX_IMAGE_PIXELS)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    dec.decode_headers().map_err(bad)?;
    let (w, h) = dec
        .dimensions()
        .ok_or_else(|| crate::error::Error::Invalid("the JPEG has no size".into()))?;
    let n = image_pixels(w, h, max_bytes)?;
    let rgba = dec.decode().map_err(bad)?;
    if rgba.len() != n * 4 {
        return Err(crate::error::Error::Invalid(
            "the JPEG decoded to an unexpected size".into(),
        ));
    }
    Ok((w as u32, h as u32, rgba))
}

pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    png_with_limit(bytes, MAX_IMAGE_PIXELS * 4)
}

fn png_with_limit(bytes: &[u8], max_bytes: usize) -> Result<(u32, u32, Vec<u8>)> {
    let bad =
        |e: png::DecodingError| crate::error::Error::Invalid(format!("not a readable PNG: {e}"));
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_limits(png::Limits {
        bytes: MAX_IMAGE_PIXELS * 4,
    });
    // These metadata chunks are unused, and may themselves be compressed bombs.
    dec.set_ignore_text_chunk(true);
    dec.set_ignore_iccp_chunk(true);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let header = dec.read_header_info().map_err(bad)?;
    image_pixels(header.width as usize, header.height as usize, max_bytes)?;
    let mut reader = dec.read_info().map_err(bad)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| crate::error::Error::Invalid("the PNG is too large".into()))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(bad)?;
    let (w, h) = (info.width, info.height);
    let n = image_pixels(w as usize, h as usize, max_bytes)?;
    let src = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => src.to_vec(),
        png::ColorType::Rgb => src
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => src
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => src.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => {
            return Err(crate::error::Error::Invalid(
                "palette PNG was not expanded".into(),
            ));
        }
    };
    if rgba.len() != n * 4 {
        return Err(crate::error::Error::Invalid("unexpected PNG layout".into()));
    }
    Ok((w, h, rgba))
}

/// Flatten the document and write it as a PNG file.
pub fn write_png(doc: &Document, path: &Path) -> Result<()> {
    use std::fs::OpenOptions;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (tmp, file) = loop {
        let tmp = path.with_file_name(format!(
            ".sumi-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(tmp.file_name().unwrap()))
        {
            continue;
        }
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };
    let result = write_png_stream(doc, file).and_then(|()| Ok(std::fs::rename(&tmp, path)?));
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

fn write_png_stream(doc: &Document, file: std::fs::File) -> Result<()> {
    use std::io::{BufWriter, Write};
    let mut file = BufWriter::new(file);
    let mut enc = png::Encoder::new(&mut file, doc.width, doc.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    {
        let mut stream = writer.stream_writer()?;
        for (top, bottom) in render_bands(doc.width, doc.height) {
            stream.write_all(&doc.render_region_rgba8([0, top, doc.width, bottom]))?;
        }
        stream.finish()?;
    }
    writer.finish()?;
    file.flush()?;
    Ok(())
}

/// Scanline bands for exporting in pieces: one tile row each while that
/// takes at most 32 MiB of RGBA (canvases up to 32768 px wide). A band
/// composites every tile it touches in full, so a band shorter than a tile
/// row costs that row's compositing again; wider canvases get a power-of-two
/// fraction of a tile row, so every tile row is split evenly.
pub fn render_bands(width: u32, height: u32) -> impl DoubleEndedIterator<Item = (u32, u32)> {
    let fit = (8 * 1024 * 1024 / width.max(1)).max(1);
    let rows = if fit >= crate::TILE as u32 {
        crate::TILE as u32
    } else {
        1 << fit.ilog2()
    };
    (0..height)
        .step_by(rows as usize)
        .map(move |top| (top, (top + rows).min(height)))
}

/// Flatten and downscale (box filter) so the longer side is at most
/// `max_side`, returning PNG bytes and the preview size. Used to show the
/// canvas to an agent without sending a huge image.
pub fn preview_png(doc: &Document, max_side: u32) -> Result<(Vec<u8>, u32, u32)> {
    let (out, pw, ph) = preview_region(doc, [0, 0, doc.width, doc.height], max_side)?;
    Ok((encode_png(&out, pw, ph)?, pw, ph))
}

/// Visible composite tiles that can differ from the canvas paper in this crop.
pub fn content_keys_in_region(
    doc: &Document,
    [left, top, right, bottom]: [u32; 4],
) -> Vec<crate::tile::TileKey> {
    let (right, bottom) = (right.min(doc.width), bottom.min(doc.height));
    if left >= right || top >= bottom {
        return Vec::new();
    }
    doc.content_keys_in_region([left, top, right, bottom])
}

/// Box-filter a region directly into preview-sized bins. Empty tiles have
/// the paper color. Only the differences contributed by painted tiles need
/// to be accumulated (in alpha-weighted integer color, including edge bins).
pub fn preview_region(
    doc: &Document,
    region: [u32; 4],
    max_side: u32,
) -> Result<(Vec<u8>, u32, u32)> {
    preview_region_with_preview(doc, region, max_side, None)
}

/// As `preview_region`, compositing any pending pixel or mask edits.
pub fn preview_region_with_preview(
    doc: &Document,
    region: [u32; 4],
    max_side: u32,
    preview: Option<&crate::StrokePreview<'_>>,
) -> Result<(Vec<u8>, u32, u32)> {
    let part = preview_region_patch(doc, region, max_side, preview, region)?;
    Ok((part.rgba, part.width, part.height))
}

/// A rectangular update to the image produced by `preview_region_with_preview`.
pub struct PreviewPatch {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Upper-left pixel in the full preview image.
    pub origin: [usize; 2],
}

/// Recompute only the output bins affected by `damage` (canvas coordinates,
/// inside `region`). Keep the full view's sampling grid: independently
/// resizing a crop would round its edges differently at fractional zoom.
pub fn preview_region_patch(
    doc: &Document,
    region: [u32; 4],
    max_side: u32,
    preview: Option<&crate::StrokePreview<'_>>,
    damage: [u32; 4],
) -> Result<PreviewPatch> {
    let [left, top, right, bottom] = region;
    let [x0, y0, x1, y1] = damage;
    if x0 < left
        || y0 < top
        || x1 > right
        || y1 > bottom
        || x1 <= x0
        || y1 <= y0
        || right > doc.width
        || bottom > doc.height
    {
        return Err(crate::error::Error::Invalid(
            "invalid preview region".into(),
        ));
    }
    let (w, h) = (right - left, bottom - top);
    let scale = (f64::from(max_side.max(1)) / f64::from(w.max(h))).min(1.0);
    let pw = (f64::from(w) * scale).round().max(1.0) as u32;
    let ph = (f64::from(h) * scale).round().max(1.0) as u32;
    if u64::from(pw) * u64::from(ph) > 4096 * 4096 {
        return Err(crate::Notice::OutOfMemory(crate::notice::Memory::Preview).into());
    }
    let u = proportional_bin(x0 - left, pw, w);
    let v = proportional_bin(y0 - top, ph, h);
    let end_u = proportional_bin(x1 - left - 1, pw, w) + 1;
    let end_v = proportional_bin(y1 - top - 1, ph, h) + 1;
    let bins = BoxBins::Proportional([u, v, end_u, end_v]);
    let rgba = if (pw, ph) == (w, h) && preview.is_none() {
        doc.render_region_rgba8(damage)
    } else {
        box_preview(doc, region, (pw, ph), bins, preview, |_, _| {})
    };
    Ok(PreviewPatch {
        rgba,
        width: end_u - u,
        height: end_v - v,
        origin: [u as usize, v as usize],
    })
}

fn proportional_bin(x: u32, dest: u32, source: u32) -> u32 {
    ((u64::from(x + 1) * u64::from(dest) - 1) / u64::from(source)) as u32
}

/// Native SAI thumbnail. Each box spans 2^level source pixels per side,
/// with a partial box at the far edges. Composite onto white before rounding.
pub fn thumbnail_rgb(doc: &Document, level: u32) -> Result<(u32, u32, Vec<u8>)> {
    thumbnail_rgb_with_tiles(doc, level, |_, _| {})
}

/// Also expose the composited, cropped RGBA8 tiles to a file writer so it
/// can encode the full-size image without compositing the same layers twice.
pub fn thumbnail_rgb_with_tiles(
    doc: &Document,
    level: u32,
    on_batch: impl FnMut(&[crate::tile::TileKey], &[Vec<u8>]),
) -> Result<(u32, u32, Vec<u8>)> {
    let cell = 1u32
        .checked_shl(level)
        .ok_or_else(|| crate::error::Error::Invalid("invalid thumbnail level".into()))?;
    let (w, h) = (doc.width.div_ceil(cell), doc.height.div_ceil(cell));
    if u64::from(w) * u64::from(h) > 4096 * 4096 {
        return Err(crate::error::Error::Invalid(
            "thumbnail exceeds preview pixel limit".into(),
        ));
    }
    let rgb = box_preview(
        doc,
        [0, 0, doc.width, doc.height],
        (w, h),
        BoxBins::Thumbnail(cell),
        None,
        on_batch,
    );
    Ok((w, h, rgb))
}

#[derive(Clone, Copy)]
enum BoxBins {
    /// Half-open output rectangle on a full-view grid.
    Proportional([u32; 4]),
    Thumbnail(u32),
}

fn box_preview(
    doc: &Document,
    region: [u32; 4],
    size: (u32, u32),
    bins: BoxBins,
    preview: Option<&crate::StrokePreview<'_>>,
    on_batch: impl FnMut(&[crate::tile::TileKey], &[Vec<u8>]),
) -> Vec<u8> {
    let [left, top, right, bottom] = region;
    let (w, h) = (right - left, bottom - top);
    // Each component accumulates signed differences from the paper. The
    // greatest possible magnitude per pixel is 255 * 255. Most viewport
    // reductions therefore need only half the storage of the wide sums.
    let (dx, dy) = match bins {
        BoxBins::Proportional(_) => (w.div_ceil(size.0), h.div_ceil(size.1)),
        BoxBins::Thumbnail(cell) => (cell.min(w), cell.min(h)),
    };
    if u64::from(dx) * u64::from(dy) <= i32::MAX as u64 / (255 * 255) {
        accumulate_preview::<i32>(doc, region, size, bins, preview, on_batch)
    } else {
        accumulate_preview::<i64>(doc, region, size, bins, preview, on_batch)
    }
}

fn accumulate_preview<T: Copy + From<i32> + Into<i64> + std::ops::AddAssign>(
    doc: &Document,
    [left, top, right, bottom]: [u32; 4],
    (pw, ph): (u32, u32),
    bins: BoxBins,
    preview: Option<&crate::StrokePreview<'_>>,
    mut on_batch: impl FnMut(&[crate::tile::TileKey], &[Vec<u8>]),
) -> Vec<u8> {
    let (w, h) = (right - left, bottom - top);
    let paper = doc.paper_rgba8();
    let weighted = |p: [u8; 4]| {
        let [r, g, b, a] = p.map(i32::from);
        [r * a, g * a, b * a, a]
    };
    let base = weighted(paper);
    let direct = (pw, ph) == (w, h) && matches!(bins, BoxBins::Proportional(_));
    let [u, v, end_u, end_v] = match bins {
        BoxBins::Proportional(bounds) => bounds,
        BoxBins::Thumbnail(_) => [0, 0, pw, ph],
    };
    let edge = |i: u32, source: u32, dest: u32| match bins {
        BoxBins::Proportional(_) => u64::from(i) * u64::from(source) / u64::from(dest),
        BoxBins::Thumbnail(cell) => (u64::from(i) * u64::from(cell)).min(u64::from(source)),
    };
    // Include complete source boxes even where the damage divides a box.
    let (origin_x, origin_y) = (left, top);
    let left = origin_x + edge(u, w, pw) as u32;
    let top = origin_y + edge(v, h, ph) as u32;
    let right = origin_x + edge(end_u, w, pw) as u32;
    let bottom = origin_y + edge(end_v, h, ph) as u32;
    let pitch = (end_u - u) as usize;
    let count = pitch * (end_v - v) as usize;
    let mut out = if direct {
        paper.repeat(count)
    } else {
        Vec::new()
    };
    let mut sums = if direct {
        Vec::new()
    } else {
        vec![[T::from(0); 4]; count]
    };
    let tile = crate::TILE as u32;
    let bin = |x: u32, dest: u32, source: u32| match bins {
        BoxBins::Proportional(_) => proportional_bin(x, dest, source),
        BoxBins::Thumbnail(cell) => x / cell,
    };
    let mut keys = doc.content_keys_in_region([left, top, right, bottom]);
    if let Some(pending) = preview {
        let xs = (left / tile) as i32..right.div_ceil(tile) as i32;
        let ys = (top / tile) as i32..bottom.div_ceil(tile) as i32;
        keys.extend(pending.tiles.keys().copied().filter(|&(x, y)| {
            xs.contains(&x) && ys.contains(&y) && doc.tile_has_content((x, y), preview)
        }));
        keys.sort_unstable();
        keys.dedup();
    }
    // 64 tiles a batch on all cores (16 MiB of RGBA8); the sums are
    // integers, so the order does not change the result
    for (key, pixels) in keys.chunks(64).flat_map(|batch| {
        let tiles = doc.render_tiles_rgba8(batch, preview);
        on_batch(batch, &tiles);
        batch.iter().copied().zip(tiles)
    }) {
        let (stride, _) = doc.tile_extent(key);
        let (ox, oy) = (key.0 as u32 * tile, key.1 as u32 * tile);
        if direct {
            let x = left.max(ox);
            let bytes = (right.min(ox + tile) - x) as usize * 4;
            for y in top.max(oy)..bottom.min(oy + tile) {
                let dst = ((y - top) as usize * pitch + (x - left) as usize) * 4;
                let src = ((y - oy) as usize * stride + (x - ox) as usize) * 4;
                out[dst..dst + bytes].copy_from_slice(&pixels[src..src + bytes]);
            }
            continue;
        }
        let first = left.max(ox);
        let start = (first - ox) as usize;
        let cols: Vec<_> = (first..right.min(ox + tile))
            .map(|x| (bin(x - origin_x, pw, w) - u) as usize)
            .collect();
        for y in top.max(oy)..bottom.min(oy + tile) {
            let dst = (bin(y - origin_y, ph, h) - v) as usize * pitch;
            let row = &pixels.as_chunks::<4>().0[(y - oy) as usize * stride + start..];
            for (&px, &col) in row.iter().zip(&cols) {
                let p = weighted(px);
                let sum = &mut sums[dst + col];
                for c in 0..4 {
                    sum[c] += T::from(p[c] - base[c]);
                }
            }
        }
    }
    let span =
        |x: u32, source: u32, dest: u32| (edge(x + 1, source, dest) - edge(x, source, dest)) as i64;
    out.reserve(
        sums.len()
            * if matches!(bins, BoxBins::Thumbnail(_)) {
                3
            } else {
                4
            },
    );
    if direct {
        return out;
    }
    // The same horizontal footprints occur on every row.
    let widths: Vec<_> = (u..end_u).map(|x| span(x, w, pw)).collect();
    for (y, row) in (v..end_v).zip(sums.chunks_exact(pitch)) {
        let height = span(y, h, ph);
        for (&width, delta) in widths.iter().zip(row) {
            let n = width * height;
            let sum: [i64; 4] = std::array::from_fn(|c| i64::from(base[c]) * n + delta[c].into());
            let alpha = sum[3];
            if matches!(bins, BoxBins::Thumbnail(_)) {
                let denom = 255 * n;
                let white = 255 * (denom - alpha);
                out.extend(
                    sum[..3]
                        .iter()
                        .map(|v| ((v + white + denom / 2) / denom) as u8),
                );
            } else if alpha == 0 {
                out.extend([0; 4]);
            } else {
                out.extend(sum[..3].iter().map(|v| ((v + alpha / 2) / alpha) as u8));
                out.push(((alpha + n / 2) / n) as u8);
            }
        }
    }
    out
}

/// Box-filter straight RGBA8 pixels from `w`×`h` down to `pw`×`ph`
/// (each no larger than the source side), averaging in premultiplied space
/// so transparent pixels don't darken edges.
pub fn downscale_rgba(rgba: &[u8], w: u32, h: u32, pw: u32, ph: u32) -> Vec<u8> {
    let mut out = vec![0u8; (pw * ph * 4) as usize];
    for py in 0..ph {
        let y0 = (u64::from(py) * u64::from(h) / u64::from(ph)) as u32;
        let y1 = ((u64::from(py + 1) * u64::from(h) / u64::from(ph)) as u32).max(y0 + 1);
        for px in 0..pw {
            let x0 = (u64::from(px) * u64::from(w) / u64::from(pw)) as u32;
            let x1 = ((u64::from(px + 1) * u64::from(w) / u64::from(pw)) as u32).max(x0 + 1);
            let mut acc = [0f64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let o = ((y * w + x) * 4) as usize;
                    let a = f64::from(rgba[o + 3]) / 255.0;
                    for c in 0..3 {
                        acc[c] += f64::from(rgba[o + c]) * a;
                    }
                    acc[3] += a;
                }
            }
            let n = f64::from((y1 - y0) * (x1 - x0));
            let o = ((py * pw + px) * 4) as usize;
            if acc[3] > 0.0 {
                for c in 0..3 {
                    out[o + c] = (acc[c] / acc[3]).round().clamp(0.0, 255.0) as u8;
                }
            }
            out[o + 3] = (acc[3] / n * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// A grayscale picture of a selection mask over the `width`×`height`
/// canvas (white = selected, black = not, gray = partly), scaled down so the
/// longer side is at most `max_side`. Returns PNG bytes and the image size.
/// Each image pixel averages up to 4×4 samples of the mask, so no
/// canvas-sized buffer is needed even for huge canvases.
pub fn mask_preview_png(
    mask: &Mask,
    width: u32,
    height: u32,
    max_side: u32,
) -> Result<(Vec<u8>, u32, u32)> {
    mask_preview_png_with_polarity(mask, width, height, max_side, false)
}

/// Layer visibility masks store the amount hidden; invert only the samples.
pub fn mask_preview_png_with_polarity(
    mask: &Mask,
    width: u32,
    height: u32,
    max_side: u32,
    inverted: bool,
) -> Result<(Vec<u8>, u32, u32)> {
    let max_side = max_side.max(1);
    let scale = (f64::from(max_side) / f64::from(width.max(height))).min(1.0);
    let pw = ((f64::from(width) * scale).round() as u32).max(1);
    let ph = ((f64::from(height) * scale).round() as u32).max(1);
    if u64::from(pw) * u64::from(ph) > 4096 * 4096 {
        return Err(crate::Notice::OutOfMemory(crate::notice::Memory::Preview).into());
    }
    let mut out = vec![0u8; (pw * ph * 4) as usize];
    let span = |p: u32, n: u32, full: u32| {
        let a = u64::from(p) * u64::from(full) / u64::from(n);
        let b = (u64::from(p + 1) * u64::from(full) / u64::from(n)).max(a + 1);
        (a as i64, b as i64)
    };
    for py in 0..ph {
        let (y0, y1) = span(py, ph, height);
        let ny = (y1 - y0).min(4);
        for px in 0..pw {
            let (x0, x1) = span(px, pw, width);
            let nx = (x1 - x0).min(4);
            let mut sum = 0.0f64;
            for j in 0..ny {
                let y = y0 + (y1 - y0) * (2 * j + 1) / (2 * ny);
                for i in 0..nx {
                    let x = x0 + (x1 - x0) * (2 * i + 1) / (2 * nx);
                    let hidden = mask.get(x as i32, y as i32);
                    sum += f64::from(if inverted { 1.0 - hidden } else { hidden });
                }
            }
            let v = (sum / (nx * ny) as f64 * 255.0).round().clamp(0.0, 255.0) as u8;
            let o = ((py * pw + px) * 4) as usize;
            out[o..o + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    Ok((encode_png(&out, pw, ph)?, pw, ph))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        png::Encoder::new(&mut out, w, h).write_header().unwrap();
        out
    }

    #[test]
    fn image_headers_reject_pixel_bombs_before_decoding() {
        let err = decode_image(&png_header(16385, 16384)).unwrap_err();
        assert!(err.to_string().contains("268435456"), "{err}");
        // SOF and SOS, with no tables or image data: header validation must win.
        let jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0x40, 0, 0x40, 1, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1,
            1, 0, 0, 63, 0,
        ];
        let err = decode_image(&jpeg).unwrap_err();
        assert!(err.to_string().contains("268435456"), "{err}");
        assert_eq!(
            image_pixels(16384, 16384, usize::MAX).unwrap(),
            MAX_IMAGE_PIXELS
        );
        assert!(image_pixels(usize::MAX, 2, usize::MAX).is_err());
        assert!(
            !decode_image(&png_header(16384, 16384))
                .unwrap_err()
                .to_string()
                .contains("268435456")
        );
    }

    #[test]
    fn shared_image_budget_is_checked_from_the_header() {
        let header = png_header(32, 32);
        assert!(
            decode_image_with_limit(&header, 4095)
                .unwrap_err()
                .to_string()
                .contains("decoded-byte limit")
        );
        let png = encode_png(&[255; 16], 2, 2).unwrap();
        assert!(decode_image_with_limit(&png, 16).is_ok());
        assert!(decode_image_with_limit(&png, 15).is_err());
    }

    #[test]
    fn small_file_reader_rejects_oversized_file_without_changing_it() {
        let path = std::env::temp_dir().join(format!("sumi-small-file-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_SETTINGS_BYTES + 1).unwrap();
        drop(file);
        assert!(
            read_small_file(&path)
                .unwrap_err()
                .to_string()
                .contains("16 MiB")
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            MAX_SETTINGS_BYTES + 1
        );
        std::fs::write(&path, b"{}").unwrap();
        assert_eq!(read_small_file(&path).unwrap(), b"{}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn decode_image_tells_png_and_jpeg_apart() {
        let rgba: Vec<u8> = [10u8, 20, 30, 255].repeat(4 * 3);
        let png = encode_png(&rgba, 4, 3).unwrap();
        assert_eq!(decode_image(&png).unwrap(), (4, 3, rgba));
        // the JPEG signature goes to the JPEG decoder, which names itself
        let err = decode_image(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]).unwrap_err();
        assert!(err.to_string().contains("JPEG"), "{err}");
        assert!(
            decode_image(b"not a picture")
                .unwrap_err()
                .to_string()
                .contains("PNG")
        );
    }
    use crate::color::Color;

    #[test]
    fn png_has_signature_and_preview_shrinks() {
        let doc = Document::new(1000, 500, Some(Color::WHITE)).unwrap();
        let (bytes, w, h) = preview_png(&doc, 200).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        assert_eq!((w, h), (200, 100));
        let (_, w, h) = preview_png(&doc, 4000).unwrap();
        assert_eq!((w, h), (1000, 500));
    }

    #[test]
    fn preview_patches_keep_full_grid_edges_for_pending_pixels() {
        let mut doc = Document::new(783, 529, None).unwrap();
        for k in [(0, 0), (1, 0), (1, 1), (3, 2)] {
            doc.layers[0]
                .tiles
                .insert(k, crate::tile::Tile::filled([0.25, 0., 0., 0.5]));
        }
        let tiles = [((2, 1), crate::tile::Tile::filled([0., 0.5, 0., 0.5]))].into();
        let pending = crate::StrokePreview {
            layer: doc.layers[0].id,
            tiles: &tiles,
            mask: &Default::default(),
        };
        let bounds = [7, 29, 780, 519];
        for side in [1, 7, 159, 258, 770, 999] {
            let (full, w, h) =
                preview_region_with_preview(&doc, bounds, side, Some(&pending)).unwrap();
            for damage in [
                [7, 29, 8, 30],
                [256, 200, 512, 512],
                [511, 255, 515, 257],
                [778, 516, 780, 519],
            ] {
                let part =
                    preview_region_patch(&doc, bounds, side, Some(&pending), damage).unwrap();
                let [x, y] = part.origin;
                assert!(
                    x + part.width as usize <= w as usize && y + part.height as usize <= h as usize
                );
                assert_eq!(part.rgba.len(), (part.width * part.height * 4) as usize);
                for (i, row) in part.rgba.chunks_exact(part.width as usize * 4).enumerate() {
                    let first = ((y + i) * w as usize + x) * 4;
                    assert_eq!(row, &full[first..first + row.len()]);
                }
            }
        }
        assert!(preview_region_patch(&doc, bounds, 80, None, [0, 0, 10, 10]).is_err());
        assert!(preview_region_patch(&doc, bounds, 80, None, [9, 31, 9, 31]).is_err());
    }

    #[test]
    fn preview_sums_match_wide_arithmetic_across_the_overflow_boundary() {
        let mut doc = Document::new(771, 769, Some(Color([255; 3]))).unwrap();
        let tile = crate::tile::Tile::filled([0., 0., 0., 1.]);
        for y in 0..3 {
            for x in 0..3 {
                doc.layers[0].tiles.insert((x, y), tile.clone());
            }
        }
        for side in [1, 4, 5, 127, 256] {
            let bounds = [3, 11, 770, 762];
            let (rgba, w, h) = preview_region(&doc, bounds, side).unwrap();
            assert_eq!(
                rgba,
                accumulate_preview::<i64>(
                    &doc,
                    bounds,
                    (w, h),
                    BoxBins::Proportional([0, 0, w, h]),
                    None,
                    |_, _| {}
                )
            );
        }
        for level in [0, 3, 7, 8, 12] {
            let (w, h, rgb) = thumbnail_rgb(&doc, level).unwrap();
            assert_eq!(
                rgb,
                accumulate_preview::<i64>(
                    &doc,
                    [0, 0, doc.width, doc.height],
                    (w, h),
                    BoxBins::Thumbnail(1 << level),
                    None,
                    |_, _| {}
                )
            );
        }
    }

    #[test]
    fn sparse_region_preview_preserves_box_filter_and_alpha() {
        for bg in [None, Some(Color([21, 43, 65]))] {
            let mut doc = Document::new(521, 279, bg).unwrap();
            for y in 233..269 {
                for x in 247..265 {
                    doc.layers[0].set_pixel(x, y, [0.5, 0.1, 0.0, 0.5]);
                }
            }
            let region = [241, 230, 314, 274];
            let crop = doc.render_region_rgba8(region);
            let (got, w, h) = preview_region(&doc, region, 11).unwrap();
            let want = downscale_rgba(&crop, 73, 44, w, h);
            assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1));
        }
    }

    #[test]
    fn previews_show_pending_only_tiles_at_full_and_reduced_scale() {
        let doc = Document::new(100_000, 100_000, None).unwrap();
        let mut layer = doc.layers[0].clone();
        layer.set_pixel(99_999, 99_999, [1., 0., 0., 1.]);
        let pending = crate::StrokePreview {
            layer: layer.id,
            tiles: &layer.tiles,
            mask: &Default::default(),
        };
        let crop = [99_998, 99_998, 100_000, 100_000];
        let (rgba, w, h) = preview_region_with_preview(&doc, crop, 2, Some(&pending)).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[12..], &[255, 0, 0, 255]);
        let (rgba, _, _) = preview_region_with_preview(&doc, crop, 1, Some(&pending)).unwrap();
        assert_eq!(rgba, [255, 0, 0, 64]);
        assert!(doc.layers[0].tiles.is_empty());
    }

    #[test]
    fn native_thumbnail_averages_partial_edge_boxes_over_white() {
        let mut doc = Document::new(513, 3, None).unwrap();
        doc.layers[0].set_pixel(512, 2, [0., 0., 0.5, 0.5]);
        doc.layers[0].set_pixel(0, 0, [0., 0., 0., 1.]);
        let (w, h, rgb) = thumbnail_rgb(&doc, 1).unwrap();
        assert_eq!((w, h), (257, 2));
        assert_eq!(&rgb[..3], &[191; 3]);
        assert_eq!(&rgb[rgb.len() - 3..], &[127, 127, 255]);
    }

    #[test]
    fn export_bands_never_split_a_tile_row_unevenly() {
        for (width, rows) in [
            (1, 256),
            (4000, 256),
            (32768, 256),
            (32769, 128),
            (100_000, 64),
        ] {
            let height = 1000;
            let bands: Vec<_> = render_bands(width, height).collect();
            assert_eq!(bands[0], (0, rows), "width {width}");
            assert_eq!(bands.last().unwrap().1, height);
            for w in bands.windows(2) {
                assert_eq!(w[0].1, w[1].0);
            }
            for (top, bottom) in bands {
                // within one tile row, at most 32 MiB of RGBA
                assert_eq!(top / 256, (bottom - 1) / 256, "width {width}");
                assert!(u64::from(bottom - top) * u64::from(width) * 4 <= 32 << 20);
            }
        }
    }

    #[test]
    fn png_stream_preserves_pixels_across_band_boundaries() {
        let mut doc = Document::new(17, 515, None).unwrap();
        for y in [0, 255, 256, 511, 512, 514] {
            doc.layers[0].set_pixel(16, y, [0.5, 0., 0., 0.5]);
        }
        let path = std::env::temp_dir().join(format!("sumi-png-bands-{}.png", std::process::id()));
        std::fs::write(&path, b"old").unwrap();
        write_png(&doc, &path).unwrap();
        let (w, h, pixels) = decode_png(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!((w, h), (17, 515));
        assert_eq!(pixels, doc.render_rgba8());
    }

    #[test]
    fn sparse_hundred_thousand_pixel_preview_and_mask_use_only_existing_tiles() {
        let mut doc = Document::new(100_000, 100_000, None).unwrap();
        doc.layers[0].set_pixel(99_999, 99_999, [1.0, 0.0, 0.0, 1.0]);
        let (_, w, h) = preview_png(&doc, 96).unwrap();
        assert_eq!((w, h), (96, 96));
        assert_eq!(doc.layers[0].tiles.len(), 1);
        let (p, _, _) = preview_region(&doc, [99_999, 99_999, 100_000, 100_000], 1).unwrap();
        assert_eq!(p, [255, 0, 0, 255]);
        let (png, _, _) =
            mask_preview_png_with_polarity(doc.selection(), doc.width, doc.height, 1, true)
                .unwrap();
        assert_eq!(decode_png(&png).unwrap().2, [255; 4]);
        assert!(doc.selection().tiles.is_empty());
    }

    #[test]
    fn mask_preview_is_white_where_selected() {
        let m = crate::selection::rect(0.0, 0.0, 500.0, 500.0);
        let (bytes, w, h) = mask_preview_png(&m, 1000, 500, 100).unwrap();
        assert_eq!((w, h), (100, 50));
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[0..4], &[255, 255, 255, 255]);
        let right = (10 * 100 + 90) * 4;
        assert_eq!(&buf[right..right + 4], &[0, 0, 0, 255]);
    }
}
