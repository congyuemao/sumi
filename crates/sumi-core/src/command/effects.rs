//! Pure pixel effects shared by dialog previews and undoable commands.

use std::collections::{HashMap, HashSet};

use super::{Command, Editor, Revert, check_locks};
use crate::document::Document;
use crate::error::{Error, Result};
use crate::layer::{Layer, LayerId};
use crate::selection::Mask;
use crate::tile::{Px, TILE, TILE_I32, Tile, TileKey, expand, keep_alpha, quantize};

/// Immutable source shared by consecutive dialog requests.
pub struct EffectSource {
    doc: Document,
    instance: u64,
    state: u64,
}

impl Editor {
    pub fn effect_source(&self, cmd: &Command) -> Result<EffectSource> {
        let layer = validate(cmd)?;
        check_locks(self.document(), cmd)?;
        self.document().raster(layer)?;
        Ok(EffectSource {
            doc: self.document().clone(),
            instance: self.instance(),
            state: self.state_id(),
        })
    }
}

/// Only the effect engine can construct a reusable command result.
pub struct PreparedEffect {
    instance: u64,
    state: u64,
    cmd: Command,
    tiles: HashMap<TileKey, Tile>,
}

impl EffectSource {
    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn is_current(&self, editor: &Editor) -> bool {
        self.instance == editor.instance() && self.state == editor.state_id()
    }

    pub fn compute(&self, cmd: Command) -> Result<PreparedEffect> {
        let tiles = preview_tiles(&self.doc, &cmd)?;
        Ok(PreparedEffect {
            instance: self.instance,
            state: self.state,
            cmd,
            tiles,
        })
    }
}

impl PreparedEffect {
    pub fn tiles(&self) -> &HashMap<TileKey, Tile> {
        &self.tiles
    }

    pub(super) fn matches(&self, editor: &Editor, cmd: &Command) -> bool {
        self.instance == editor.instance() && self.state == editor.state_id() && self.cmd == *cmd
    }

    pub(super) fn commit(self, doc: &mut Document) -> Result<Revert> {
        install(doc, &self.cmd, self.tiles)
    }
}

/// Return the complete replacement tile map of the command's target layer,
/// including unchanged tiles (shared copy-on-write), with empty changed tiles
/// omitted. This is not a delta. Neither the document nor undo history changes.
///
/// Supports `AdjustHueSaturation`, `AdjustBrightnessContrast`, `GaussianBlur`,
/// `LuminanceToOpacity`, `Outline` and `Gradient`; other commands return a validation error. Validation and
/// paint/alpha locks are identical to applying the command. Only canvas pixels
/// are changed, weighted by the selection. Off-canvas pixels are retained and
/// may contribute to blur; missing source pixels are transparent. A blur
/// averages only selected pixels unless `sample_outside` is set.
pub fn preview_tiles(doc: &Document, cmd: &Command) -> Result<HashMap<TileKey, Tile>> {
    let id = validate(cmd)?;
    check_locks(doc, cmd)?;
    let layer = doc.raster(id)?;
    if matches!(cmd, Command::Outline { .. })
        || (matches!(cmd, Command::Gradient { .. }) && doc.selection().is_empty())
    {
        super::ops::check_work_area(doc.width, doc.height)?;
    }
    let mut result = layer.tiles.clone();
    let blur = match cmd {
        Command::GaussianBlur { radius, .. } => Some(Blur::new(*radius)),
        _ => None,
    };
    // Weigh blur samples by the selection, so pixels outside it (a window
    // frame next to a selected sky) do not bleed into the result.
    let weights = match cmd {
        Command::GaussianBlur {
            sample_outside: false,
            ..
        } if !doc.selection().is_empty() => Some(doc.selection()),
        _ => None,
    };
    if let Command::GaussianBlur { radius, .. } = cmd
        && *radius > 40.0
    {
        return large_blur(doc, layer, weights, box_radii(*radius));
    }
    let canvas_w = doc.width as usize;
    let outline = match cmd {
        Command::Outline {
            width,
            position,
            canvas_border,
            color,
            ..
        } => Some((
            outline_band(
                layer,
                doc.width,
                doc.height,
                *width,
                *position,
                *canvas_border,
            ),
            color.to_f32(),
            *position,
        )),
        _ => None,
    };
    let mut keys = HashSet::new();
    let (cols, rows) = (
        (doc.width as i32 + TILE_I32 - 1) / TILE_I32,
        (doc.height as i32 + TILE_I32 - 1) / TILE_I32,
    );
    match cmd {
        Command::Gradient { .. } if !doc.selection().is_empty() => {
            keys.extend(doc.selection().tiles.keys().copied());
        }
        Command::Gradient { .. } | Command::Outline { .. } => {
            for y in 0..rows {
                for x in 0..cols {
                    keys.insert((x, y));
                }
            }
        }
        Command::GaussianBlur { .. } => {
            // The support is at most 120 px, so only adjacent tiles can change.
            for &(x, y) in layer.tiles.keys() {
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        keys.insert((x.saturating_add(dx), y.saturating_add(dy)));
                    }
                }
            }
        }
        _ => keys.extend(layer.tiles.keys().copied()),
    }
    let keys: Vec<TileKey> = keys
        .into_iter()
        .filter(|&(kx, ky)| (0..cols).contains(&kx) && (0..rows).contains(&ky))
        .collect();
    let canvas = (doc.width as i32, doc.height as i32);
    let changed = crate::document::par_tiles(&keys, |key @ (kx, ky), _buf| {
        let selection = doc.selection().limit_tile(key);
        if selection.is_some_and(|s| s.iter().all(|&v| v <= 0.0)) {
            return None;
        }
        let (x0, y0) = (kx * TILE_I32, ky * TILE_I32);
        let w = (canvas.0 - x0).min(TILE_I32) as usize;
        let h = (canvas.1 - y0).min(TILE_I32) as usize;
        let blurred = match &blur {
            Some(b) => b.tile(layer, weights, canvas, x0, y0, w, h),
            None => Vec::new(),
        };
        let mut tile = layer
            .tiles
            .get(&key)
            .cloned()
            .unwrap_or_else(Tile::transparent);
        let raw = tile.raw_mut();
        for y in 0..h {
            for x in 0..w {
                let i = y * TILE + x;
                let coverage = selection.map_or(1.0, |s| s[i]);
                if coverage <= 0.0 {
                    continue;
                }
                let old = expand(raw[i]);
                let mut new = match cmd {
                    Command::Outline { .. } => {
                        let Some((band, rgb, position)) = &outline else {
                            unreachable!("outline band computed above")
                        };
                        let cov = band[(y0 as usize + y) * canvas_w + x0 as usize + x];
                        let paint = [rgb[0] * cov, rgb[1] * cov, rgb[2] * cov, cov];
                        let changed: Px = if *position == crate::outline::Position::Outside {
                            // under the layer's paint
                            std::array::from_fn(|c| old[c] + paint[c] * (1.0 - old[3]))
                        } else {
                            std::array::from_fn(|c| paint[c] + old[c] * (1.0 - cov))
                        };
                        std::array::from_fn(|c| old[c] + (changed[c] - old[c]) * coverage)
                    }
                    Command::Gradient { .. } => {
                        let mut src = gradient(cmd, x0 + x as i32, y0 + y as i32);
                        let alpha = crate::selection::limit(src[3], coverage);
                        if src[3] > 0.0 {
                            let scale = alpha / src[3];
                            src = src.map(|c| c * scale);
                        }
                        std::array::from_fn(|c| src[c] + old[c] * (1.0 - alpha))
                    }
                    _ => {
                        let changed = if blurred.is_empty() {
                            adjust(cmd, old)
                        } else {
                            blurred[y * w + x]
                        };
                        std::array::from_fn(|c| old[c] + (changed[c] - old[c]) * coverage)
                    }
                };
                if layer.props.locks.alpha {
                    new = keep_alpha(old, new);
                }
                raw[i] = quantize(new);
            }
        }
        if layer.tiles.get(&key).is_some_and(|old| *old == tile) {
            return None;
        }
        Some((key, tile))
    });
    for (key, tile) in changed.into_iter().flatten() {
        if tile.is_empty() {
            result.remove(&key);
        } else {
            result.insert(key, tile);
        }
    }
    Ok(result)
}

pub(super) fn apply(doc: &mut Document, cmd: &Command) -> Result<Revert> {
    let next = preview_tiles(doc, cmd)?;
    install(doc, cmd, next)
}

fn install(doc: &mut Document, cmd: &Command, next: HashMap<TileKey, Tile>) -> Result<Revert> {
    let id = validate(cmd)?;
    let layer = doc.raster_mut(id)?;
    let keys: HashSet<_> = layer.tiles.keys().chain(next.keys()).copied().collect();
    let mut tiles = Vec::new();
    for key in keys {
        if layer.tiles.get(&key) != next.get(&key) {
            tiles.push((key, layer.tiles.get(&key).cloned()));
        }
    }
    layer.tiles = next;
    Ok(Revert::Tiles { layer: id, tiles })
}

/// The outline band's coverage over the canvas (row-major, canvas size).
fn outline_band(
    layer: &Layer,
    width: u32,
    height: u32,
    band: f32,
    position: crate::outline::Position,
    canvas_border: bool,
) -> Vec<f32> {
    let (w, h) = (width as usize, height as usize);
    let mut alpha = vec![0.0f32; w * h];
    for (&(kx, ky), tile) in &layer.tiles {
        let (x0, y0) = (kx * TILE_I32, ky * TILE_I32);
        if x0 < 0 || y0 < 0 || x0 >= width as i32 || y0 >= height as i32 {
            continue;
        }
        let raw = tile.raw();
        for ty in 0..TILE.min(h - y0 as usize) {
            for tx in 0..TILE.min(w - x0 as usize) {
                alpha[(y0 as usize + ty) * w + x0 as usize + tx] = expand(raw[ty * TILE + tx])[3];
            }
        }
    }
    crate::outline::outline_coverage(&alpha, w, h, band, position, canvas_border)
}

fn range(name: &str, value: f32, min: f32, max: f32) -> Result<()> {
    if value.is_finite() && (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "{name} must be in {min}..={max}, got {value}"
        )))
    }
}

fn validate(cmd: &Command) -> Result<LayerId> {
    match cmd {
        Command::AdjustHueSaturation {
            layer,
            hue,
            saturation,
            lightness,
            ..
        } => {
            range("hue", *hue, -180.0, 180.0)?;
            range("saturation", *saturation, -100.0, 100.0)?;
            range("lightness", *lightness, -100.0, 100.0)?;
            Ok(*layer)
        }
        Command::AdjustBrightnessContrast {
            layer,
            brightness,
            contrast,
            saturation,
        } => {
            range("brightness", *brightness, -100.0, 100.0)?;
            range("contrast", *contrast, -100.0, 100.0)?;
            range("saturation", *saturation, -100.0, 100.0)?;
            Ok(*layer)
        }
        Command::LuminanceToOpacity { layer } => Ok(*layer),
        Command::Outline { layer, width, .. } => {
            range("width", *width, 1.0, 100.0)?;
            Ok(*layer)
        }
        Command::GaussianBlur { layer, radius, .. } => {
            range("radius", *radius, 0.1, 1000.0)?;
            Ok(*layer)
        }
        Command::Gradient {
            layer,
            from,
            to,
            opacity,
            ..
        } => {
            range("opacity", *opacity, 0.0, 1.0)?;
            let dx = to[0] - from[0];
            let dy = to[1] - from[1];
            let length2 = dx * dx + dy * dy;
            if !from.iter().chain(to).all(|v| v.is_finite())
                || !length2.is_finite()
                || length2 <= 0.0
            {
                return Err(Error::Invalid("gradient endpoints must be finite, distinct and have a finite squared distance".into()));
            }
            Ok(*layer)
        }
        _ => Err(Error::Invalid(
            "preview_tiles supports only color adjustments, gaussian blur and gradient".into(),
        )),
    }
}

fn to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta <= 0.0 {
        return [0.0, 0.0, l];
    }
    let h = if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    [h * 60.0, delta / (1.0 - (2.0 * l - 1.0).abs()), l]
}

fn from_hsl([h, s, l]: [f32; 3]) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let rgb = match h as u32 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    rgb.map(|v| (v + l - c * 0.5).clamp(0.0, 1.0))
}

fn lightness(l: f32, amount: f32) -> f32 {
    if amount >= 0.0 {
        l + (1.0 - l) * amount / 100.0
    } else {
        l * (1.0 + amount / 100.0)
    }
}

fn adjust(cmd: &Command, p: Px) -> Px {
    if let Command::LuminanceToOpacity { .. } = cmd {
        // Luminance as in SAI 2: (9798 R + 19235 G + 3735 B) / 32768.
        // Subtract luminance from alpha, clamping at zero, and clear the color channels.
        let lum = (p[0] * 9798.0 + p[1] * 19235.0 + p[2] * 3735.0) / 32768.0;
        return [0.0, 0.0, 0.0, (p[3] - lum).max(0.0)];
    }
    if p[3] <= 0.0 {
        return p;
    }
    let rgb = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
    let [mut h, mut s, mut l] = to_hsl(rgb);
    let rgb = match *cmd {
        Command::AdjustHueSaturation {
            hue,
            saturation,
            lightness: amount,
            colorize,
            ..
        } => {
            if !colorize && hue == 0.0 && saturation == 0.0 && amount == 0.0 {
                return p;
            }
            h = if colorize { hue } else { h + hue };
            s = if colorize {
                (saturation + 100.0) / 200.0
            } else {
                (s * (1.0 + saturation / 100.0)).clamp(0.0, 1.0)
            };
            l = lightness(l, amount);
            from_hsl([h, s, l])
        }
        Command::AdjustBrightnessContrast {
            brightness,
            contrast,
            saturation,
            ..
        } => {
            if brightness == 0.0 && contrast == 0.0 && saturation == 0.0 {
                return p;
            }
            let rgb = if brightness == 0.0 {
                rgb
            } else {
                from_hsl([h, s, lightness(l, brightness)])
            };
            let rgb = rgb.map(|v| ((v - 0.5) * (1.0 + contrast / 100.0) + 0.5).clamp(0.0, 1.0));
            if saturation == 0.0 {
                rgb
            } else {
                let [h, s, l] = to_hsl(rgb);
                from_hsl([h, (s * (1.0 + saturation / 100.0)).clamp(0.0, 1.0), l])
            }
        }
        _ => unreachable!("validated adjustment"),
    };
    [rgb[0] * p[3], rgb[1] * p[3], rgb[2] * p[3], p[3]]
}

fn gradient(cmd: &Command, x: i32, y: i32) -> Px {
    let Command::Gradient {
        circular,
        from,
        to,
        start,
        end,
        reverse,
        s_curve,
        opacity,
        ..
    } = *cmd
    else {
        unreachable!("validated gradient")
    };
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let px = f64::from(x) + 0.5 - from[0];
    let py = f64::from(y) + 0.5 - from[1];
    let mut t = if circular {
        (px * px + py * py).sqrt() / dx.hypot(dy)
    } else {
        (px * dx + py * dy) / (dx * dx + dy * dy)
    }
    .clamp(0.0, 1.0) as f32;
    if reverse {
        t = 1.0 - t;
    }
    if s_curve {
        t = t * t * (3.0 - 2.0 * t);
    }
    let a = opacity * if end.is_some() { 1.0 } else { 1.0 - t };
    let start = start.to_f32();
    let end = end.map_or(start, |c| c.to_f32());
    let rgb: [f32; 3] = std::array::from_fn(|c| (start[c] * (1.0 - t) + end[c] * t) * a);
    [rgb[0], rgb[1], rgb[2], a]
}

/// A selection with its edge softened: the Gaussian blur (`radius` = standard
/// deviation) of how much each pixel is selected, tile by tile. Coordinates
/// past the canvas edge repeat the edge, so a selection that touches the
/// edge is not faded there; nothing outside the canvas gets selected.
pub(super) fn feather(sel: &Mask, radius: f32, canvas: (u32, u32)) -> Mask {
    let mut out = Mask::new();
    let blur = Blur::new(radius);
    let r = blur.support() as i32;
    let (cw, ch) = (canvas.0 as i32, canvas.1 as i32);
    let (nx, ny) = (
        canvas.0.div_ceil(TILE as u32) as i32,
        canvas.1.div_ceil(TILE as u32) as i32,
    );
    let halo = (r + TILE_I32 - 1) / TILE_I32;
    let mut affected = HashSet::new();
    for &(tx, ty) in sel.tiles.keys() {
        if !(0..nx).contains(&tx) || !(0..ny).contains(&ty) {
            continue;
        }
        for y in (ty - halo).max(0)..=(ty + halo).min(ny - 1) {
            for x in (tx - halo).max(0)..=(tx + halo).min(nx - 1) {
                affected.insert((x, y));
            }
        }
    }
    let side = TILE + 2 * r as usize;
    for (tx, ty) in affected {
        let (ox, oy) = (tx * TILE_I32, ty * TILE_I32);
        // the part of the canvas this tile's blur reads
        let (sx0, sy0) = ((ox - r).clamp(0, cw - 1), (oy - r).clamp(0, ch - 1));
        let sx1 = (ox + TILE_I32 + r - 1).clamp(0, cw - 1);
        let sy1 = (oy + TILE_I32 + r - 1).clamp(0, ch - 1);
        let (sw, sh) = ((sx1 - sx0 + 1) as usize, (sy1 - sy0 + 1) as usize);
        let part = sel.read_rect(sx0, sy0, sw, sh);
        if part.iter().all(|&v| v <= 0.0) {
            continue;
        }
        let mut src = Vec::with_capacity(side * side);
        for y in 0..side as i32 {
            let py = ((oy + y - r).clamp(sy0, sy1) - sy0) as usize;
            for x in 0..side as i32 {
                let px = ((ox + x - r).clamp(sx0, sx1) - sx0) as usize;
                src.push([part[py * sw + px].clamp(0.0, 1.0), 0.0, 0.0, 0.0]);
            }
        }
        let blurred = blur.run(src, side, side, TILE, TILE);
        let dst = out.tile_mut((tx, ty));
        for (i, p) in blurred.iter().enumerate() {
            let (x, y) = (ox + (i % TILE) as i32, oy + (i / TILE) as i32);
            // below one step of the stored precision counts as unselected
            if x < cw && y < ch && p[0] >= 1.0 / 32768.0 {
                dst[i] = p[0].min(1.0);
            }
        }
    }
    out.prune();
    out
}

/// A Gaussian blur of standard deviation `sigma`: the exact kernel for small
/// radii, three box blurs above (the same cost per pixel at any radius).
struct Blur {
    kernel: Vec<f32>,
    boxes: [usize; 3],
}

impl Blur {
    fn new(sigma: f32) -> Blur {
        if sigma <= 3.0 {
            Blur {
                kernel: gaussian_kernel(sigma),
                boxes: [0; 3],
            }
        } else {
            Blur {
                kernel: Vec::new(),
                boxes: box_radii(sigma),
            }
        }
    }

    /// How far the blur reaches.
    fn support(&self) -> usize {
        if self.kernel.is_empty() {
            self.boxes.iter().sum()
        } else {
            self.kernel.len() / 2
        }
    }

    /// The blurred `w x h` pixels at (`x0`, `y0`). The canvas edge is
    /// repeated outwards (as image editors do), so an opaque layer stays
    /// opaque at the border. With `weights`, each sample counts as much as
    /// it is selected and the sum is divided by the total weight (a
    /// normalized convolution): inside the selection nothing changes, at
    /// its edge only selected pixels are averaged.
    #[allow(clippy::too_many_arguments)]
    fn tile(
        &self,
        layer: &Layer,
        weights: Option<&Mask>,
        canvas: (i32, i32),
        x0: i32,
        y0: i32,
        w: usize,
        h: usize,
    ) -> Vec<Px> {
        let r = self.support();
        let (sw, sh) = (w + 2 * r, h + 2 * r);
        let mut src = Vec::with_capacity(sw * sh);
        let mut weight = Vec::with_capacity(if weights.is_some() { sw * sh } else { 0 });
        for y in 0..sh {
            let py = (y0 + y as i32 - r as i32).clamp(0, canvas.1 - 1);
            for x in 0..sw {
                let px = (x0 + x as i32 - r as i32).clamp(0, canvas.0 - 1);
                let p = layer.pixel(px, py);
                match weights {
                    Some(m) => {
                        let k = m.get(px, py).clamp(0.0, 1.0);
                        src.push(p.map(|c| c * k));
                        weight.push([k, 0.0, 0.0, 0.0]);
                    }
                    None => src.push(p),
                }
            }
        }
        let sum = self.run(src, sw, sh, w, h);
        if weights.is_none() {
            return sum;
        }
        let total = self.run(weight, sw, sh, w, h);
        sum.iter()
            .zip(&total)
            .map(|(p, t)| if t[0] > 1e-6 { p.map(|c| c / t[0]) } else { *p })
            .collect()
    }

    /// Blur a `sw x sh` source down to the `w x h` result.
    fn run(&self, src: Vec<Px>, sw: usize, sh: usize, w: usize, h: usize) -> Vec<Px> {
        if !self.kernel.is_empty() {
            let (horizontal, hw) = convolve_h(&src, sw, sh, &self.kernel);
            return convolve_v(&horizontal, hw, sh, &self.kernel);
        }
        let (mut buf, mut bw, mut bh) = (src, sw, sh);
        for &br in &self.boxes {
            (buf, bw) = box_h(&buf, bw, bh, br);
        }
        for &br in &self.boxes {
            (buf, bh) = box_v(&buf, bw, bh, br);
        }
        debug_assert_eq!((bw, bh), (w, h));
        buf
    }
}

/// Radii of three box blurs that together approximate a Gaussian of
/// `sigma` (Kovesi, Fast almost-Gaussian filtering).
fn box_radii(sigma: f32) -> [usize; 3] {
    let n = 3.0f32;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let wlf = wl as f32;
    let m = ((12.0 * sigma * sigma - n * wlf * wlf - 4.0 * n * wlf - 3.0 * n) / (-4.0 * wlf - 4.0))
        .round() as i32;
    std::array::from_fn(|i| {
        let size = if (i as i32) < m { wl } else { wu };
        (size as usize - 1) / 2
    })
}

/// Sumi's three-box approximation. Each axis extends the original edge
/// once, then consumes that halo over three passes, just like Blur::tile.
fn box_line<const N: usize>(line: &mut [[f32; N]], boxes: [usize; 3]) {
    let mut len = line.len();
    for r in boxes {
        let size = 2 * r + 1;
        let mut sum = [0.0f64; N];
        for pixel in &line[..size] {
            for c in 0..N {
                sum[c] += f64::from(pixel[c]);
            }
        }
        let inv = 1.0 / size as f64;
        len -= 2 * r;
        for i in 0..len {
            let mean = sum.map(|v| (v * inv) as f32);
            if i + 1 < len {
                for (c, s) in sum.iter_mut().enumerate() {
                    *s += f64::from(line[i + size][c]) - f64::from(line[i][c]);
                }
            }
            line[i] = mean;
        }
    }
}

/// Compute independent lines with one reusable halo per worker.
fn blur_lines<const N: usize>(
    count: usize,
    len: usize,
    boxes: [usize; 3],
    read: impl Fn(usize, &mut [[f32; N]]) + Sync,
) -> Vec<[f32; N]> {
    let halo: usize = boxes.iter().sum();
    let mut out = vec![[0.0; N]; len * count];
    let config = crate::parallelism::snapshot();
    let batch = count.div_ceil(config.workers().min(32));
    config.scope(|scope| {
        for (group, chunk) in out.chunks_mut(batch * len).enumerate() {
            let read = &read;
            scope.spawn(move || {
                let mut line = vec![[0.0; N]; len + 2 * halo];
                for (i, dst) in chunk.chunks_exact_mut(len).enumerate() {
                    read(group * batch + i, &mut line);
                    box_line(&mut line, boxes);
                    dst.copy_from_slice(&line[..len]);
                }
            });
        }
    });
    out
}

struct BlurRegion {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl BlurRegion {
    /// Horizontal results cover every input row needed by the vertical pass.
    /// Return columns contiguously so each worker owns its output slice.
    fn convolve<const N: usize>(
        &self,
        doc: &Document,
        boxes: [usize; 3],
        sample: impl Fn(i32, i32) -> [f32; N] + Sync,
    ) -> Vec<[f32; N]> {
        let halo = boxes.iter().sum::<usize>();
        let y0 = self.y.saturating_sub(halo);
        let y1 = (self.y + self.height + halo).min(doc.height as usize);
        let rows = blur_lines(y1 - y0, self.width, boxes, |y, line| {
            for (i, p) in line.iter_mut().enumerate() {
                let x = (self.x + i)
                    .saturating_sub(halo)
                    .min(doc.width as usize - 1);
                *p = sample(x as i32, (y + y0) as i32);
            }
        });
        blur_lines(self.width, self.height, boxes, |x, line| {
            for (i, p) in line.iter_mut().enumerate() {
                let y = (self.y + i).saturating_sub(halo).clamp(y0, y1 - 1);
                *p = rows[(y - y0) * self.width + x];
            }
        })
    }
}

fn large_blur(
    doc: &Document,
    layer: &Layer,
    weights: Option<&Mask>,
    boxes: [usize; 3],
) -> Result<HashMap<TileKey, Tile>> {
    let mut tiles = layer.tiles.clone();
    let cols = doc.width.div_ceil(TILE as u32) as i32;
    let rows = doc.height.div_ceil(TILE as u32) as i32;
    let mut lo = (cols, rows);
    let mut hi = (0, 0);
    for &(x, y) in layer.tiles.keys() {
        if (0..cols).contains(&x) && (0..rows).contains(&y) {
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x + 1), hi.1.max(y + 1));
        }
    }
    if lo.0 >= hi.0 {
        return Ok(tiles);
    }
    let reach = boxes.iter().sum::<usize>().div_ceil(TILE) as i32;
    lo = ((lo.0 - reach).max(0), (lo.1 - reach).max(0));
    hi = ((hi.0 + reach).min(cols), (hi.1 + reach).min(rows));
    let (x, y) = (lo.0 as usize * TILE, lo.1 as usize * TILE);
    let region = BlurRegion {
        x,
        y,
        width: (hi.0 as usize * TILE).min(doc.width as usize) - x,
        height: (hi.1 as usize * TILE).min(doc.height as usize) - y,
    };
    super::ops::check_work_area(region.width as u32, region.height as u32)?;
    let total = weights.map(|m| region.convolve(doc, boxes, |x, y| [m.get(x, y).clamp(0.0, 1.0)]));
    let pixels = region.convolve(doc, boxes, |x, y| {
        let p = layer.pixel(x, y);
        if let Some(m) = weights {
            let w = m.get(x, y).clamp(0.0, 1.0);
            p.map(|v| v * w)
        } else {
            p
        }
    });
    for ky in lo.1..hi.1 {
        for kx in lo.0..hi.0 {
            let key = (kx, ky);
            let coverage = doc.selection().limit_tile(key);
            if coverage.is_some_and(|s| s.iter().all(|&v| v <= 0.0)) {
                continue;
            }
            let mut tile = layer
                .tiles
                .get(&key)
                .cloned()
                .unwrap_or_else(Tile::transparent);
            let raw = tile.raw_mut();
            let (dx, dy) = ((kx - lo.0) as usize * TILE, (ky - lo.1) as usize * TILE);
            for y in 0..TILE.min(region.height - dy) {
                for x in 0..TILE.min(region.width - dx) {
                    let i = y * TILE + x;
                    let k = coverage.map_or(1.0, |s| s[i]);
                    if k <= 0.0 {
                        continue;
                    }
                    let j = (dx + x) * region.height + dy + y;
                    let mut new = pixels[j];
                    if let Some(t) = &total
                        && t[j][0] > 1e-6
                    {
                        new = new.map(|v| v / t[j][0]);
                    }
                    let old = expand(raw[i]);
                    new = std::array::from_fn(|c| old[c] + (new[c] - old[c]) * k);
                    if layer.props.locks.alpha {
                        new = keep_alpha(old, new);
                    }
                    raw[i] = quantize(new);
                }
            }
            if tile.is_empty() {
                tiles.remove(&key);
            } else if tiles.get(&key) != Some(&tile) {
                tiles.insert(key, tile);
            }
        }
    }
    Ok(tiles)
}

/// Horizontal convolution; the result is narrower by the kernel's reach on
/// both sides.
fn convolve_h(src: &[Px], w: usize, h: usize, kernel: &[f32]) -> (Vec<Px>, usize) {
    let ow = w + 1 - kernel.len();
    let mut out = vec![[0.0; 4]; ow * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..ow {
            let mut acc = [0.0f32; 4];
            for (k, &weight) in kernel.iter().enumerate() {
                let p = row[x + k];
                for c in 0..4 {
                    acc[c] += p[c] * weight;
                }
            }
            out[y * ow + x] = acc;
        }
    }
    (out, ow)
}

/// Vertical convolution; the result is shorter by the kernel's reach.
fn convolve_v(src: &[Px], w: usize, h: usize, kernel: &[f32]) -> Vec<Px> {
    let oh = h + 1 - kernel.len();
    let mut out = vec![[0.0; 4]; w * oh];
    for y in 0..oh {
        let dst = &mut out[y * w..(y + 1) * w];
        for (k, &weight) in kernel.iter().enumerate() {
            let row = &src[(y + k) * w..(y + k + 1) * w];
            for (d, p) in dst.iter_mut().zip(row) {
                for c in 0..4 {
                    d[c] += p[c] * weight;
                }
            }
        }
    }
    out
}

/// A horizontal box blur of radius `r` with a running sum.
fn box_h(src: &[Px], w: usize, h: usize, r: usize) -> (Vec<Px>, usize) {
    if r == 0 {
        return (src.to_vec(), w);
    }
    let ow = w - 2 * r;
    let inv = 1.0 / (2 * r + 1) as f32;
    let mut out = vec![[0.0; 4]; ow * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let mut acc = [0.0f32; 4];
        for p in &row[..=2 * r] {
            for c in 0..4 {
                acc[c] += p[c];
            }
        }
        for x in 0..ow {
            out[y * ow + x] = acc.map(|v| v * inv);
            if x + 1 < ow {
                let (add, sub) = (row[x + 2 * r + 1], row[x]);
                for c in 0..4 {
                    acc[c] += add[c] - sub[c];
                }
            }
        }
    }
    (out, ow)
}

/// A vertical box blur of radius `r` with running sums per column.
fn box_v(src: &[Px], w: usize, h: usize, r: usize) -> (Vec<Px>, usize) {
    if r == 0 {
        return (src.to_vec(), h);
    }
    let oh = h - 2 * r;
    let inv = 1.0 / (2 * r + 1) as f32;
    let mut out = vec![[0.0; 4]; w * oh];
    let mut acc = vec![[0.0f32; 4]; w];
    for y in 0..=2 * r {
        for (a, p) in acc.iter_mut().zip(&src[y * w..(y + 1) * w]) {
            for c in 0..4 {
                a[c] += p[c];
            }
        }
    }
    for y in 0..oh {
        for (o, a) in out[y * w..(y + 1) * w].iter_mut().zip(&acc) {
            *o = a.map(|v| v * inv);
        }
        if y + 1 < oh {
            let add = &src[(y + 2 * r + 1) * w..(y + 2 * r + 2) * w];
            let sub = &src[y * w..(y + 1) * w];
            for ((a, p), q) in acc.iter_mut().zip(add).zip(sub) {
                for c in 0..4 {
                    a[c] += p[c] - q[c];
                }
            }
        }
    }
    (out, oh)
}

pub(super) fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let support = (3.0 * sigma).ceil() as i32;
    let mut kernel: Vec<_> = (-support..=support)
        .map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp())
        .collect();
    let sum: f32 = kernel.iter().sum();
    for v in &mut kernel {
        *v /= sum;
    }
    kernel
}
