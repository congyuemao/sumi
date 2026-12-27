//! The selection, painting, pixel-moving and canvas commands. Each function
//! validates first, so on error the document is unchanged, then changes the
//! document and returns the [`Revert`] that undoes the change.
//!
//! Document-level behaviour follows GrazySAI (`crates/paint-core/src/
//! document.rs`, commit 0dece6f: `select`, `clear_layer`, `fill_with`,
//! `move_commit`, `flip_layer`, `rotate_layer`, `flip_canvas`,
//! `rotate_canvas`, `trim_to_selection`, `reframe_canvas`, `resample_canvas`; MIT License,
//! Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md): a canvas
//! change removes the selection, moving pixels moves the selection (and the
//! layer's mask) with them, a canvas change applies to every raster layer
//! and every mask in the tree, and undo restores pixels, masks and the
//! selection together.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{Anchor, Revert, SampleSource, snapshot};
use crate::canvas_ops::{self, mask_as_tiles, tiles_as_mask};
use crate::color::Color;
use crate::document::{Document, MAX_SIDE, check_canvas_size};
use crate::error::{Error, Result};
use crate::geometry::Pt;
use crate::gridwarp::{self, GridWarp};
use crate::layer::{Layer, LayerId, LayerMask};
use crate::resample::{Mode, invert_affine};
use crate::selection::{
    self, Combine, Mask, Tiles, WandExclusion, WandOptions, content_bounds, from_opacity, limit,
    magic_wand_search, polygon_aa,
};
use crate::tile::{self, Px16, TILE, TILE_I32, Tile, TileKey, expand};
use crate::transform::{self, Moved, Warp, scale_rotate_matrix};

/// Largest source or result area (px) of a resampling transform. The
/// ported transforms work on dense buffers of these areas (about 50 bytes
/// per pixel at peak), so larger requests are refused instead of running
/// out of memory. 2^26 = 8192 × 8192.
pub(crate) const MAX_TRANSFORM_AREA: u64 = 1 << 26;

/// Operations with a dense working area must validate before changing the
/// document. Reuse the existing resampling workspace budget.
pub(super) fn check_work_area(w: u32, h: u32) -> Result<()> {
    if u64::from(w) * u64::from(h) > MAX_TRANSFORM_AREA {
        return Err(crate::Notice::OutOfMemory(crate::notice::Memory::Processing).into());
    }
    Ok(())
}

fn check_marquee(doc: &Document, [x0, y0, x1, y1]: [f64; 4]) -> Result<()> {
    let span = |a: f64, b: f64, n: u32| {
        let (lo, hi) = (a.min(b).floor(), a.max(b).ceil());
        (hi.clamp(0.0, f64::from(n)) - lo.clamp(0.0, f64::from(n))) as u32
    };
    check_work_area(span(x0, x1, doc.width), span(y0, y1, doc.height))
}

/// Farthest from the canvas origin a transform may put a corner: a thousand
/// times the largest canvas, and far enough from the ends of `i32` for a few
/// more moves.
const MAX_RESULT_COORD: f64 = 100_000_000.0;

/// Largest whole-pixel move.
const MAX_SHIFT: u32 = 4 * MAX_SIDE;

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

fn finite(name: &str, values: &[f64]) -> Result<()> {
    if values.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(invalid(format!("{name} must be finite numbers")))
    }
}

fn no_change() -> Revert {
    Revert::Group(Vec::new())
}

// ---- selection ----

/// Make `mask` the selection; the revert puts the old one back.
pub(super) fn set_selection(doc: &mut Document, mask: Mask) -> Revert {
    Revert::Selection {
        mask: std::mem::replace(&mut doc.selection, Arc::new(mask)),
    }
}

/// Drop the parts of a selection outside the `width`×`height` canvas (and
/// all-zero tiles). Tiles fully inside are left as they are.
fn crop_to_canvas(mask: &mut Mask, width: u32, height: u32) {
    let (w, h) = (width as i32, height as i32);
    mask.tiles.retain(|&(kx, ky), t| {
        let (tx, ty) = (kx * TILE_I32, ky * TILE_I32);
        if tx >= w || ty >= h || tx + TILE_I32 <= 0 || ty + TILE_I32 <= 0 {
            return false;
        }
        if tx < 0 || ty < 0 || tx + TILE_I32 > w || ty + TILE_I32 > h {
            for (i, v) in t.iter_mut().enumerate() {
                let (x, y) = (tx + (i % TILE) as i32, ty + (i / TILE) as i32);
                if x < 0 || y < 0 || x >= w || y >= h {
                    *v = 0.0;
                }
            }
        }
        true
    });
    mask.prune();
}

/// Combine `area` with the selection (SAI's new / add / subtract /
/// intersect), keep it inside the canvas and make it the selection.
fn select(doc: &mut Document, area: Mask, combine: Combine) -> Revert {
    let mut next = match combine {
        Combine::Replace => area,
        _ => {
            let mut m = (*doc.selection).clone();
            m.combine(&area, combine);
            m
        }
    };
    crop_to_canvas(&mut next, doc.width, doc.height);
    set_selection(doc, next)
}

pub(super) fn select_rect(doc: &mut Document, r: [f64; 4], combine: Combine) -> Result<Revert> {
    finite("rectangle corners", &r)?;
    check_marquee(doc, r)?;
    let (w, h) = (f64::from(doc.width), f64::from(doc.height));
    let [x0, y0, x1, y1] = r;
    let area = selection::rect(
        x0.clamp(0.0, w),
        y0.clamp(0.0, h),
        x1.clamp(0.0, w),
        y1.clamp(0.0, h),
    );
    Ok(select(doc, area, combine))
}

/// Clip the raster work, not the ellipse bounds, to preserve off-canvas curves.
pub(super) fn select_ellipse(
    doc: &mut Document,
    rect: [f64; 4],
    antialias: bool,
    combine: Combine,
) -> Result<Revert> {
    finite("ellipse corners", &rect)?;
    check_marquee(doc, rect)?;
    let area = selection::ellipse(rect, antialias, [0, 0, doc.width as i32, doc.height as i32]);
    Ok(select(doc, area, combine))
}

/// Clip a closed polygon to the rectangle `[x0, x1] × [y0, y1]`
/// (Sutherland–Hodgman). Winding numbers of points inside the rectangle are
/// kept, so the non-zero fill there is unchanged even for self-crossing
/// polygons; it keeps the coverage buffer small for huge lassos.
fn clip_polygon(points: &[Pt], x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Pt> {
    let mut poly = points.to_vec();
    // (axis, limit, keep values >= limit?)
    for (axis, lim, ge) in [(0, x0, true), (0, x1, false), (1, y0, true), (1, y1, false)] {
        if poly.is_empty() {
            break;
        }
        let inside = |p: &Pt| if ge { p[axis] >= lim } else { p[axis] <= lim };
        let mut out = Vec::with_capacity(poly.len() + 4);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (ia, ib) = (inside(&a), inside(&b));
            if ia {
                out.push(a);
            }
            if ia != ib {
                let t = (lim - a[axis]) / (b[axis] - a[axis]);
                let mut p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                p[axis] = lim;
                out.push(p);
            }
        }
        poly = out;
    }
    poly
}

pub(super) fn select_polygon(
    doc: &mut Document,
    points: &[Pt],
    antialias: bool,
    combine: Combine,
) -> Result<Revert> {
    if points.len() < 3 {
        return Err(invalid("a polygon needs at least 3 points"));
    }
    if points
        .iter()
        .any(|p| !(p[0].is_finite() && p[1].is_finite()))
    {
        return Err(invalid("polygon points must be finite numbers"));
    }
    let (w, h) = (f64::from(doc.width), f64::from(doc.height));
    let clipped = clip_polygon(points, -1.0, -1.0, w + 1.0, h + 1.0);
    let area = if clipped.len() < 3 {
        Mask::new()
    } else {
        let mut bounds = [clipped[0][0], clipped[0][1], clipped[0][0], clipped[0][1]];
        for &[x, y] in &clipped {
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x),
                bounds[3].max(y),
            ];
        }
        check_marquee(doc, bounds)?;
        polygon_aa(&clipped, antialias)
    };
    Ok(select(doc, area, combine))
}

pub(super) fn select_wand(
    doc: &mut Document,
    x: f64,
    y: f64,
    source: SampleSource,
    options: WandOptions,
    ignore_selected: bool,
    combine: Combine,
) -> Result<Revert> {
    let excluded = |x, y| doc.selection().get(x, y) > 0.0;
    let barrier = ignore_selected
        .then(|| doc.selection_bounds())
        .flatten()
        .map(|bounds| WandExclusion {
            bounds,
            contains: &excluded,
        });
    let area = wand_area(doc, x, y, source, options, barrier.as_ref())?;
    Ok(select(doc, area, combine))
}

/// SAI's bucket: the magic wand's area at (`x`, `y`) on `source`, filled
/// with `color` on `layer` (by how much each pixel is in the area, and
/// limited to the selection).
#[allow(clippy::too_many_arguments, reason = "the command's fields")]
pub(super) fn bucket_fill(
    doc: &mut Document,
    layer: LayerId,
    x: f64,
    y: f64,
    source: SampleSource,
    options: WandOptions,
    ignore_filled: bool,
    color: Color,
    opacity: f32,
) -> Result<Revert> {
    if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
        return Err(invalid(format!(
            "opacity must be in 0..=1 (a fraction: 50 % = 0.5), got {opacity}"
        )));
    }
    let target = &doc.raster(layer)?.tiles;
    let excluded = |x, y| {
        let pixel = selection::pixel(target, x, y);
        // Sumi compares straight RGB; the SAI rule for partial alpha is unconfirmed.
        pixel[3] > 0.0 && selection::to_rgba8(pixel)[..3] == color.0
    };
    let barrier = (ignore_filled && source == SampleSource::Marked)
        .then(|| selection::tiles_box(target))
        .flatten()
        .map(|bounds| WandExclusion {
            bounds,
            contains: &excluded,
        });
    let area = wand_area(doc, x, y, source, options, barrier.as_ref())?;
    if area.tiles.is_empty() {
        return Ok(no_change());
    }
    fill_area(doc, layer, color, opacity, Some(&area))
}

/// The magic wand's area (checked options; see [`select_wand`]).
fn wand_area(
    doc: &Document,
    x: f64,
    y: f64,
    source: SampleSource,
    options: WandOptions,
    exclude: Option<&WandExclusion<'_>>,
) -> Result<Mask> {
    finite("the wand point", &[x, y])?;
    if options.gap > 20 {
        return Err(invalid(format!("gap must be 0..=20, got {}", options.gap)));
    }
    if options.expand > 10 {
        return Err(invalid(format!(
            "expand must be 0..=10, got {}",
            options.expand
        )));
    }
    let src: Cow<'_, Tiles> = match source {
        SampleSource::Layer(id) => Cow::Borrowed(&doc.sample_layer(id)?.tiles),
        SampleSource::Flattened => Cow::Owned(doc.flattened_tiles()),
        SampleSource::Marked => Cow::Owned(doc.marked_tiles()),
    };
    let (px, py) = (
        x.floor().clamp(-1.0, f64::from(MAX_SIDE)),
        y.floor().clamp(-1.0, f64::from(MAX_SIDE)),
    );
    if u64::from(doc.width) * u64::from(doc.height) > MAX_TRANSFORM_AREA {
        let (x, y) = (px as i32, py as i32);
        if !(0..doc.width as i32).contains(&x) || !(0..doc.height as i32).contains(&y) {
            return Ok(Mask::new());
        }
        // A colored seed that cannot match empty paper confines a connected
        // search to the source tile box plus the wand's growth margin.
        // AllSimilar scans the whole image. An exterior fill can materialize
        // the entire mask, and an exclusion barrier can split the exterior.
        let seed = selection::to_rgba8(selection::pixel(&src, x, y));
        if exclude.is_some()
            || options.mode == selection::FillMode::AllSimilar
            || seed[3] <= options.tolerance
        {
            check_work_area(doc.width, doc.height)?;
        }
        if let Some((a, b, c, d)) = selection::tiles_box(&src) {
            let pad = (options.gap + options.expand + 4) as i32;
            let span = |lo: i32, hi: i32, limit: u32| {
                let a = lo.saturating_sub(pad).clamp(0, limit as i32);
                let b = hi.saturating_add(pad).clamp(0, limit as i32);
                (b - a) as u32
            };
            check_work_area(span(a, c, doc.width), span(b, d, doc.height))?;
        }
    }
    Ok(magic_wand_search(
        &src,
        (doc.width, doc.height),
        (px as i32, py as i32),
        options,
        exclude,
        MAX_TRANSFORM_AREA,
    ))
}

pub(super) fn invert_selection(doc: &mut Document) -> Result<Revert> {
    check_work_area(doc.width, doc.height)?;
    let next = doc.selection.inverted(doc.width, doc.height);
    Ok(set_selection(doc, next))
}

fn check_selection_width(doc: &Document, pixels: u32) -> Result<()> {
    if !(1..=100).contains(&pixels) {
        return Err(invalid(format!("pixels must be 1..=100, got {pixels}")));
    }
    if doc.selection.tiles.is_empty() {
        return Err(invalid("nothing is selected"));
    }
    Ok(())
}

pub(super) fn shrink_selection(
    doc: &mut Document,
    pixels: u32,
    canvas_border: bool,
) -> Result<Revert> {
    check_selection_width(doc, pixels)?;
    let mut next = Mask::new();
    let (w, h) = (doc.width as i32, doc.height as i32);
    if let Some((left, top, right, bottom)) = doc.selection.bounds_in(0, 0, w, h) {
        // When the edge is ignored, SAI extends the nearest sample. For a
        // minimum filter, ignoring outside neighbours (neutral value 1) is
        // equivalent. Keep one empty row/column on each interior side so
        // that only real canvas edges get this treatment.
        let (pad, outside) = if canvas_border { (0, 0.0) } else { (1, 1.0) };
        let (x, y) = ((left - pad).max(0), (top - pad).max(0));
        let (bw, bh) = ((right + pad).min(w) - x, (bottom + pad).min(h) - y);
        check_work_area(bw as u32, bh as u32)?;
        let (bw, bh) = (bw as usize, bh as usize);
        let src = doc.selection.read_rect(x, y, bw, bh);
        let shrunk = selection::morph(src, bw, bh, pixels, false, outside);
        next.write_rect(x, y, bw, bh, &shrunk);
        next.prune();
    }
    Ok(set_selection(doc, next))
}

pub(super) fn grow_selection(doc: &mut Document, pixels: u32, grow: bool) -> Result<Revert> {
    check_selection_width(doc, pixels)?;
    if let Some((x0, y0, x1, y1)) = doc.selection.bounds() {
        let pad = if grow { pixels * 2 } else { 0 };
        check_work_area(
            x1.abs_diff(x0).saturating_add(pad),
            y1.abs_diff(y0).saturating_add(pad),
        )?;
    }
    let mut next = (*doc.selection).clone();
    next.grow_by(pixels, grow);
    crop_to_canvas(&mut next, doc.width, doc.height);
    Ok(set_selection(doc, next))
}

pub(super) fn feather_selection(doc: &mut Document, radius: f32) -> Result<Revert> {
    if !(radius.is_finite() && (0.1..=100.0).contains(&radius)) {
        return Err(invalid(format!(
            "radius must be 0.1..=100 pixels, got {radius}"
        )));
    }
    if doc.selection.tiles.is_empty() {
        return Err(invalid("nothing is selected"));
    }
    let next = super::effects::feather(&doc.selection, radius, (doc.width, doc.height));
    Ok(set_selection(doc, next))
}

pub(super) fn select_from_opacity(
    doc: &mut Document,
    layer: LayerId,
    combine: Combine,
) -> Result<Revert> {
    let area = from_opacity(&doc.raster(layer)?.tiles);
    Ok(select(doc, area, combine))
}

// ---- painting limited by the selection ----

/// Fill the canvas part of a layer (only the selected part, by the selected
/// amount, when there is a selection): `result = original + (filled −
/// original) × amount`, i.e. the fill opacity times the amount.
pub(super) fn fill(
    doc: &mut Document,
    layer: LayerId,
    color: Color,
    opacity: f32,
) -> Result<Revert> {
    if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
        return Err(invalid(format!(
            "opacity must be in 0..=1 (a fraction: 50 % = 0.5), got {opacity}"
        )));
    }
    fill_area(doc, layer, color, opacity, None)
}

/// [`fill`] limited to `area` (how much of each pixel, e.g. a bucket's
/// region; `None` = everything) and to the selection.
fn fill_area(
    doc: &mut Document,
    layer: LayerId,
    color: Color,
    opacity: f32,
    area: Option<&Mask>,
) -> Result<Revert> {
    let target = doc.raster(layer)?;
    let sel = doc.selection_arc();
    let keep = target.props.locks.alpha;
    if opacity == 0.0 {
        return Ok(no_change());
    }
    let candidates = if keep {
        Some(target.tiles.keys().copied().collect::<Vec<_>>())
    } else {
        area.or_else(|| (!sel.tiles.is_empty()).then_some(&sel))
            .map(|m| m.tiles.keys().copied().collect())
    };
    if candidates.is_none() {
        check_work_area(doc.width, doc.height)?;
    }
    let (tiles_x, tiles_y) = doc.tile_grid();
    let keys: Vec<(TileKey, (usize, usize))> = candidates
        .unwrap_or_else(|| {
            (0..tiles_y)
                .flat_map(|ty| (0..tiles_x).map(move |tx| (tx, ty)))
                .collect()
        })
        .into_iter()
        .filter(|&(x, y)| (0..tiles_x).contains(&x) && (0..tiles_y).contains(&y))
        .filter(|k| sel.tiles.is_empty() || sel.tiles.contains_key(k))
        .filter(|k| area.is_none_or(|m| m.tiles.contains_key(k)))
        .map(|k| (k, doc.tile_extent(k)))
        .collect();
    let l = doc.raster_mut(layer)?;
    let old = snapshot(l, keys.iter().map(|(k, _)| *k));
    let [r, g, b] = color.to_f32();
    // A plain fill on missing tiles produces at most four distinct buffers
    // (interior, right edge, bottom edge and corner). Opaque paint can also
    // replace an existing full tile. Keep the usual dense Tile representation:
    // later edits detach only the tile being written via Tile::raw_mut.
    // The undo snapshot keeps all original buffers alive, so their identities
    // remain valid until this command finishes. Include both edge lengths to
    // preserve pixels outside the canvas when the tile already exists.
    let mut filled: HashMap<_, Option<Tile>> = HashMap::new();
    // the result depends only on the stored pixel and the amount: runs of
    // equal pixels (empty or flat areas, the usual case) reuse the last one
    let mut memo: Option<(Px16, f32, Px16)> = None;
    for (&(key, (ew, eh)), (_, source)) in keys.iter().zip(&old) {
        let st = sel.limit_tile(key);
        let at = area.and_then(|m| m.tile(key));
        let reuse = (st.is_none() && at.is_none()).then(|| {
            let opaque = !keep && opacity == 1.0 && (ew, eh) == (TILE, TILE);
            let input = if opaque {
                None
            } else {
                source.as_ref().map(Tile::pixels_id)
            };
            (ew, eh, input)
        });
        if let Some(result) = reuse.and_then(|k| filled.get(&k)) {
            if let Some(tile) = result {
                l.tiles.insert(key, tile.clone());
            } else {
                l.tiles.remove(&key);
            }
            continue;
        }
        let tile = l.tiles.entry(key).or_insert_with(Tile::transparent);
        let raw = tile.raw_mut();
        for y in 0..eh {
            for x in 0..ew {
                let i = y * TILE + x;
                let mut a = st.map_or(opacity, |s| limit(opacity, s[i]));
                if let Some(m) = at {
                    a = limit(a, m[i]);
                }
                if a <= 0.0 {
                    continue;
                }
                let before = raw[i];
                if let Some((m_in, m_a, m_out)) = memo
                    && m_in == before
                    && m_a == a
                {
                    raw[i] = m_out;
                    continue;
                }
                let d = expand(before);
                let mut new = [
                    r * a + d[0] * (1.0 - a),
                    g * a + d[1] * (1.0 - a),
                    b * a + d[2] * (1.0 - a),
                    a + d[3] * (1.0 - a),
                ];
                if keep {
                    new = tile::keep_alpha(d, new);
                }
                let out = tile::quantize(new);
                memo = Some((before, a, out));
                raw[i] = out;
            }
        }
        if tile.is_empty() {
            l.tiles.remove(&key);
        }
        if let Some(k) = reuse {
            filled.insert(k, l.tiles.get(&key).cloned());
        }
    }
    Ok(Revert::Tiles { layer, tiles: old })
}

/// Clear a layer, or with a selection only the selected part (a pixel keeps
/// `1 − amount` of itself), as GrazySAI's `clear_layer`.
pub(super) fn clear(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    let sel = doc.selection_arc();
    let l = doc.raster_mut(layer)?;
    if sel.tiles.is_empty() {
        let tiles: Vec<_> = l.tiles.drain().map(|(k, t)| (k, Some(t))).collect();
        return Ok(Revert::Tiles { layer, tiles });
    }
    let keys: Vec<TileKey> = l
        .tiles
        .keys()
        .filter(|k| sel.tiles.contains_key(k))
        .copied()
        .collect();
    let mut old = Vec::new();
    for key in keys {
        let s = &sel.tiles[&key];
        let Some(tile) = l.tiles.get_mut(&key) else {
            continue;
        };
        if !tile
            .raw()
            .iter()
            .zip(s.iter())
            .any(|(p, &v)| v > 0.0 && p[3] > 0)
        {
            continue;
        }
        let before = tile.clone();
        tile.update(|i, p| {
            let v = s[i];
            (v > 0.0).then(|| p.map(|c| c * (1.0 - v)))
        });
        if tile.is_empty() {
            l.tiles.remove(&key);
        }
        old.push((key, Some(before)));
    }
    Ok(Revert::Tiles { layer, tiles: old })
}

// ---- moving pixels ----

/// The area a transform starts from: the selection's bounds, or without a
/// selection the layer's painted area.
fn source_bounds(doc: &Document, layer: &Layer) -> Option<(i32, i32, i32, i32)> {
    if doc.selection.tiles.is_empty() {
        content_bounds(&layer.tiles)
    } else {
        doc.selection.bounds()
    }
}

/// Refuse transforms that send the picture to where positions no longer fit.
fn check_reach(corners: &[(f64, f64)]) -> Result<()> {
    if corners
        .iter()
        .any(|c| !(c.0.is_finite() && c.1.is_finite()))
    {
        return Err(invalid("the transform sends the picture to infinity"));
    }
    // Pixel and tile positions are i32. A small result very far away passes
    // the area check, but its position does not fit: the conversion stops at
    // the ends of the range and the loops over it run through all of i32.
    if corners
        .iter()
        .any(|c| c.0.abs() > MAX_RESULT_COORD || c.1.abs() > MAX_RESULT_COORD)
    {
        return Err(invalid(format!(
            "the transform sends the picture more than {MAX_RESULT_COORD} px away"
        )));
    }
    Ok(())
}

/// Refuse transforms whose source area `b`, or whose result (the bounding
/// box of `corners`, where the source corners go), is too large.
pub(crate) fn check_area(b: (i32, i32, i32, i32), corners: &[(f64, f64)]) -> Result<()> {
    let area = |w: f64, h: f64| w.max(0.0) * h.max(0.0);
    let (x0, y0, x1, y1) = b;
    let (width, height) = (f64::from(x1) - f64::from(x0), f64::from(y1) - f64::from(y0));
    let src = area(width, height);
    check_reach(corners)?;
    let fold = |f: fn(f64, f64) -> f64, init: f64, get: fn(&(f64, f64)) -> f64| {
        corners.iter().map(get).fold(init, f)
    };
    let (dx0, dx1) = (
        fold(f64::min, f64::MAX, |c| c.0),
        fold(f64::max, f64::MIN, |c| c.0),
    );
    let (dy0, dy1) = (
        fold(f64::min, f64::MAX, |c| c.1),
        fold(f64::max, f64::MIN, |c| c.1),
    );
    let dst = area(
        dx1.ceil() - dx0.floor() + 2.0,
        dy1.ceil() - dy0.floor() + 2.0,
    );
    let max = MAX_TRANSFORM_AREA as f64;
    if src > max || dst > max {
        let side = 1u64 << 13;
        return Err(invalid(format!(
            "the area to transform ({}x{} px, result about {:.0}x{:.0} px) is larger than the \
             limit of {side}x{side} px; select a smaller part",
            width,
            height,
            dx1 - dx0,
            dy1 - dy0
        )));
    }
    Ok(())
}

pub(crate) fn corners_of(
    b: (i32, i32, i32, i32),
    f: impl Fn(f64, f64) -> (f64, f64),
) -> [(f64, f64); 4] {
    let (x0, y0, x1, y1) = b;
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| f(f64::from(x), f64::from(y)))
}

/// Put the result of a move into the layer: only the touched tiles change
/// (and are kept for undo), and the selection becomes the moved one.
fn apply_moved(doc: &mut Document, layer: LayerId, moved: Moved) -> Result<Revert> {
    let Moved {
        mut tiles,
        mask,
        touched,
    } = moved;
    let l = doc.raster_mut(layer)?;
    let old = touched
        .into_iter()
        .map(|k| {
            let prev = match tiles.remove(&k) {
                Some(t) => l.tiles.insert(k, t),
                None => l.tiles.remove(&k),
            };
            (k, prev)
        })
        .collect();
    let tiles = Revert::Tiles { layer, tiles: old };
    if doc.selection.tiles.is_empty() && mask.tiles.is_empty() {
        return Ok(tiles);
    }
    Ok(Revert::Group(vec![tiles, set_selection(doc, mask)]))
}

/// Give the layer's mask new values; the revert puts the old ones back.
fn replace_mask_values(doc: &mut Document, layer: LayerId, hide: Mask) -> Result<Option<Revert>> {
    let Some(m) = doc.layer_mut(layer)?.mask.as_mut() else {
        return Ok(None);
    };
    if *m.hide == hide {
        return Ok(None);
    }
    let old = LayerMask {
        blocks: m.blocks.clone(),
        hide: std::mem::replace(&mut m.hide, Arc::new(hide)),
        enabled: m.enabled,
        flags: m.flags,
    };
    Ok(Some(Revert::Mask {
        layer,
        mask: Some(old),
    }))
}

/// Run a pixel move `run` on a raster layer and, the same way, on its mask
/// (the mask moves with the pixels, as in GrazySAI). Without a selection a
/// mask is moved as a whole, so its area is checked with `check` first.
fn move_with_mask(
    doc: &mut Document,
    layer: LayerId,
    check: impl Fn((i32, i32, i32, i32)) -> Result<()>,
    run: impl Fn(&Tiles) -> Moved,
) -> Result<Revert> {
    let l = doc.raster(layer)?;
    let mask_src = l
        .mask
        .as_ref()
        .filter(|m| !m.hide.tiles.is_empty())
        .map(|m| (mask_as_tiles(&m.hide), m.hide.bounds()));
    if doc.selection.tiles.is_empty()
        && let Some((_, Some(b))) = &mask_src
    {
        check(*b)?;
    }
    let moved = run(&l.tiles);
    let mask = mask_src.map(|(t, _)| tiles_as_mask(&run(&t).tiles));
    let r = apply_moved(doc, layer, moved)?;
    let Some(hide) = mask else {
        return Ok(r);
    };
    Ok(match replace_mask_values(doc, layer, hide)? {
        Some(m) => Revert::Group(vec![r, m]),
        None => r,
    })
}

/// Replace a layer's tiles by `new`, keeping only the tiles that differ for
/// undo.
pub(super) fn replace_layer_tiles(
    doc: &mut Document,
    layer: LayerId,
    mut new: Tiles,
) -> Result<Revert> {
    let l = doc.raster_mut(layer)?;
    let keys: HashSet<TileKey> = l.tiles.keys().chain(new.keys()).copied().collect();
    let mut keys: Vec<TileKey> = keys
        .into_iter()
        .filter(|k| l.tiles.get(k) != new.get(k))
        .collect();
    keys.sort_unstable();
    let old = keys
        .into_iter()
        .map(|k| {
            let prev = match new.remove(&k) {
                Some(t) => l.tiles.insert(k, t),
                None => l.tiles.remove(&k),
            };
            (k, prev)
        })
        .collect();
    Ok(Revert::Tiles { layer, tiles: old })
}

pub(super) fn move_pixels(doc: &mut Document, layer: LayerId, dx: i32, dy: i32) -> Result<Revert> {
    doc.layer(layer)?;
    // `unsigned_abs`: i32::MIN has no positive counterpart, so `abs` would
    // leave it negative and let it pass. Checked before the text and vector
    // branches so every kind of layer has the same limit.
    if dx.unsigned_abs() > MAX_SHIFT || dy.unsigned_abs() > MAX_SHIFT {
        return Err(invalid(format!(
            "dx and dy must be within ±{MAX_SHIFT}, got ({dx}, {dy})"
        )));
    }
    if let Some(old) = doc.layer(layer)?.text.clone() {
        let mut new = (*old).clone();
        new.origin[0] += f64::from(dx);
        new.origin[1] += f64::from(dy);
        return super::text::replace(doc, layer, new);
    }
    if let Some(lines) = &doc.layer(layer)?.linework {
        let moved = lines.translated(f64::from(dx), f64::from(dy));
        return super::pen::replace(doc, layer, moved);
    }
    doc.raster(layer)?;
    // Moving nothing must change nothing. The general path would cut the
    // selected pixels out and lay them back over what is left, and at a soft
    // selection edge the two halves do not add up to the pixel again (50 % over
    // 50 % is 75 %), so each such move would eat away the edge.
    if dx == 0 && dy == 0 {
        return Ok(no_change());
    }
    let sel = doc.selection_arc();
    move_with_mask(
        doc,
        layer,
        |_| Ok(()),
        |t| transform::shift_pixels(t, &sel, dx, dy),
    )
}

/// The simple (non-matrix) form of `transform_layer`.
pub(super) struct SimpleTransform {
    pub scale_x: Option<f64>,
    pub scale_y: Option<f64>,
    pub rotate_degrees: Option<f64>,
    pub translate_x: Option<f64>,
    pub translate_y: Option<f64>,
    pub center: Option<[f64; 2]>,
}

impl SimpleTransform {
    fn is_given(&self) -> bool {
        self.scale_x.is_some()
            || self.scale_y.is_some()
            || self.rotate_degrees.is_some()
            || self.translate_x.is_some()
            || self.translate_y.is_some()
            || self.center.is_some()
    }
}

fn middle(b: Option<(i32, i32, i32, i32)>, doc: &Document) -> (f64, f64) {
    match b {
        Some((x0, y0, x1, y1)) => (
            (f64::from(x0) + f64::from(x1)) / 2.0,
            (f64::from(y0) + f64::from(y1)) / 2.0,
        ),
        None => (f64::from(doc.width) / 2.0, f64::from(doc.height) / 2.0),
    }
}

fn apply_matrix(m: [f64; 6]) -> impl Fn(f64, f64) -> (f64, f64) {
    move |x, y| (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5])
}

pub(super) fn transform_layer(
    doc: &mut Document,
    layer: LayerId,
    matrix: Option<[f64; 6]>,
    simple: SimpleTransform,
    mode: Mode,
    keep_line_width: bool,
    nodes: &[crate::linework::geometry::NodeRef],
) -> Result<Revert> {
    let lines = &doc.layer(layer)?.linework;
    let bounds = if let Some(w) = lines {
        w.frame_bounds(nodes).map_err(invalid)?
    } else if !nodes.is_empty() {
        return Err(invalid("nodes require a pen or shape layer"));
    } else {
        source_bounds(doc, doc.raster(layer)?)
    };
    let m = match matrix {
        Some(_) if simple.is_given() => {
            return Err(invalid(
                "give either `matrix` or the scale/rotate/translate fields, not both",
            ));
        }
        Some(m) => m,
        None => {
            let center = match simple.center {
                Some(c) => (c[0], c[1]),
                None => middle(bounds, doc),
            };
            let (sx, sy) = (simple.scale_x.unwrap_or(1.0), simple.scale_y.unwrap_or(1.0));
            finite(
                "scale, rotation, translation and center",
                &[
                    sx,
                    sy,
                    simple.rotate_degrees.unwrap_or(0.0),
                    simple.translate_x.unwrap_or(0.0),
                    simple.translate_y.unwrap_or(0.0),
                    center.0,
                    center.1,
                ],
            )?;
            if sx == 0.0 || sy == 0.0 {
                return Err(invalid("scale_x and scale_y must not be 0"));
            }
            scale_rotate_matrix(
                (sx, sy),
                simple.rotate_degrees.unwrap_or(0.0),
                (
                    simple.translate_x.unwrap_or(0.0),
                    simple.translate_y.unwrap_or(0.0),
                ),
                center,
            )
        }
    };
    finite("matrix", &m)?;
    if invert_affine(m).is_none() {
        return Err(invalid(
            "the matrix is not invertible (it squashes the picture flat)",
        ));
    }
    // A layer can be empty and still have a mask that has to move with it, as
    // `move_pixels` does. (With a selection the bounds are the selection's.)
    let mask_bounds = || match lines {
        Some(_) => None,
        None => doc.raster(layer).ok()?.mask.as_ref()?.hide.bounds(),
    };
    let Some(b) = bounds.or_else(mask_bounds) else {
        return Ok(no_change());
    };
    let corners = corners_of(b, apply_matrix(m));
    if lines.is_some() {
        // Lines are drawn anew, and only where the canvas is: the area they
        // span costs nothing and has no limit.
        check_reach(&corners)?;
        return super::pen::transform_lines(doc, layer, m, keep_line_width, nodes);
    }
    check_area(b, &corners)?;
    let sel = doc.selection_arc();
    move_with_mask(
        doc,
        layer,
        |mb| check_area(mb, &corners_of(mb, apply_matrix(m))),
        |t| transform::transform_pixels(t, &sel, m, mode),
    )
}

pub(super) fn warp_layer(
    doc: &mut Document,
    layer: LayerId,
    corners: [[f64; 2]; 4],
    perspective: f64,
    source_rect: Option<[f64; 4]>,
    mode: Mode,
) -> Result<Revert> {
    let bounds = source_bounds(doc, doc.raster(layer)?);
    finite("corners", corners.as_flattened())?;
    if !(perspective.is_finite() && (0.0..=1.0).contains(&perspective)) {
        return Err(invalid(format!(
            "perspective must be in 0..=1, got {perspective}"
        )));
    }
    // twice the signed area (shoelace)
    let area2: f64 = (0..4)
        .map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    if area2.abs() < 1e-6 {
        return Err(invalid("the corners make a flat quadrilateral"));
    }
    let src = match source_rect {
        Some(r) => {
            finite("source_rect", &r)?;
            if !(r[2] > r[0] && r[3] > r[1]) {
                return Err(invalid(
                    "source_rect must be [x0, y0, x1, y1] with x1 > x0 and y1 > y0",
                ));
            }
            r
        }
        None => match bounds {
            Some((x0, y0, x1, y1)) => [x0, y0, x1, y1].map(f64::from),
            None => return Ok(no_change()),
        },
    };
    let Some(b) = bounds else {
        return Ok(no_change());
    };
    let warp = Warp::Quad {
        src,
        quad: corners,
        perspective,
    };
    check_area(b, &corners_of(b, |x, y| warp.apply(x, y)))?;
    let sel = doc.selection_arc();
    move_with_mask(
        doc,
        layer,
        |mb| check_area(mb, &corners_of(mb, |x, y| warp.apply(x, y))),
        |t| transform::warp_pixels(t, &sel, warp, mode),
    )
}

/// Points a grid warp sends its area (and the box `b`) to, sampled finely
/// enough for the size check.
pub(crate) fn grid_samples(grid: &GridWarp, b: (i32, i32, i32, i32)) -> Vec<(f64, f64)> {
    let [x0, y0, x1, y1] = grid.src;
    let n = 32;
    (0..=n)
        .flat_map(|j| (0..=n).map(move |i| (i, j)))
        .map(|(i, j)| {
            grid.apply(
                x0 + (x1 - x0) * f64::from(i) / f64::from(n),
                y0 + (y1 - y0) * f64::from(j) / f64::from(n),
            )
        })
        .chain(corners_of(b, |x, y| (x, y)))
        .collect()
}

pub(super) fn grid_warp_layer(
    doc: &mut Document,
    layer: LayerId,
    grid: &GridWarp,
    mode: Mode,
) -> Result<Revert> {
    let bounds = source_bounds(doc, doc.raster(layer)?);
    if !(1..=32).contains(&grid.cols) || !(1..=32).contains(&grid.rows) {
        return Err(invalid(format!(
            "cols and rows must be 1..=32, got {}x{}",
            grid.cols, grid.rows
        )));
    }
    let want = (grid.cols + 1) * (grid.rows + 1);
    if grid.points.len() != want {
        return Err(invalid(format!(
            "a {}x{} grid needs {want} points (row by row), got {}",
            grid.cols,
            grid.rows,
            grid.points.len()
        )));
    }
    finite("grid src", &grid.src)?;
    finite("grid points", grid.points.as_flattened())?;
    let [x0, y0, x1, y1] = grid.src;
    if !(x1 > x0 && y1 > y0) {
        return Err(invalid(
            "grid src must be [x0, y0, x1, y1] with x1 > x0 and y1 > y0",
        ));
    }
    let Some(b) = bounds else {
        return Ok(no_change());
    };
    let samples = grid_samples(grid, b);
    check_area(b, &samples)?;
    // The warp works on the whole area under the grid, also when the layer
    // fills a corner of it and the nodes squeeze it into a small result.
    check_area(gridwarp::source_rect(grid), &samples)?;
    let sel = doc.selection_arc();
    move_with_mask(
        doc,
        layer,
        |mb| check_area(mb, &grid_samples(grid, mb)),
        |t| gridwarp::warp_pixels(t, &sel, grid, mode),
    )
}

/// Where a matrix with entries 0 / ±1 and an integer translation (the flip
/// and 90° rotation matrices) sends a whole pixel.
fn pixel_map(m: [f64; 6]) -> impl Fn(i32, i32) -> (i32, i32) {
    move |x, y| {
        let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        (
            (m[0] * cx + m[1] * cy + m[2] - 0.5).round() as i32,
            (m[3] * cx + m[4] * cy + m[5] - 0.5).round() as i32,
        )
    }
}

/// Move whole pixels by a matrix with entries 0 / ±1 and an integer
/// translation (the flip and 90° rotation matrices), sparsely: the same
/// result as [`transform::transform_pixels`] with [`Mode::Nearest`] for a
/// layer without a selection, without dense buffers.
fn remap_by_matrix(src: &Tiles, m: [f64; 6]) -> Tiles {
    canvas_ops::remap(src, pixel_map(m))
}

/// Flip or rotate a layer (and its mask) by a whole-pixel matrix: sparse
/// without a selection, through the transform with one.
fn move_by_matrix(
    doc: &mut Document,
    layer: LayerId,
    b: (i32, i32, i32, i32),
    m: [f64; 6],
) -> Result<Revert> {
    if doc.selection.tiles.is_empty() {
        let l = doc.raster(layer)?;
        let new = remap_by_matrix(&l.tiles, m);
        let mask = l
            .mask
            .as_ref()
            .map(|mk| canvas_ops::remap_mask(&mk.hide, pixel_map(m)));
        let r = replace_layer_tiles(doc, layer, new)?;
        let Some(hide) = mask else {
            return Ok(r);
        };
        return Ok(match replace_mask_values(doc, layer, hide)? {
            Some(mr) => Revert::Group(vec![r, mr]),
            None => r,
        });
    }
    check_area(b, &corners_of(b, apply_matrix(m)))?;
    let sel = doc.selection_arc();
    move_with_mask(
        doc,
        layer,
        |_| Ok(()),
        |t| transform::transform_pixels(t, &sel, m, Mode::Nearest),
    )
}

pub(super) fn flip_layer(doc: &mut Document, layer: LayerId, horizontal: bool) -> Result<Revert> {
    if let Some(result) =
        transform_placement(doc, layer, |b| canvas_ops::layer_flip_matrix(b, horizontal))
    {
        return result;
    }
    let canvas = (0, 0, doc.width as i32, doc.height as i32);
    if super::pen::is_lines(doc, layer) {
        let m = canvas_ops::layer_flip_matrix(canvas, horizontal);
        return super::pen::transform_lines(doc, layer, m, true, &[]);
    }
    doc.raster(layer)?;
    let b = if doc.selection.tiles.is_empty() {
        canvas
    } else {
        doc.selection.bounds().unwrap_or(canvas)
    };
    let m = canvas_ops::layer_flip_matrix(b, horizontal);
    move_by_matrix(doc, layer, b, m)
}

pub(super) fn rotate_layer_90(
    doc: &mut Document,
    layer: LayerId,
    clockwise: bool,
) -> Result<Revert> {
    if let Some(result) = transform_placement(doc, layer, |b| {
        canvas_ops::layer_rotate_matrix(b, clockwise)
    }) {
        return result;
    }
    if super::pen::is_lines(doc, layer) {
        // The lines' own bounds: a selection does not limit them, and what
        // is off the canvas turns with the rest, so that turning back ends
        // where it began.
        let lines = doc.layer(layer)?.linework.as_ref();
        let Some(b) = lines.and_then(|w| w.transform_bounds()) else {
            return Ok(no_change());
        };
        let m = canvas_ops::layer_rotate_matrix(b, clockwise);
        return super::pen::transform_lines(doc, layer, m, true, &[]);
    }
    let Some(b) = source_bounds(doc, doc.raster(layer)?) else {
        return Ok(no_change());
    };
    let m = canvas_ops::layer_rotate_matrix(b, clockwise);
    move_by_matrix(doc, layer, b, m)
}

// ---- the whole canvas ----

/// Text and guides use their content bounds, independently of the selection.
fn transform_placement(
    doc: &mut Document,
    layer: LayerId,
    matrix: impl FnOnce((i32, i32, i32, i32)) -> [f64; 6],
) -> Option<Result<Revert>> {
    let l = doc.layer(layer).ok()?;
    let guide_center = l
        .pers
        .as_ref()
        .map(|r| r.offset)
        .or_else(|| l.symm.as_ref().map(|r| r.center));
    let bounds = if let Some(t) = &l.text {
        crate::text::bounds(t)
    } else if let Some([x, y]) = guide_center {
        // Use a one-pixel box around the ruler origin for perspective and symmetry
        // ruler layers.
        Some([x - 0.5, y - 0.5, x + 0.5, y + 0.5])
    } else if let Some(g) = &l.grid {
        g.lines()
            .iter()
            .flat_map(|l| [l.a, l.b])
            .fold(None::<[f64; 4]>, |b, [x, y]| {
                Some(match b {
                    None => [x, y, x, y],
                    Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
                })
            })
    } else {
        return None;
    };
    let Some([x0, y0, x1, y1]) = bounds else {
        return Some(Ok(no_change()));
    };
    let m = matrix((
        x0.floor() as i32,
        y0.floor() as i32,
        x1.ceil() as i32,
        y1.ceil() as i32,
    ));
    Some(if let Some(t) = &l.text {
        t.transformed(m)
            .ok_or_else(|| invalid("invalid transformed text"))
            .and_then(|t| super::text::replace(doc, layer, t))
    } else if let Some([x, y]) = guide_center {
        // Preserve fractional origins even though the raster bounds are integers.
        let [xx, xy, _, yx, yy, _] = m;
        let m = [xx, xy, x - xx * x - xy * y, yx, yy, y - yx * x - yy * y];
        if let Some(r) = &l.symm {
            r.transformed(m)
                .ok_or_else(|| invalid("invalid transformed symmetry ruler"))
                .and_then(|r| super::persgrid::set_symmetry(doc, layer, r))
        } else {
            l.pers
                .as_ref()
                .and_then(|r| r.transformed(m))
                .ok_or_else(|| invalid("invalid transformed perspective ruler"))
                .and_then(|r| super::persgrid::set_ruler(doc, layer, r))
        }
    } else {
        let next = l.grid.as_ref().and_then(|g| g.transformed(m));
        next.ok_or_else(|| invalid("invalid transformed perspective grid"))
            .and_then(|g| super::persgrid::set(doc, layer, g))
    })
}

struct Placement {
    layer: LayerId,
    text: Option<Arc<crate::text::TextLayer>>,
    pers: Option<Arc<crate::persruler::PerspectiveRuler>>,
    symm: Option<Arc<crate::symmruler::SymmetryRuler>>,
    grid: Option<Arc<crate::persgrid::PerspectiveGrid>>,
}

/// Validate every placement before any pixels, masks or dimensions change.
fn prepare_placements(doc: &Document, m: [f64; 6]) -> Result<Vec<Placement>> {
    doc.walk()
        .into_iter()
        .filter(|l| l.text.is_some() || l.grid.is_some() || l.pers.is_some() || l.symm.is_some())
        .map(|l| {
            Ok(Placement {
                layer: l.id,
                text: l
                    .text
                    .as_ref()
                    .map(|t| {
                        t.transformed(m)
                            .map(Arc::new)
                            .ok_or_else(|| invalid("invalid transformed text"))
                    })
                    .transpose()?,
                symm: l
                    .symm
                    .as_ref()
                    .map(|r| {
                        r.transformed(m)
                            .map(Arc::new)
                            .ok_or_else(|| invalid("invalid transformed symmetry ruler"))
                    })
                    .transpose()?,
                pers: l
                    .pers
                    .as_ref()
                    .map(|r| {
                        r.transformed(m)
                            .map(Arc::new)
                            .ok_or_else(|| invalid("invalid transformed perspective ruler"))
                    })
                    .transpose()?,
                grid: l
                    .grid
                    .as_ref()
                    .map(|g| {
                        g.transformed(m)
                            .map(Arc::new)
                            .ok_or_else(|| invalid("invalid transformed perspective grid"))
                    })
                    .transpose()?,
            })
        })
        .collect()
}

/// Give every raster layer new tiles (`f` of its old ones), every mask new
/// values (`g` of its old ones; folders' masks too) and the canvas a new
/// size; the selection is removed, as in GrazySAI. One revert restores all.
fn replace_canvas(
    doc: &mut Document,
    width: u32,
    height: u32,
    m: [f64; 6],
    f: impl Fn(&Tiles) -> Tiles,
    g: impl Fn(&Mask) -> Mask,
) -> Result<Revert> {
    let placements = prepare_placements(doc, m)?;
    let mut layers = Vec::new();
    let mut masks = Vec::new();
    doc.for_each_layer_mut(|l| {
        if !l.is_folder() {
            let new = f(&l.tiles);
            layers.push((l.id, std::mem::replace(&mut l.tiles, new)));
        }
        if let Some(m) = l.mask.as_mut() {
            let new = g(&m.hide);
            masks.push((l.id, std::mem::replace(&mut m.hide, Arc::new(new))));
        }
    });
    let revert = Revert::Canvas {
        width: doc.width,
        height: doc.height,
        layers,
        masks,
        selection: std::mem::replace(&mut doc.selection, Arc::new(Mask::new())),
    };
    doc.width = width;
    doc.height = height;
    let mut all = vec![revert];
    all.extend(super::pen::canvas_lines(doc, m));
    for p in placements {
        let l = doc
            .layer_mut(p.layer)
            .expect("placement layer was validated");
        if let Some(text) = p.text {
            l.tiles = crate::text::render(&text, (width, height));
            all.push(Revert::Text {
                layer: p.layer,
                text: l.text.replace(text),
            });
        }
        if let Some(r) = p.symm {
            all.push(Revert::SymmetryRuler {
                layer: p.layer,
                ruler: l.symm.replace(r),
            });
        }
        if let Some(r) = p.pers {
            all.push(Revert::PerspectiveRuler {
                layer: p.layer,
                ruler: l.pers.replace(r),
            });
        }
        if let Some(grid) = p.grid {
            all.push(Revert::Grid {
                layer: p.layer,
                grid: l.grid.replace(grid),
            });
        }
    }
    Ok(Revert::Group(all))
}

pub(super) fn flip_canvas(doc: &mut Document, horizontal: bool) -> Result<Revert> {
    let (w, h) = (doc.width, doc.height);
    let m = canvas_ops::layer_flip_matrix((0, 0, w as i32, h as i32), horizontal);
    replace_canvas(
        doc,
        w,
        h,
        m,
        |t| canvas_ops::flip(t, w, h, horizontal),
        |m| canvas_ops::remap_mask(m, canvas_ops::flip_map(w, h, horizontal)),
    )
}

pub(super) fn rotate_canvas_90(doc: &mut Document, clockwise: bool) -> Result<Revert> {
    let (w, h) = (doc.width, doc.height);
    // Pixel boundary coordinates: clockwise (x, y) -> (h - y, x).
    let m = if clockwise {
        [0.0, -1.0, f64::from(h), 1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0, -1.0, 0.0, f64::from(w)]
    };
    replace_canvas(
        doc,
        h,
        w,
        m,
        |t| canvas_ops::rotate90(t, w, h, clockwise),
        |m| canvas_ops::remap_mask(m, canvas_ops::rotate_map(w, h, clockwise)),
    )
}

pub(super) fn resize_canvas(
    doc: &mut Document,
    width: u32,
    height: u32,
    anchor: Anchor,
) -> Result<Revert> {
    check_canvas_size(width, height)?;
    let (dx, dy) = canvas_ops::anchor_offset(doc.width, doc.height, width, height, anchor.grid());
    reframe_canvas(doc, width, height, dx, dy)
}

impl Document {
    /// Add the signed shifts of both edges on each axis to the canvas dimensions.
    pub fn extended_canvas_size(
        &self,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    ) -> Option<(u32, u32)> {
        self.checked_extended_size(left, top, right, bottom).ok()
    }

    /// Validate signed edges before narrowing the sums to pixel dimensions.
    fn checked_extended_size(
        &self,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    ) -> Result<(u32, u32)> {
        // SAI 2 accepts edge shifts from -999999 to 999999 pixels, inclusive.
        if [left, top, right, bottom]
            .iter()
            .any(|&edge| edge.unsigned_abs() > 999_999)
        {
            return Err(crate::Notice::EdgeShiftTooLarge { max: 999_999 }.into());
        }
        let side = |original: u32, a: i32, b: i32| {
            let result = i64::from(original) + i64::from(a) + i64::from(b);
            u32::try_from(result).unwrap_or(0)
        };
        let w = side(self.width, left, right);
        let h = side(self.height, top, bottom);
        check_canvas_size(w, h)?;
        Ok((w, h))
    }
}

pub(super) fn extend_canvas(
    doc: &mut Document,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> Result<Revert> {
    let (width, height) = doc.checked_extended_size(left, top, right, bottom)?;
    if [left, top, right, bottom] == [0; 4] {
        return Ok(Revert::Group(Vec::new()));
    }
    reframe_canvas(doc, width, height, left, top)
}

// SAI op 9 translates all layers by the negative selection origin.
// Sumi clips mask samples to the canvas before measuring those bounds.
pub(super) fn trim_canvas(doc: &mut Document) -> Result<Revert> {
    let (x0, y0, x1, y1) = doc
        .selection
        .bounds_in(0, 0, doc.width as i32, doc.height as i32)
        .ok_or_else(|| invalid("trim needs a selection inside the canvas"))?;
    reframe_canvas(doc, (x1 - x0) as u32, (y1 - y0) as u32, -x0, -y0)
}

pub(super) fn set_canvas_print(
    doc: &mut Document,
    print: super::PrintSettings,
    size: Option<super::CanvasSizing>,
) -> Result<Revert> {
    // Preserve raw header values (including unknown units) unless explicitly edited.
    let resolution = if let Some(dpi) = print.dpi {
        let fixed = (dpi / 2.54 * 65536.0).round();
        if !dpi.is_finite() || dpi > 25400.0 || fixed < 1.0 {
            return Err(invalid(
                "print resolution must be positive and at most 25400 dpi",
            ));
        }
        fixed as u32
    } else {
        doc.resolution
    };
    let mut flags = doc.file_extra.flags;
    if let Some(unit) = print.unit {
        flags[0] = unit as u8;
    }
    if let Some(unit) = print.dpi_unit {
        flags[1] = unit as u8;
    }
    // No resampling when the pixel dimensions are unchanged.
    // Validate metadata before the fallible geometry operation, then swap both.
    let geometry = match size {
        Some(super::CanvasSizing::Resize {
            width,
            height,
            anchor,
        }) => Some(resize_canvas(doc, width, height, anchor)?),
        Some(super::CanvasSizing::Resample {
            width,
            height,
            mode,
        }) => Some(resample_canvas(doc, width, height, mode)?),
        None => None,
    };
    let metadata = Revert::Print {
        resolution: std::mem::replace(&mut doc.resolution, resolution),
        flags: std::mem::replace(&mut doc.file_extra.flags, flags),
    };
    Ok(match geometry {
        Some(revert) => Revert::Group(vec![revert, metadata]),
        None => metadata,
    })
}

fn reframe_canvas(doc: &mut Document, width: u32, height: u32, dx: i32, dy: i32) -> Result<Revert> {
    // SAI moves editable text with the other layers. The exact origin update
    // in its kind-7 callbacks is unconfirmed; sumi uses the same translation.
    replace_canvas(
        doc,
        width,
        height,
        [1.0, 0.0, f64::from(dx), 0.0, 1.0, f64::from(dy)],
        |t| canvas_ops::reframe(t, width, height, dx, dy),
        |m| canvas_ops::reframe_mask(m, width, height, dx, dy),
    )
}

pub(super) fn resample_canvas(
    doc: &mut Document,
    width: u32,
    height: u32,
    mode: Mode,
) -> Result<Revert> {
    check_canvas_size(width, height)?;
    let (w, h) = (doc.width, doc.height);
    let (sx, sy) = (
        f64::from(width) / f64::from(w),
        f64::from(height) / f64::from(h),
    );
    let layers = doc.walk();
    let stored_tiles: usize = layers
        .iter()
        .map(|l| l.tiles.len() + l.mask.as_ref().map_or(0, |m| m.hide.tiles.len()))
        .sum();
    if stored_tiles > 0 {
        // A single output sample can still span a very large source window
        // during extreme reduction, even though resizing proceeds in blocks.
        let kernel_span = |src: u32, scale: f64| {
            let samples = if mode == Mode::Nearest {
                1.0
            } else {
                (2.0 * mode.support() / scale.min(1.0)).ceil() + 2.0
            };
            src.min((samples as u32).max(1024))
        };
        check_work_area(kernel_span(w, sx), kernel_span(h, sy))?;
        // During magnification a single painted source tile can expand into
        // a dense output. Bound the estimated materialized part, leaving
        // room for interpolation across tile edges.
        if (sx > 1.0 || sy > 1.0) && u64::from(width) * u64::from(height) > MAX_TRANSFORM_AREA {
            let span = |scale: f64, limit: u32| {
                u64::from(
                    limit.min(((TILE as f64 + 2.0 * mode.support()) * scale).ceil() as u32 + 2),
                )
            };
            let projected = span(sx, width) * span(sy, height);
            if (stored_tiles as u64).saturating_mul(projected) > MAX_TRANSFORM_AREA {
                return Err(crate::Notice::OutOfMemory(crate::notice::Memory::Resample).into());
            }
        }
    }
    // Validate sizes before the shared canvas path mutates any state. Its
    // revert captures the original text and tiles; install the resampled text
    // afterwards so the other canvas operations keep their placement rules.
    let texts = doc
        .walk()
        .into_iter()
        .filter_map(|l| l.text.as_ref().map(|t| (l.id, t)))
        .map(|(id, t)| {
            t.resampled(sx, sy)
                .filter(|t| crate::text::fits(&t.runs))
                .map(|t| (id, Arc::new(t)))
                .ok_or_else(|| invalid("invalid resampled text size or transform"))
        })
        .collect::<Result<Vec<_>>>()?;
    let revert = replace_canvas(
        doc,
        width,
        height,
        [sx, 0.0, 0.0, 0.0, sy, 0.0],
        |t| canvas_ops::resample(t, w, h, width, height, mode),
        |m| canvas_ops::resample_mask(m, w, h, width, height, mode),
    )?;
    for (id, text) in texts {
        let l = doc.layer_mut(id).expect("text layer was validated");
        l.tiles = crate::text::render(&text, (width, height));
        l.text = Some(text);
    }
    Ok(revert)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::pixel;

    fn put(t: &mut Tiles, x: i32, y: i32, p: [f32; 4]) {
        t.entry(crate::tile::tile_key(x, y))
            .or_insert_with(Tile::transparent)
            .set(
                x.rem_euclid(TILE_I32) as usize,
                y.rem_euclid(TILE_I32) as usize,
                p,
            );
    }

    /// The sparse flip / rotation equals the ported transform with nearest
    /// sampling, including pixels beyond the canvas edge and odd sizes.
    #[test]
    fn sparse_flip_and_rotate_match_the_transform() {
        let mut t = Tiles::new();
        let mut v = 1u32;
        for (x, y) in [
            (0, 0),
            (299, 0),
            (5, 199),
            (150, 77),
            (-3, 20),
            (310, 250),
            (260, 5),
        ] {
            v += 1;
            put(&mut t, x, y, [0.0, 0.1 * (v % 7) as f32, 0.2, 1.0]);
        }
        let none = Mask::new();
        let (w, h) = (301, 203);
        let mut cases = Vec::new();
        for horizontal in [true, false] {
            cases.push(canvas_ops::layer_flip_matrix((0, 0, w, h), horizontal));
        }
        let b = content_bounds(&t).unwrap();
        for cw in [true, false] {
            cases.push(canvas_ops::layer_rotate_matrix(b, cw));
        }
        for m in cases {
            let sparse = remap_by_matrix(&t, m);
            let dense = transform::transform_pixels(&t, &none, m, Mode::Nearest).tiles;
            assert_eq!(sparse, dense, "{m:?}");
        }
        assert_eq!(
            pixel(
                &remap_by_matrix(&t, canvas_ops::layer_flip_matrix((0, 0, w, h), true)),
                300,
                0
            )[3],
            1.0
        );
    }

    #[test]
    fn polygon_clipping_keeps_the_inside() {
        let p = [[-50.0, -50.0], [150.0, 10.0], [20.0, 300.0]];
        let c = clip_polygon(&p, -1.0, -1.0, 101.0, 101.0);
        assert!(
            c.iter()
                .all(|q| (-1.0..=101.0).contains(&q[0]) && (-1.0..=101.0).contains(&q[1]))
        );
        let (mut a, mut b) = (polygon_aa(&p, true), polygon_aa(&c, true));
        crop_to_canvas(&mut a, 100, 100);
        crop_to_canvas(&mut b, 100, 100);
        for y in 0..100 {
            for x in 0..100 {
                assert!((a.get(x, y) - b.get(x, y)).abs() < 1e-4, "({x}, {y})");
            }
        }
    }
}
