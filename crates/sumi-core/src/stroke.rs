//! The stroke engine: a chain of brush dabs along the pen path, painted the
//! way PaintTool SAI 2 paints them.
//!
//! Ported from GrazySAI (`crates/paint-core/src/stroke.rs`, with the stroke
//! commit from `document.rs` / `layer.rs`, commit 0dece6f, MIT License,
//! Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md. Left out of
//! this port: mirror/radial symmetry, scatter, bristle, grain/paper and
//! image tips, binary and effect tools, linework layers
//! and "preserve opacity".
//!
//! **Selections** limit the stroke as in GrazySAI / SAI: a pixel changes by
//! its selected amount, `result = original + (new - original) * amount`.
//! Plain tools apply it when the coverage goes onto the layer; mixing tools
//! apply it to every dab (and to the watercolor blur share), so paint that
//! cannot land outside the selection is never picked up again by later
//! dabs either. Because the limit is part of the builder, the live preview
//! still equals the committed stroke.
//!
//! **Plain tools** (pencil, airbrush, eraser). While the pen is down the
//! stroke accumulates *coverage* in its own mask. Dabs land on it like
//! translucent layers; each dab's opacity is solved so that along the
//! stroke axis they add up to the brush density ([`crate::dab`]). There is
//! no cap at the density: as in SAI 2 (2024-08-14), every dab is plain
//! "over" compositing, `cov += (1 - cov) * a`. Going back and forth over the
//! same spot within one stroke keeps darkening it, like lifting the pen and
//! painting again. (GrazySAI capped each dab at its density; sumi did too
//! until 2026-11-15.) The mask is composited onto the original layer tiles.
//!
//! **Mixing tools** (brush, watercolor, marker) paint batches of dabs
//! straight onto a working copy of the layer tiles, with a paint color mixed
//! from the brush color and the canvas under the batch ([`crate::mix`]).
//!
//! **Layer masks** ([`StrokeBuilder::on_mask`]): as in GrazySAI, every tool
//! lays plain coverage, and each mask value moves towards a target (from
//! the brush color's darkness; 0 for the eraser) by the coverage. The
//! builder then yields replacement mask tiles instead of pixel tiles.
//!
//! Either way the builder's output is a set of replacement tiles for the
//! layer ([`StrokeBuilder::tiles`]), which is both the live preview and —
//! once [`StrokeBuilder::finish`] has run — exactly what committing the
//! stroke writes. Points are processed one at a time with no dependence on
//! when the caller looks at the result, so replaying the same points gives
//! the same pixels.
//!
//! Layers store pixels on SAI's 15-bit grid ([`crate::tile`]); the
//! engine computes in `f32` and keeps GrazySAI's integer grids where they
//! matter for matching SAI: stroke coverage is accumulated in `u16` steps of
//! 1/32768, and mixing tools round pixels to 1/32768 as they lay them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::brush::{Bristle, BrushParams, ShapeKind, StrokePoint, ToolKind};
use crate::dab::{Dab, DabInput, step_factor};
use crate::document::StrokePreview;
use crate::error::{Error, Result};
use crate::grain::{DabGrain, Grain};
use crate::layer::{Layer, LayerId, Target};
#[cfg(test)]
use crate::mix::box_blur;
use crate::mix::{MixParams, Mixer, Sample, batch_dabs, water_blur_level};
use crate::scatter::{AngleControl, ScatterParams, Stamp};
use crate::selection::{Mask, limit};
use crate::symmetry::{Image, Symmetry};
use crate::tile::{Px, TILE, TILE_I32, Tile, TileKey, expand, keep_alpha, quantize, tile_key};

/// Full coverage in the stroke mask (and the pixel grid of mixing tools).
const ONE: u32 = 1 << 15;

#[inline]
fn index_of(x: i32, y: i32) -> usize {
    y.rem_euclid(TILE_I32) as usize * TILE + x.rem_euclid(TILE_I32) as usize
}

mod binary;
mod bristle;
mod effect;
mod mask;
mod mixing;
mod placed;
mod placement;
mod render;
mod scatter;
mod shape;

use bristle::{Hairs, hair_diameter};
use mask::{
    Area, MaskMap, add_to_hard_mask, coverage_into_mask, mask_into_tile, new_mask_tile,
    refuse_mask_effect,
};
use mixing::{Canvas, lay_batch};
use placed::Placed;
use placement::{Chain, Pending};
use shape::{Shape, StampDab};

pub(crate) use mask::color_mask_value;
pub use mask::mask_target;
pub use render::{Rendered, render, render_limited, render_target};

#[derive(Clone, Copy)]
enum SelectionCoverage {
    Empty,
    Full,
    Partial,
}

impl SelectionCoverage {
    fn classify(tile: &[f32]) -> Self {
        if tile.iter().all(|&v| v == 0.0) {
            Self::Empty
        } else if tile.iter().all(|&v| v == 1.0) {
            Self::Full
        } else {
            Self::Partial
        }
    }
}

/// Builds a stroke point by point. The result is a set of replacement tiles
/// for the layer the stroke is drawn on.
pub struct StrokeBuilder {
    brush: BrushParams,
    mix: Option<MixParams>,
    clip: (i32, i32),
    /// Plain tools: stroke coverage, 0..=ONE.
    mask: MaskMap,
    /// Hardest step from 20 px: maximum of the dabs' "hard" shapes
    /// (0..=16384).
    hard_mask: MaskMap,
    last: Option<StrokePoint>,
    /// Distance travelled since the last dab.
    carry: f32,
    /// Dabs asked for so far, up to [`MAX_STROKE_DABS`].
    walked: u32,
    /// Plain tools: dabs not yet laid into the coverage.
    queued: Vec<Placed>,
    /// Mixing and effect tools: one chain per symmetry image.
    chains: Vec<Chain>,
    // Scratch pixels carry no brush state. All symmetry images use them
    // sequentially, so a stroke needs just one workspace of the relevant kind.
    water: Option<Box<mixing::WaterBuffers>>,
    effect: Option<Box<effect::Buffers>>,
    /// Every dab is repeated at the symmetry's images.
    symmetry: Option<Symmetry>,
    /// The brush shape and texture (looked up on the first point, which
    /// brings the layer whose paper a texture may use).
    grain: Option<Grain>,
    grain_ready: bool,
    /// Bristle shape: the tuft positions, and their state in this stroke.
    bristle: Option<Arc<Vec<(f32, f32)>>>,
    hairs: Option<Hairs>,
    /// Binary tools: the last grid point a dab went to.
    bin_prev: Option<(f64, f64)>,
    /// Scatter: the picture, the stroke seed (from its first point), the
    /// number of steps so far and the stroke direction.
    stamp: Option<Arc<Stamp>>,
    stamp_mips: Vec<Arc<Stamp>>,
    scatter_seed: Option<u64>,
    dab_count: u64,
    heading: f32,
    selection_base: Option<Arc<Mask>>,
    /// Replacement tiles for the layer.
    tiles: HashMap<TileKey, Tile>,
    dirty: HashSet<TileKey>,
    /// The selection that limits the stroke (`None` = no selection).
    selection: Option<Arc<Mask>>,
    // Classify only tiles reached by plain dabs. The Arc keeps their
    // values fixed until with_selection replaces it.
    selection_coverage: HashMap<TileKey, SelectionCoverage>,
    /// A stroke on the layer mask: the mask value the stroke moves towards
    /// (see [`mask_target`]).
    mask_target: Option<f32>,
    /// Replacement tiles for the layer mask (a stroke on the mask).
    mask_tiles: HashMap<TileKey, Box<[f32]>>,
    /// Drawing a 钢笔图层 line (see [`Self::linework`]).
    linework: bool,
    /// The density of the next dabs, instead of the brush's by pressure
    /// (a pen line's second pressure value, see [`Self::set_density`]).
    density_override: Option<f32>,
}

/// Most dabs one straight piece between two points may take.
///
/// The way to the next point is walked in steps of 0.05 px or more, counted
/// from the last point in `f32`, wherever the canvas is. Without a bound a
/// point far away costs minutes, and from 2^20 px on the smallest step no
/// longer changes the position at all, so the walk never ended: one short
/// request stopped the program for good. 2^20 dabs still cross the largest
/// canvas (100000 px) corner to corner in steps of 0.14 px.
const MAX_SEGMENT_DABS: u32 = 1 << 20;

/// Most dabs a whole stroke may take. Many pieces, each within
/// [`MAX_SEGMENT_DABS`], still add up to hours when they lead far away, as
/// curve interpolation makes of a single distant point. At the finest usual
/// step of 0.25 px this is a line of 8 million pixels, half an hour of drawing
/// at 5000 px a second without lifting the pen.
const MAX_STROKE_DABS: u32 = 1 << 25;

fn stroke_too_long() -> Error {
    Error::Invalid("the stroke is too long for this brush, keep its points near the canvas".into())
}

fn segment_too_long(len: f32) -> Error {
    Error::Invalid(format!(
        "two neighbouring stroke points are {len:.0} px apart: too long for this brush, \
         keep the points near the canvas"
    ))
}

impl StrokeBuilder {
    pub fn new(brush: BrushParams, width: u32, height: u32) -> Result<Self> {
        brush.validate()?;
        Ok(StrokeBuilder {
            mix: brush.mix(),
            brush,
            clip: (width as i32, height as i32),
            mask: MaskMap::default(),
            hard_mask: MaskMap::default(),
            last: None,
            carry: 0.0,
            walked: 0,
            queued: Vec::new(),
            chains: vec![Chain::default()],
            water: None,
            effect: None,
            symmetry: None,
            grain: None,
            grain_ready: false,
            bristle: None,
            hairs: None,
            bin_prev: None,
            stamp: None,
            stamp_mips: Vec::new(),
            scatter_seed: None,
            dab_count: 0,
            heading: 0.0,
            selection_base: None,
            tiles: HashMap::new(),
            dirty: HashSet::new(),
            selection: None,
            selection_coverage: HashMap::new(),
            mask_target: None,
            mask_tiles: HashMap::new(),
            linework: false,
            density_override: None,
        })
    }

    /// Repeat every dab at the images of a symmetry ruler, as one stroke:
    /// plain tools lay all images into the same coverage (where images
    /// overlap they composite like a stroke crossing itself), mixing tools
    /// mix each image on its own.
    pub fn with_symmetry(mut self, symmetry: Option<Symmetry>) -> Self {
        self.symmetry = symmetry.map(Symmetry::normalized);
        self
    }

    /// Limit the stroke to a selection (an empty mask means no selection).
    pub fn with_selection(mut self, selection: Arc<Mask>) -> Self {
        self.selection_coverage.clear();
        self.selection = (!selection.tiles.is_empty()).then_some(selection);
        self
    }

    /// A builder for a stroke on `doc`: its canvas size and its current
    /// selection. Use this so the preview matches what
    /// [`crate::Command::Stroke`] commits.
    pub fn for_document(brush: BrushParams, doc: &crate::Document) -> Result<Self> {
        Ok(Self::new(brush, doc.width, doc.height)?.with_selection(doc.selection_arc()))
    }

    /// [`Self::for_document`] for a stroke on the layer's pixels or on its
    /// mask (see [`Self::on_mask`]).
    pub fn for_target(brush: BrushParams, doc: &crate::Document, target: Target) -> Result<Self> {
        let b = Self::for_document(brush, doc)?;
        Ok(match target {
            Target::Pixels => b,
            Target::Mask => {
                refuse_mask_effect(&b.brush)?;
                b.on_mask()
            }
            Target::Selection => b.on_selection(doc.selection_arc()),
        })
    }

    /// Paint on the layer's mask instead of its pixels, as GrazySAI does:
    /// every tool lays plain coverage (no paint mixing), and the mask value
    /// moves towards [`mask_target`] by the coverage — dark colors hide,
    /// light colors reveal, the eraser reveals.
    pub fn on_mask(mut self) -> Self {
        self.mix = None;
        self.mask_target = Some(mask_target(&self.brush));
        self
    }

    /// Paint coverage into the selection; mixing and effect kinds act as
    /// plain paint here. Layer pixels, locks and brush color are ignored.
    pub fn on_selection(mut self, selection: Arc<Mask>) -> Self {
        self.mix = None;
        self.mask_target = Some(if self.brush.erases() { 0.0 } else { 1.0 });
        self.selection = None;
        self.selection_base = Some(selection);
        self
    }

    pub fn brush(&self) -> &BrushParams {
        &self.brush
    }

    /// A line of a 钢笔图层: the hardest step keeps its anti-aliased edge
    /// (GrazySAI: SAI's linework renderer has no flat dabs).
    pub fn linework(mut self) -> Self {
        self.linework = true;
        self
    }

    /// Paint the next points with this density (0..=1) whatever the
    /// pressure; `None` goes back to the brush's own. Pen lines carry a
    /// density pressure apart from the width pressure.
    pub fn set_density(&mut self, density: Option<f32>) {
        self.density_override = density.map(|d| d.clamp(0.0, 1.0));
    }

    /// The stroke's version of every pixel tile it changed so far. Tiles may
    /// be fully transparent (erased); committing drops those. Empty for a
    /// stroke on the mask.
    pub fn tiles(&self) -> &HashMap<TileKey, Tile> {
        &self.tiles
    }

    pub fn into_tiles(self) -> HashMap<TileKey, Tile> {
        self.tiles
    }

    /// A stroke on the mask: its version of every mask tile it changed so
    /// far (empty for a stroke on the pixels).
    pub fn mask_tiles(&self) -> &HashMap<TileKey, Box<[f32]>> {
        &self.mask_tiles
    }

    /// The stroke so far, to show on `layer` without changing the document.
    pub fn preview(&self, layer: LayerId) -> StrokePreview<'_> {
        StrokePreview {
            layer,
            tiles: &self.tiles,
            mask: &self.mask_tiles,
        }
    }

    /// Tiles whose content changed since the last call.
    pub fn take_dirty(&mut self) -> HashSet<TileKey> {
        std::mem::take(&mut self.dirty)
    }

    /// Refuse a whole recorded stroke at once when it cannot stay within
    /// [`MAX_STROKE_DABS`], instead of after painting that many. Call it after
    /// the first [`Self::push`], which loads what the step depends on. It
    /// reckons with the coarsest step, so it never refuses a stroke that
    /// could be drawn live.
    pub(crate) fn check_stroke(&self, points: &[StrokePoint]) -> Result<()> {
        let length: f64 = points
            .windows(2)
            .map(|w| {
                let d = |a: f32, b: f32| f64::from(b) - f64::from(a);
                d(w[0].x, w[1].x).hypot(d(w[0].y, w[1].y))
            })
            .sum();
        // No step is shorter than 0.05 px (as in `check_segment`). Points that
        // are not numbers get their own message from `push`.
        if !length.is_finite() || length <= f64::from(MAX_STROKE_DABS) * 0.05 {
            return Ok(());
        }
        let coarsest = points
            .iter()
            .map(|p| self.step_at(p.pressure.clamp(0.0, 1.0)))
            .fold(0.0f32, f32::max);
        if length / f64::from(coarsest) > f64::from(MAX_STROKE_DABS) {
            return Err(stroke_too_long());
        }
        Ok(())
    }

    /// Refuse a straight piece that would take more than
    /// [`MAX_SEGMENT_DABS`] steps, before any of them is made.
    fn check_segment(&self, prev: StrokePoint, p: StrokePoint, len: f32) -> Result<()> {
        // No step is shorter than 0.05 px, so ordinary pieces are cleared
        // without asking for the step, which costs a look at the dab.
        if len <= MAX_SEGMENT_DABS as f32 * 0.05 {
            return Ok(());
        }
        // The step follows the pressure, which runs evenly from one end to
        // the other: the finer end gives the most dabs. An overflowed,
        // infinite length is caught here too.
        let step = self.step_at(prev.pressure).min(self.step_at(p.pressure));
        if len / step <= MAX_SEGMENT_DABS as f32 {
            return Ok(());
        }
        Err(segment_too_long(len))
    }

    /// Extend the stroke to `p`, or refuse it (points that are not numbers,
    /// or so far away that the way there cannot be walked) without painting.
    /// `layer` is the layer being painted, as it
    /// was before the stroke (it must not change during the stroke).
    pub fn push(&mut self, layer: &Layer, p: StrokePoint) -> Result<()> {
        if !(p.x.is_finite()
            && p.y.is_finite()
            && p.pressure.is_finite()
            && p.tip_angle.is_none_or(f32::is_finite))
        {
            return Err(Error::Invalid(
                "stroke points must be finite numbers".into(),
            ));
        }
        let p = StrokePoint {
            pressure: p.pressure.clamp(0.0, 1.0),
            ..p
        };
        if !self.grain_ready {
            self.grain = Grain::new(&self.brush, layer);
            self.bristle = self
                .brush
                .shape
                .as_ref()
                .filter(|s| s.kind == ShapeKind::Bristle && !self.brush.tool.binary())
                .and_then(|s| crate::texture::bristle(&s.name));
            self.stamp = self
                .brush
                .scatter
                .as_ref()
                .and_then(|sc| {
                    let kind = if self.brush.tool == ToolKind::Scatter {
                        crate::texture::Kind::Scatter
                    } else if self.brush.details.image_shape {
                        crate::texture::Kind::BrushShape
                    } else {
                        return None;
                    };
                    crate::texture::texture(kind, &sc.shape)
                })
                .map(|t| Arc::new(Stamp::from_texture(&t)));
            if self
                .brush
                .scatter
                .as_ref()
                .is_some_and(|sc| sc.high_quality)
                && let Some(mut level) = self.stamp.clone()
            {
                while level.width.max(level.height) > 2 {
                    level = Arc::new(level.half());
                    self.stamp_mips.push(Arc::clone(&level));
                }
            }
            self.grain_ready = true;
        }
        let binary = self.brush.tool.binary();
        let mut last = p;
        match self.last {
            None => self.dab(p),
            Some(prev) => {
                let (dx, dy) = (p.x - prev.x, p.y - prev.y);
                let len = (dx * dx + dy * dy).sqrt();
                self.check_segment(prev, p, len)?;
                if len > 0.0 {
                    self.heading = dy.atan2(dx);
                }
                // Binary tools, as SAI (checked live by GrazySAI): the path
                // is walked up to 1 px before the current point and the rest
                // goes with the next segment, so the pixel where the pen
                // lifts is not painted.
                let end = if binary { len - 1.0 } else { len };
                // A pen standing still makes no dabs, but its new pressure is
                // remembered.
                if end > 0.0 {
                    let mut pos = 0.0;
                    let mut pressure = prev.pressure;
                    let mut dabs = 0u32;
                    loop {
                        // the step may have shrunk (pressure dropped) — then
                        // the next dab comes right away
                        let need = (self.step_at(pressure) - self.carry).max(0.0);
                        if pos + need > end {
                            self.carry += end - pos;
                            break;
                        }
                        // `check_segment` looks at the two ends only; this
                        // makes sure that the loop ends in any case
                        dabs += 1;
                        if dabs > MAX_SEGMENT_DABS {
                            return Err(segment_too_long(len));
                        }
                        self.walked += 1;
                        if self.walked > MAX_STROKE_DABS {
                            self.walked = MAX_STROKE_DABS;
                            return Err(stroke_too_long());
                        }
                        pos += need;
                        let t = pos / len;
                        pressure = prev.pressure + (p.pressure - prev.pressure) * t;
                        self.dab(StrokePoint {
                            x: prev.x + dx * t,
                            y: prev.y + dy * t,
                            pressure,
                            tip_angle: prev.tip_angle_at(p, t),
                        });
                        self.carry = 0.0;
                    }
                    if end < len {
                        let t = end / len;
                        last = StrokePoint {
                            x: prev.x + dx * t,
                            y: prev.y + dy * t,
                            pressure: prev.pressure + (p.pressure - prev.pressure) * t,
                            tip_angle: prev.tip_angle_at(p, t),
                        };
                    }
                } else if binary {
                    // not even 1 px yet: keep the previous point
                    last = StrokePoint {
                        pressure: p.pressure,
                        tip_angle: p.tip_angle,
                        ..prev
                    };
                }
            }
        }
        self.last = Some(last);
        self.paint(layer, false);
        Ok(())
    }

    /// Whether this builder paints a layer's pixels exactly as
    /// [`render_target`] does for [`Target::Pixels`] with these arguments:
    /// the same brush, canvas size, selection and symmetry, and none of the
    /// other modes (mask, selection, pen line, density override).
    pub(crate) fn paints_pixels_as(
        &self,
        brush: &BrushParams,
        (width, height): (u32, u32),
        selection: &Arc<Mask>,
        symmetry: Option<Symmetry>,
    ) -> bool {
        let same_selection = match &self.selection {
            Some(s) => Arc::ptr_eq(s, selection),
            None => selection.tiles.is_empty(),
        };
        self.brush == *brush
            && self.mix == brush.mix()
            && self.clip == (width as i32, height as i32)
            && same_selection
            && self.symmetry == symmetry.map(Symmetry::normalized)
            && self.mask_target.is_none()
            && self.selection_base.is_none()
            && !self.linework
            && self.density_override.is_none()
    }

    /// The pen lifted: paint what mixing tools still hold back (the last,
    /// incomplete batch). After this, [`Self::tiles`] is the final stroke.
    pub fn finish(&mut self, layer: &Layer) {
        self.paint(layer, true);
    }

    fn paint(&mut self, layer: &Layer, finish: bool) {
        if self.is_effect() {
            self.paint_effect(layer);
        } else if self.is_scatter() {
            self.paint_scatter(layer);
        } else if self.mix.is_some() {
            self.paint_mixed(layer, finish);
        } else {
            // Each output pixel is a function of the untouched layer pixel and
            // the stroke coverage, so only the area the new dabs reached is
            // computed again; the rest of the replacement tile is current.
            let touched = self.flush_dabs();
            for (key, area) in touched {
                // A missing tile in an active selection is all zero. A
                // full tile multiplies coverage by exactly one, so it can
                // use the same compositor as a stroke with no selection.
                // Keep accumulating dabs above even on excluded tiles.
                let sel = if let Some(selection) = &self.selection {
                    let Some(values) = selection.tile(key) else {
                        continue;
                    };
                    match self
                        .selection_coverage
                        .entry(key)
                        .or_insert_with(|| SelectionCoverage::classify(values))
                    {
                        SelectionCoverage::Empty => continue,
                        SelectionCoverage::Full => None,
                        SelectionCoverage::Partial => Some(values),
                    }
                } else {
                    None
                };
                let Some(cover) = self.mask.tiles.get(&key) else {
                    continue;
                };
                if let Some(target) = self.mask_target {
                    let base = if let Some(selection) = &self.selection_base {
                        selection.tile(key)
                    } else {
                        layer.mask.as_ref().and_then(|m| m.hide.tile(key))
                    };
                    let tile = self.mask_tiles.entry(key).or_insert_with(|| {
                        base.map_or_else(|| vec![0.0; TILE * TILE].into_boxed_slice(), Box::from)
                    });
                    coverage_into_mask(tile, base, cover, target, sel, area);
                    self.dirty.insert(key);
                    continue;
                }
                let base = layer.tiles.get(&key);
                let tile = self
                    .tiles
                    .entry(key)
                    .or_insert_with(|| base.cloned().unwrap_or_else(Tile::transparent));
                mask_into_tile(
                    tile,
                    base,
                    cover,
                    &self.brush,
                    layer.props.locks.alpha,
                    sel,
                    area,
                );
                self.dirty.insert(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn pt(x: f32, y: f32) -> StrokePoint {
        StrokePoint {
            x,
            y,
            pressure: 1.0,
            tip_angle: None,
        }
    }

    #[test]
    fn selected_push_matches_per_pixel_limits_across_revisits() {
        let mut layer = Layer::new(1, "base");
        layer
            .tiles
            .insert((0, 0), Tile::filled([0.2, 0.3, 0.1, 0.4]));
        let mut selection = crate::selection::rect(0., 0., 367.25, 256.);
        // Also cover an explicitly stored zero tile and an absent tile.
        selection.tile_mut((2, 0));
        let selection = Arc::new(selection);
        for tool in [ToolKind::Pencil, ToolKind::Eraser, ToolKind::Binary] {
            let brush = BrushParams {
                size: 150.,
                ..tool.preset()
            };
            let mut actual = StrokeBuilder::new(brush.clone(), 1024, 256).unwrap();
            let mut reference = StrokeBuilder::new(brush, 1024, 256).unwrap();
            for sel in [
                selection.clone(),
                Arc::new(crate::selection::rect(12., 0., 1024., 256.)),
            ] {
                actual = actual.with_selection(sel.clone());
                reference = reference.with_selection(sel.clone());
                // Force the original path for every nonempty tile, even
                // if all limits are one. Include the missing fourth tile.
                for tx in 0..4 {
                    let key = (tx, 0);
                    let limits = sel.limit_tile(key).unwrap();
                    let kind = if limits.iter().all(|&v| v == 0.0) {
                        SelectionCoverage::Empty
                    } else {
                        SelectionCoverage::Partial
                    };
                    reference.selection_coverage.insert(key, kind);
                }
                for x in [65., 245., 325., 813., 220.] {
                    actual.push(&layer, pt(x, 103.25)).unwrap();
                    reference.push(&layer, pt(x, 103.25)).unwrap();
                    assert_eq!(actual.take_dirty(), reference.take_dirty());
                    assert_eq!(actual.tiles, reference.tiles);
                    assert!(!actual.tiles.contains_key(&(3, 0)) || sel.tile((3, 0)).is_some());
                }
            }
        }
    }

    pub(super) fn paint(
        layer: &mut Layer,
        brush: &BrushParams,
        pts: &[StrokePoint],
        w: u32,
        h: u32,
    ) {
        for (k, t) in render(layer, brush, pts, w, h).unwrap() {
            layer.tiles.insert(k, t);
        }
        layer.prune();
    }
}
