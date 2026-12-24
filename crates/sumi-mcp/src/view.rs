//! What `get_canvas` shows an agent when it asks for a zoomed region or a
//! coordinate grid: the flattened canvas cropped, scaled to fit, and
//! overlaid with labeled grid lines so positions can be read off the image
//! instead of guessed.

use sumi_core::io;

/// The picture an agent sees plus how its pixels map back to the canvas.
pub struct View {
    pub png: Vec<u8>,
    /// Image size in pixels.
    pub size: (u32, u32),
    /// Canvas area shown, [x0, y0, x1, y1] (x1/y1 exclusive).
    pub region: [u32; 4],
    /// Image pixels per canvas pixel along the longer side.
    pub scale: f64,
    /// The same, exactly, across and down. Both sides are rounded to whole
    /// image pixels, at least one, so on a narrow strip the two can be very
    /// different: only this pair maps image positions back to the canvas.
    pub scales: [f64; 2],
    /// Grid spacing actually drawn, in canvas pixels.
    pub grid: Option<u32>,
}

impl View {
    pub fn encode(mut self, pixels: &[u8]) -> Result<Self, String> {
        self.png = io::encode_png(pixels, self.size.0, self.size.1).map_err(|e| e.to_string())?;
        Ok(self)
    }
}

/// Image pixels per canvas pixel across and down (see [`View::scales`]).
pub fn axis_scales(image: (u32, u32), area: (u32, u32)) -> [f64; 2] {
    [
        f64::from(image.0) / f64::from(area.0),
        f64::from(image.1) / f64::from(area.1),
    ]
}

/// The scale of the longer side, the one least changed by rounding.
pub fn long_scale(image: (u32, u32), area: (u32, u32)) -> f64 {
    axis_scales(image, area)[usize::from(area.1 > area.0)]
}

/// Largest nearest-neighbour zoom applied to a small region.
const MAX_ZOOM: u32 = 8;
/// Grid lines closer than this on the image are spread out (step doubled).
const MIN_GRID_GAP: f64 = 40.0;

/// The area `region` asks for, clamped to the `cw`×`ch` canvas (the whole
/// canvas when `None`); an error when nothing is left.
pub fn clamp_region(cw: u32, ch: u32, region: Option<[u32; 4]>) -> Result<[u32; 4], String> {
    let [x0, y0, x1, y1] = match region {
        Some([x0, y0, x1, y1]) => [x0.min(cw), y0.min(ch), x1.min(cw), y1.min(ch)],
        None => [0, 0, cw, ch],
    };
    if x1 <= x0 || y1 <= y0 {
        return Err(format!(
            "region must be [x0, y0, x1, y1] with x0 < x1 and y0 < y1 inside the {cw}x{ch} canvas"
        ));
    }
    Ok([x0, y0, x1, y1])
}

#[cfg(test)]
/// Crop `region` out of the `cw`×`ch` straight-RGBA canvas, fit it into
/// `max_side` (box filter when shrinking, whole-number nearest zoom when the
/// region is small) and draw a grid every `grid` canvas pixels.
pub fn render(
    canvas: &[u8],
    cw: u32,
    ch: u32,
    region: Option<[u32; 4]>,
    max_side: u32,
    grid: Option<u32>,
) -> Result<View, String> {
    let [x0, y0, x1, y1] = clamp_region(cw, ch, region)?;
    let (rw, rh) = (x1 - x0, y1 - y0);
    let mut crop = Vec::with_capacity((rw * rh * 4) as usize);
    for y in y0..y1 {
        let o = ((y * cw + x0) * 4) as usize;
        crop.extend_from_slice(&canvas[o..o + (rw * 4) as usize]);
    }
    render_crop(&crop, [x0, y0, x1, y1], max_side, grid)
}

/// [`render`] of an already cropped area: `crop` is straight RGBA of the
/// canvas area `region` (which must not be empty).
#[cfg(test)]
pub fn render_crop(
    crop: &[u8],
    region: [u32; 4],
    max_side: u32,
    grid: Option<u32>,
) -> Result<View, String> {
    let (img, v) = render_image(crop, region, max_side, grid);
    v.encode(&img)
}

/// [`render_crop`] without the PNG step: the RGBA image and its [`View`]
/// (with an empty `png`), for pictures composed of several views.
pub fn render_image(
    crop: &[u8],
    [x0, y0, x1, y1]: [u32; 4],
    max_side: u32,
    grid: Option<u32>,
) -> (Vec<u8>, View) {
    let (rw, rh) = (x1 - x0, y1 - y0);
    let fit = f64::from(max_side.max(1)) / f64::from(rw.max(rh));
    let (img, pw, ph) = if fit < 1.0 {
        let pw = ((f64::from(rw) * fit).round() as u32).max(1);
        let ph = ((f64::from(rh) * fit).round() as u32).max(1);
        (io::downscale_rgba(crop, rw, rh, pw, ph), pw, ph)
    } else {
        let k = (fit.floor() as u32).clamp(1, MAX_ZOOM);
        (zoom(crop, rw, rh, k), rw * k, rh * k)
    };
    finish_image(img, pw, ph, [x0, y0, x1, y1], grid)
}

pub fn document_image(
    doc: &sumi_core::Document,
    region: [u32; 4],
    max_side: u32,
    grid: Option<u32>,
) -> Result<(Vec<u8>, View), String> {
    let (pixels, pw, ph) = io::preview_region(doc, region, max_side).map_err(|e| e.to_string())?;
    if (pw, ph) == (region[2] - region[0], region[3] - region[1]) {
        Ok(render_image(&pixels, region, max_side, grid))
    } else {
        Ok(finish_image(pixels, pw, ph, region, grid))
    }
}

fn finish_image(
    mut img: Vec<u8>,
    pw: u32,
    ph: u32,
    [x0, y0, x1, y1]: [u32; 4],
    grid: Option<u32>,
) -> (Vec<u8>, View) {
    let scales = axis_scales((pw, ph), (x1 - x0, y1 - y0));

    let grid = grid.map(|step| {
        let mut step = step.max(1);
        while f64::from(step) * scales[0].min(scales[1]) < MIN_GRID_GAP {
            step *= 2;
        }
        draw_grid(&mut img, pw, ph, [x0, y0], scales, step);
        step
    });

    let view = View {
        png: Vec::new(),
        size: (pw, ph),
        region: [x0, y0, x1, y1],
        scale: long_scale((pw, ph), (x1 - x0, y1 - y0)),
        scales,
        grid,
    };
    (img, view)
}

fn zoom(src: &[u8], w: u32, h: u32, k: u32) -> Vec<u8> {
    if k == 1 {
        return src.to_vec();
    }
    let (pw, ph) = (w * k, h * k);
    let mut out = vec![0u8; (pw * ph * 4) as usize];
    for py in 0..ph {
        for px in 0..pw {
            let s = (((py / k) * w + px / k) * 4) as usize;
            let d = ((py * pw + px) * 4) as usize;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    out
}

const LINE: [u8; 3] = [230, 0, 200];
const LABEL_BG: [u8; 3] = [255, 255, 255];
const LABEL_FG: [u8; 3] = [20, 20, 20];

/// Blend `rgb` over pixel (x, y) with coverage `a` (result is opaque enough
/// to read on a transparent canvas too).
fn blend(img: &mut [u8], w: u32, x: u32, y: u32, rgb: [u8; 3], a: f32) {
    let o = ((y * w + x) * 4) as usize;
    let da = f32::from(img[o + 3]) / 255.0;
    let out_a = a + da * (1.0 - a);
    for c in 0..3 {
        let v = (f32::from(rgb[c]) * a + f32::from(img[o + c]) * da * (1.0 - a)) / out_a.max(1e-6);
        img[o + c] = v.round().clamp(0.0, 255.0) as u8;
    }
    img[o + 3] = (out_a * 255.0).round() as u8;
}

fn draw_grid(img: &mut [u8], w: u32, h: u32, origin: [u32; 2], [sx, sy]: [f64; 2], step: u32) {
    let to_img = |canvas: u32, o: u32, scale: f64| (f64::from(canvas - o) * scale).round() as u32;
    let first = |o: u32| o.div_ceil(step) * step;
    let end_x = origin[0] + (f64::from(w) / sx).ceil() as u32;
    let end_y = origin[1] + (f64::from(h) / sy).ceil() as u32;

    let xs: Vec<u32> = (first(origin[0])..end_x).step_by(step as usize).collect();
    let ys: Vec<u32> = (first(origin[1])..end_y).step_by(step as usize).collect();
    for &gx in &xs {
        let ix = to_img(gx, origin[0], sx);
        if ix < w {
            for y in 0..h {
                blend(img, w, ix, y, LINE, 0.55);
            }
        }
    }
    for &gy in &ys {
        let iy = to_img(gy, origin[1], sy);
        if iy < h {
            for x in 0..w {
                blend(img, w, x, iy, LINE, 0.55);
            }
        }
    }
    // Labels: x values along the top edge, y values down the left edge.
    for &gx in &xs {
        let ix = to_img(gx, origin[0], sx);
        label(img, w, h, ix + 2, 1, gx);
    }
    for &gy in &ys {
        let iy = to_img(gy, origin[1], sy);
        if iy > 12 {
            label(img, w, h, 1, iy + 2, gy);
        }
    }
}

/// 3×5 digit glyphs, one row per 3 bits (top row first).
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];
/// Glyph pixel size on the image.
const PX: u32 = 2;

fn label(img: &mut [u8], w: u32, h: u32, x: u32, y: u32, value: u32) {
    let text = value.to_string();
    let n = text.len() as u32;
    let (bw, bh) = (n * 4 * PX + PX, 7 * PX);
    if x + bw > w || y + bh > h {
        return;
    }
    for yy in y..y + bh {
        for xx in x..x + bw {
            blend(img, w, xx, yy, LABEL_BG, 0.85);
        }
    }
    for (i, ch) in text.bytes().enumerate() {
        let glyph = DIGITS[usize::from(ch - b'0')];
        let gx = x + PX + i as u32 * 4 * PX;
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3u32 {
                if bits & (0b100 >> col) != 0 {
                    for dy in 0..PX {
                        for dx in 0..PX {
                            blend(
                                img,
                                w,
                                gx + col * PX + dx,
                                y + PX + row as u32 * PX + dy,
                                LABEL_FG,
                                1.0,
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(w: u32, h: u32) -> Vec<u8> {
        vec![255; (w * h * 4) as usize]
    }

    #[test]
    fn small_region_is_zoomed_by_whole_steps() {
        let v = render(
            &white(100, 100),
            100,
            100,
            Some([10, 20, 60, 45]),
            400,
            None,
        )
        .unwrap();
        assert_eq!(v.region, [10, 20, 60, 45]);
        assert_eq!(v.size, (400, 200));
        assert_eq!(v.scale, 8.0);
    }

    #[test]
    fn zoom_requires_both_dimensions_to_fit_the_limit() {
        for (max, size, scale) in [(840, (420, 440), 1.0), (900, (840, 880), 2.0)] {
            let v = render(&white(420, 440), 420, 440, None, max, None).unwrap();
            assert_eq!(v.size, size);
            assert_eq!(v.scale, scale);
        }
    }

    #[test]
    fn region_is_clamped_and_empty_regions_refused() {
        let v = render(
            &white(100, 80),
            100,
            80,
            Some([50, 40, 500, 500]),
            1000,
            None,
        )
        .unwrap();
        assert_eq!(v.region, [50, 40, 100, 80]);
        assert!(render(&white(10, 10), 10, 10, Some([5, 5, 5, 9]), 100, None).is_err());
    }

    #[test]
    fn dense_grids_are_spread_out() {
        let v = render(&white(1000, 1000), 1000, 1000, None, 500, Some(10)).unwrap();
        // 10 px at scale 0.5 is 5 image px; doubled until at least 40 (labels fit).
        assert_eq!(v.grid, Some(80));
    }
}
