//! A tile's composite as a short program for the GPU: the same decisions as
//! `render_layers` (which layers show, clipping groups, folders, pass-through
//! folders, masks, the stroke preview), written out as operations on a
//! per-pixel stack, so a shader only does the arithmetic.
//!
//! A raster layer with a water fringe, binary color or paper becomes an
//! [`Effected`] source: the caller works its pixels out on the CPU (the
//! same code as the CPU composite) and hands them to the shader like any
//! other tile. Paper on a folder changes the folder's composite, so it is
//! an operation ([`Op::Paper`]) with the texture's values as a source.
//! Folders nested too deeply make the tile unsupported; the caller
//! composites it on the CPU.
//!
//! With a [`StrokeCache`] (one layer previewed while the rest stays as it
//! is), each level on the way to that layer starts from its kept "below"
//! ([`Op::Load`] of a [`KeptSource`]) and ends with its kept "above" (one
//! image as a Normal layer, or a map of the backdrop, [`Op::Map`]); only the
//! live part is composited each time, as on the CPU.

use super::cache::{Incoming, KeptAbove};
use super::{
    Document, Rcx, Scratch, StrokeCache, StrokePreview, apply_effects, layer_content, mask_tile,
    paper_tile, pixel_tile, touches,
};
use crate::blend::BlendMode;
use crate::layer::{Fringe, Layer, LayerId};
use crate::tile::{Px, TILE, Tile, TileKey};
use std::sync::Arc;

/// How deep folders may nest in a program (the shader's stack size): more
/// than a valid document uses (`super::MAX_DEPTH` levels below the top).
pub const PROGRAM_DEPTH: usize = 12;

/// Where a source's values come from.
#[derive(Clone, Copy, Debug)]
pub enum SourceData<'a> {
    /// A layer's pixel tile (or the stroke preview's).
    Pixels(&'a Tile),
    /// A layer mask's values (0 shows, 1 hides).
    Mask(&'a [f32]),
    /// A raster layer's pixels with its effects, worked out on demand.
    Effected(Effected<'a>),
    /// A folder's paper texture over the tile (values 0..=255).
    Paper(PaperSource<'a>),
    /// A composite kept by a stroke cache.
    Kept(KeptSource<'a>),
}

/// What an atlas slot of a layer holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    /// Pixels (with effects or not).
    Pixels,
    Mask,
    Paper,
    /// A stroke cache's kept composite around the live part of a level
    /// (`part` as [`StrokeCache::kept`]).
    Kept {
        level: u8,
        part: u8,
    },
}

/// A composite kept by a [`StrokeCache`] (made while the program was).
#[derive(Clone, Copy)]
pub struct KeptSource<'a> {
    pub cache: &'a StrokeCache,
    pub level: u8,
    /// As [`StrokeCache::kept`]: 0 below, 1 the image above, 2 to 4 the
    /// parts of a map above (stored offset, see `cache::MAP_OFFSET`).
    pub part: u8,
    key: TileKey,
}

impl std::fmt::Debug for KeptSource<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptSource")
            .field("cache", &self.cache.id())
            .field("level", &self.level)
            .field("part", &self.part)
            .finish()
    }
}

impl KeptSource<'_> {
    /// The pixels, premultiplied (for a map part, its numbers).
    pub fn pixels(&self) -> Arc<[Px]> {
        self.cache
            .kept(usize::from(self.level), self.key, self.part)
    }

    /// A part of a map rather than pixels.
    pub fn is_map(&self) -> bool {
        self.part >= 2
    }
}

/// A paper texture's values over one tile ([`super::paper_tile`], cached).
#[derive(Clone, Copy, Debug)]
pub struct PaperSource<'a> {
    pub name: &'a str,
    pub scale: u16,
    key: TileKey,
}

impl PaperSource<'_> {
    /// The values, row by row (`None` once the texture is gone).
    pub fn values(&self) -> Option<Arc<[u8]>> {
        paper_tile(self.name, self.scale, self.key)
    }
}

/// A raster layer's pixel tile with its water fringe, binary color and
/// paper applied (before its mask): `layer_source` without the mask.
#[derive(Clone, Copy)]
pub struct Effected<'a> {
    layer: &'a Layer,
    key: TileKey,
    preview: Option<&'a StrokePreview<'a>>,
    fx: u8,
    size: (i32, i32),
}

impl std::fmt::Debug for Effected<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Effected")
            .field("layer", &self.layer.id)
            .field("key", &self.key)
            .finish()
    }
}

/// Everything an [`Effected`] tile depends on besides its pixel tiles.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectSettings {
    fringe: Option<Fringe>,
    binary: Option<u32>,
    /// Name, scale and strength.
    paper: Option<(String, u16, u16)>,
    fx: u8,
    size: (i32, i32),
    /// Asset folders changed (a paper texture may have appeared).
    textures: u64,
}

impl<'a> Effected<'a> {
    fn cx(&self) -> Rcx<'a> {
        Rcx {
            preview: self.preview,
            fx: self.fx,
            size: self.size,
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        }
    }

    fn fringe_applies(&self) -> bool {
        self.layer
            .props
            .fringe
            .as_ref()
            .is_some_and(|f| f.strength > 0)
    }

    /// The pixel tiles the result is made from, row by row around the tile
    /// (a water fringe looks across tile edges; without one only the
    /// middle one is used). Same tiles and settings, same result.
    pub fn tiles(&self) -> [Option<&'a Tile>; 9] {
        let cx = self.cx();
        let mut out = [None; 9];
        for (i, slot) in out.iter_mut().enumerate() {
            if i == 4 || self.fringe_applies() {
                let (dx, dy) = (i as i32 % 3 - 1, i as i32 / 3 - 1);
                *slot = pixel_tile(self.layer, (self.key.0 + dx, self.key.1 + dy), &cx);
            }
        }
        out
    }

    pub fn settings(&self) -> EffectSettings {
        let p = &self.layer.props;
        EffectSettings {
            fringe: p.fringe.clone().filter(|f| f.strength > 0),
            binary: p.binary.as_ref().map(|b| b.threshold),
            paper: paper_applies(self.layer)
                .then(|| {
                    p.paper
                        .as_ref()
                        .map(|t| (t.name.clone(), t.scale, t.strength))
                })
                .flatten(),
            fx: self.fx,
            size: self.size,
            textures: crate::texture::generation(),
        }
    }

    /// The pixels, premultiplied. Color may end up above alpha (as in the
    /// CPU composite, which uses them as they are).
    pub fn pixels(&self) -> Vec<Px> {
        self.with_pixels(<[Px]>::to_vec)
    }

    /// Lends [`Self::pixels`] to `f` from the pooled scratch buffer they are
    /// worked out in, so a caller that converts them needs no copy.
    pub fn with_pixels<R>(&self, f: impl FnOnce(&[Px]) -> R) -> R {
        let cx = self.cx();
        let mut buf = layer_content(self.layer, self.key, &cx)
            .unwrap_or_else(|| Scratch::zeroed(TILE * TILE));
        apply_effects(self.layer, self.key, &cx, &mut buf);
        f(&buf)
    }
}

/// A tile the program reads, identified by its layer and kind (a layer's
/// pixels and its mask are separate sources).
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    pub layer: LayerId,
    pub data: SourceData<'a>,
}

impl Source<'_> {
    pub fn kind(&self) -> SourceKind {
        match self.data {
            SourceData::Pixels(_) | SourceData::Effected(_) => SourceKind::Pixels,
            SourceData::Mask(_) => SourceKind::Mask,
            SourceData::Paper(_) => SourceKind::Paper,
            SourceData::Kept(k) => SourceKind::Kept {
                level: k.level,
                part: k.part,
            },
        }
    }
}

/// One step; sources are indices into [`TileProgram::sources`]. `dst` is
/// the composite so far, `S` the source being built for a clipping group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// A plain raster layer: `dst = composite(dst, src)`.
    Layer {
        src: u32,
        mode: BlendMode,
        opacity: f32,
    },
    /// `S = src × (1 − mask)`.
    Src { src: u32, mask: Option<u32> },
    /// A clipping layer onto `S` (the base color taken as opaque, its
    /// alpha kept).
    Clip {
        src: u32,
        mask: Option<u32>,
        mode: BlendMode,
        opacity: f32,
    },
    /// `dst = composite(dst, S)`.
    Blend { mode: BlendMode, opacity: f32 },
    /// Keep `(dst, S)`; `dst` starts transparent (a folder's content).
    PushClear,
    /// Keep `(dst, S)`; `dst` goes on as it is (a pass-through folder).
    PushCopy,
    /// The folder's content × (1 − mask) becomes `S`; `dst` comes back.
    PopSrc { mask: Option<u32> },
    /// The folder's content × (1 − mask) clips onto the `S` that comes
    /// back with `dst`.
    PopClip {
        mask: Option<u32>,
        mode: BlendMode,
        opacity: f32,
    },
    /// Pass-through end: `dst = kept + (dst − kept) × k × (1 − mask)`.
    PopPass { k: f32, mask: Option<u32> },
    /// A folder's paper on its content: `texture::apply` with the values
    /// in `src`, `strength` 0..=100 and the document's effect color `fx`.
    Paper { src: u32, strength: u16, fx: u8 },
    /// `dst = src` (a kept composite of everything so far).
    Load { src: u32 },
    /// A kept map of the layers above: `color' = p·color + q·alpha + r`,
    /// `alpha' = u·alpha + 1 − u`, its numbers in three sources (parts 2 to
    /// 4 of [`StrokeCache::kept`]).
    Map { src: [u32; 3] },
}

/// A tile's composite, to run over the document's paper.
#[derive(Debug, Default)]
pub struct TileProgram<'a> {
    pub ops: Vec<Op>,
    pub sources: Vec<Source<'a>>,
    /// The deepest folder nesting used.
    pub depth: usize,
}

/// Why a tile has no program.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Unsupported {
    #[error("folders nest deeper than {PROGRAM_DEPTH}")]
    TooDeep,
}

struct Gen<'a, 'c> {
    key: TileKey,
    cx: &'c Rcx<'a>,
    program: TileProgram<'a>,
    depth: usize,
    cache: Option<&'a StrokeCache>,
    /// What the next cached level starts from (`None`: not known, because
    /// something before it was not kept).
    incoming: Option<Incoming>,
}

/// The layer's paper changes its pixels when composited (any kind of
/// layer, as in `apply_effects`).
fn paper_applies(l: &Layer) -> bool {
    l.props.paper.as_ref().is_some_and(|p| p.strength > 0)
}

fn has_effect(l: &Layer) -> bool {
    !l.is_folder()
        && (l.props.fringe.as_ref().is_some_and(|f| f.strength > 0) || l.props.binary.is_some())
}

/// What a source is used for.
#[derive(Clone, Copy)]
enum Role {
    Base,
    Clip { mode: BlendMode, opacity: f32 },
}

impl<'a> Gen<'a, '_> {
    fn add(&mut self, layer: LayerId, data: SourceData<'a>) -> u32 {
        self.program.sources.push(Source { layer, data });
        (self.program.sources.len() - 1) as u32
    }

    fn mask(&mut self, layer: &'a Layer) -> Option<u32> {
        mask_tile(layer, self.key, self.cx).map(|m| self.add(layer.id, SourceData::Mask(m)))
    }

    fn push(&mut self, op: Op) -> Result<(), Unsupported> {
        self.depth += 1;
        if self.depth > PROGRAM_DEPTH {
            return Err(Unsupported::TooDeep);
        }
        self.program.depth = self.program.depth.max(self.depth);
        self.program.ops.push(op);
        Ok(())
    }

    fn pop(&mut self, op: Op) {
        self.depth -= 1;
        self.program.ops.push(op);
    }

    /// `render_group`.
    fn layers(&mut self, layers: &'a [Layer]) -> Result<(), Unsupported> {
        if let Some(c) = self.cache
            && let Some(level) = c.level_of(layers)
        {
            return self.level(c, level, layers);
        }
        self.plain(layers)
    }

    /// `cache::render_level`: the kept "below", the live part, what lies
    /// between it and the kept part, the kept "above".
    fn level(
        &mut self,
        c: &'a StrokeCache,
        level: usize,
        layers: &'a [Layer],
    ) -> Result<(), Unsupported> {
        let ((a, e), kept, _) = c.plan(level);
        let key = self.key;
        let kept_source = |part| {
            SourceData::Kept(KeptSource {
                cache: c,
                level: level as u8,
                part,
                key,
            })
        };
        let mut backdrop = self.incoming.take();
        if a > 0 {
            let below = backdrop
                .as_ref()
                .and_then(|b| c.kept_below(level, key, &layers[..a], b, self.cx));
            match below {
                Some(px) => {
                    let src = self.add(c.layer(), kept_source(0));
                    self.program.ops.push(Op::Load { src });
                    backdrop = Some(Incoming::Pixels(px));
                }
                None => {
                    self.plain(&layers[..a])?;
                    backdrop = None;
                }
            }
        }
        // the folder on the way down starts from this backdrop when it is a
        // pass-through folder of its own, from nothing otherwise
        let base = &layers[a];
        self.incoming = if base.is_folder() && base.props.pass_through {
            backdrop
        } else {
            Some(Incoming::Fill([0.0; 4]))
        };
        self.plain(&layers[a..e])?;
        self.plain(&layers[e..kept])?;
        let rest = &layers[kept..];
        if rest.is_empty() {
            return Ok(());
        }
        match c.kept_above(level, key, rest, self.cx) {
            Some(KeptAbove::Nothing) => {}
            Some(KeptAbove::Over) => {
                let src = self.add(c.layer(), kept_source(1));
                self.program.ops.push(Op::Layer {
                    src,
                    mode: BlendMode::Normal,
                    opacity: 1.0,
                });
            }
            Some(KeptAbove::Map) => {
                let src = [2, 3, 4].map(|part| self.add(c.layer(), kept_source(part)));
                self.program.ops.push(Op::Map { src });
            }
            None => self.plain(rest)?,
        }
        Ok(())
    }

    /// `render_layers`.
    fn plain(&mut self, layers: &'a [Layer]) -> Result<(), Unsupported> {
        let (key, cx) = (self.key, self.cx);
        for (i, end) in super::cache::groups(layers, 0) {
            let base = &layers[i];
            let clips = &layers[i + 1..end];
            if !base.props.visible || base.props.opacity <= 0.0 {
                continue;
            }
            if base.is_folder() && base.props.pass_through {
                if !touches(base, key, cx) {
                    continue;
                }
                self.push(Op::PushCopy)?;
                self.layers(base.children())?;
                let mask = self.mask(base);
                self.pop(Op::PopPass {
                    k: base.props.opacity.clamp(0.0, 1.0),
                    mask,
                });
                continue;
            }
            let (mode, opacity) = (base.props.blend, base.props.opacity);
            if clips.is_empty()
                && !base.is_folder()
                && base.props.paper.is_none()
                && base.props.fringe.is_none()
                && base.props.binary.is_none()
                && mask_tile(base, key, cx).is_none()
            {
                let Some(tile) = pixel_tile(base, key, cx) else {
                    continue;
                };
                let src = self.add(base.id, SourceData::Pixels(tile));
                self.program.ops.push(Op::Layer { src, mode, opacity });
                continue;
            }
            if !self.source(base, Role::Base)? {
                continue;
            }
            for clip in clips
                .iter()
                .filter(|c| c.props.visible && c.props.opacity > 0.0)
            {
                self.source(
                    clip,
                    Role::Clip {
                        mode: clip.props.blend,
                        opacity: clip.props.opacity,
                    },
                )?;
            }
            self.program.ops.push(Op::Blend { mode, opacity });
        }
        Ok(())
    }

    /// `layer_source` (and `group_source`'s clipping step): false when the
    /// layer has nothing at this tile.
    fn source(&mut self, layer: &'a Layer, role: Role) -> Result<bool, Unsupported> {
        let (key, cx) = (self.key, self.cx);
        if layer.grid.is_some() || layer.symm.is_some() {
            return Ok(false);
        }
        match &layer.children {
            Some(children) => {
                if !children
                    .iter()
                    .any(|c| c.props.visible && touches(c, key, cx))
                {
                    return Ok(false);
                }
                // `apply_effects` on a folder: only the paper (and nothing
                // where the texture is not found)
                let paper = layer
                    .props
                    .paper
                    .as_ref()
                    .filter(|_| paper_applies(layer))
                    .filter(|p| paper_tile(&p.name, p.scale, key).is_some());
                self.push(Op::PushClear)?;
                self.layers(children)?;
                if let Some(p) = paper {
                    let src = self.add(
                        layer.id,
                        SourceData::Paper(PaperSource {
                            name: &p.name,
                            scale: p.scale,
                            key,
                        }),
                    );
                    self.program.ops.push(Op::Paper {
                        src,
                        strength: p.strength,
                        fx: cx.fx,
                    });
                }
                let mask = self.mask(layer);
                self.pop(match role {
                    Role::Base => Op::PopSrc { mask },
                    Role::Clip { mode, opacity } => Op::PopClip {
                        mask,
                        mode,
                        opacity,
                    },
                });
            }
            None => {
                let Some(tile) = pixel_tile(layer, key, cx) else {
                    return Ok(false);
                };
                let data = if has_effect(layer) || paper_applies(layer) {
                    SourceData::Effected(Effected {
                        layer,
                        key,
                        preview: cx.preview,
                        fx: cx.fx,
                        size: cx.size,
                    })
                } else {
                    SourceData::Pixels(tile)
                };
                let src = self.add(layer.id, data);
                let mask = self.mask(layer);
                self.program.ops.push(match role {
                    Role::Base => Op::Src { src, mask },
                    Role::Clip { mode, opacity } => Op::Clip {
                        src,
                        mask,
                        mode,
                        opacity,
                    },
                });
            }
        }
        Ok(true)
    }
}

impl Document {
    /// The program that composites tile `key` (with the stroke preview),
    /// to run over [`Self::paper_color`]. See the module docs.
    pub fn tile_program<'a>(
        &'a self,
        key: TileKey,
        preview: Option<&'a StrokePreview<'a>>,
    ) -> Result<TileProgram<'a>, Unsupported> {
        let cx = Rcx {
            preview,
            fx: self.paper_fx(),
            size: (self.width as i32, self.height as i32),
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        };
        let mut g = Gen {
            key,
            cx: &cx,
            program: TileProgram::default(),
            depth: 0,
            cache: None,
            incoming: None,
        };
        g.layers(&self.layers)?;
        Ok(g.program)
    }

    /// [`Self::tile_program`] through `cache` (made from this very document
    /// for the previewed layer): the composites it keeps are made on the
    /// way, on the calling thread.
    pub fn tile_program_cached<'a>(
        &'a self,
        key: TileKey,
        preview: Option<&'a StrokePreview<'a>>,
        cache: &'a StrokeCache,
    ) -> Result<TileProgram<'a>, Unsupported> {
        if cache.needs_plain(self) {
            return self.tile_program(key, preview);
        }
        let cx = Rcx {
            preview,
            fx: self.paper_fx(),
            size: (self.width as i32, self.height as i32),
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        };
        let mut g = Gen {
            key,
            cx: &cx,
            program: TileProgram::default(),
            depth: 0,
            cache: Some(cache),
            incoming: Some(Incoming::Fill(self.paper())),
        };
        g.layers(&self.layers)?;
        Ok(g.program)
    }

    /// Make what `cache` keeps for `keys` (on all cores), so programs made
    /// next only look it up.
    pub fn prepare_kept(
        &self,
        keys: &[TileKey],
        preview: Option<&StrokePreview<'_>>,
        cache: &StrokeCache,
    ) {
        super::par_tiles(keys, |key, _| {
            let _ = self.tile_program_cached(key, preview, cache);
        });
    }

    /// Build the programs for a batch, preparing cached composites on all
    /// cores. Callers can inspect and then submit these same instructions.
    pub fn tile_programs<'a>(
        &'a self,
        keys: &[TileKey],
        preview: Option<&'a StrokePreview<'a>>,
        cache: Option<&'a StrokeCache>,
    ) -> Result<Vec<TileProgram<'a>>, Unsupported> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        match cache {
            Some(c) => super::par_tiles(keys, |key, _| self.tile_program_cached(key, preview, c))
                .into_iter()
                .collect(),
            None => keys
                .iter()
                .map(|&key| self.tile_program(key, preview))
                .collect(),
        }
    }

    /// What the composite starts from: the paper color, premultiplied
    /// (transparent without paper).
    pub fn paper_color(&self) -> crate::tile::Px {
        self.paper()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::composite;
    use crate::layer::LayerMask;
    use crate::tile::{Px, TILE, expand};
    use crate::{Color, Document};

    /// The program run on the CPU (what the shader does).
    fn run(p: &TileProgram<'_>, paper: Px) -> Vec<Px> {
        let effected: Vec<Option<Vec<Px>>> = p
            .sources
            .iter()
            .map(|s| match s.data {
                SourceData::Effected(e) => Some(e.pixels()),
                SourceData::Paper(t) => {
                    Some(t.values().unwrap().iter().map(|&g| [g as f32; 4]).collect())
                }
                SourceData::Kept(k) => Some(k.pixels().to_vec()),
                _ => None,
            })
            .collect();
        (0..TILE * TILE)
            .map(|i| {
                let load = |s: u32| match p.sources[s as usize].data {
                    SourceData::Pixels(t) => expand(t.raw()[i]),
                    SourceData::Mask(m) => [m[i]; 4],
                    SourceData::Effected(_) | SourceData::Paper(_) | SourceData::Kept(_) => {
                        effected[s as usize].as_ref().unwrap()[i]
                    }
                };
                let masked = |px: Px, mask: Option<u32>| match mask {
                    Some(m) => {
                        let v = load(m)[0];
                        if v > 0.0 {
                            let k = 1.0 - v.min(1.0);
                            px.map(|c| c * k)
                        } else {
                            px
                        }
                    }
                    None => px,
                };
                let clip = |b: Px, t: Px, mode, op| {
                    if b[3] <= 0.0 || t[3] <= 0.0 {
                        return b;
                    }
                    let a = b[3];
                    let m = composite(mode, [b[0] / a, b[1] / a, b[2] / a, 1.0], t, op);
                    [m[0] * a, m[1] * a, m[2] * a, a]
                };
                let (mut dst, mut s) = (paper, [0.0; 4]);
                let mut stack = Vec::new();
                for op in &p.ops {
                    match *op {
                        Op::Layer { src, mode, opacity } => {
                            dst = composite(mode, dst, load(src), opacity)
                        }
                        Op::Src { src, mask } => s = masked(load(src), mask),
                        Op::Clip {
                            src,
                            mask,
                            mode,
                            opacity,
                        } => s = clip(s, masked(load(src), mask), mode, opacity),
                        Op::Blend { mode, opacity } => dst = composite(mode, dst, s, opacity),
                        Op::PushClear => {
                            stack.push((dst, s));
                            dst = [0.0; 4];
                        }
                        Op::PushCopy => stack.push((dst, s)),
                        Op::PopSrc { mask } => {
                            let t = masked(dst, mask);
                            (dst, _) = stack.pop().unwrap();
                            s = t;
                        }
                        Op::PopClip {
                            mask,
                            mode,
                            opacity,
                        } => {
                            let t = masked(dst, mask);
                            (dst, s) = stack.pop().unwrap();
                            s = clip(s, t, mode, opacity);
                        }
                        Op::Paper { src, strength, fx } => {
                            let mut px = [dst];
                            let g = load(src)[0] as u8;
                            crate::texture::apply(&mut px, &[g], strength, fx);
                            dst = px[0];
                        }
                        Op::Load { src } => dst = load(src),
                        Op::Map { src } => {
                            let [a, b, c] = src.map(load);
                            let al = dst[3];
                            dst = [
                                a[0] * dst[0] + a[3] * al + b[2],
                                a[1] * dst[1] + b[0] * al + b[3],
                                a[2] * dst[2] + b[1] * al + c[0],
                                c[1] * al + (1.0 - c[1]),
                            ];
                        }
                        Op::PopPass { k, mask } => {
                            let (kept, ks) = stack.pop().unwrap();
                            let hide = mask.map_or(0.0, |m| load(m)[0]);
                            let k = if hide > 0.0 {
                                k * (1.0 - hide.min(1.0))
                            } else {
                                k
                            };
                            s = ks;
                            for c in 0..4 {
                                dst[c] = kept[c] + (dst[c] - kept[c]) * k;
                            }
                        }
                    }
                }
                dst
            })
            .collect()
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn unit(&mut self) -> f32 {
            (self.next() % 1001) as f32 / 1000.0
        }
    }

    fn tile(rng: &mut Rng) -> Tile {
        let mut t = Tile::transparent();
        let c = [rng.unit(), rng.unit(), rng.unit()];
        for (j, px) in t.raw_mut().iter_mut().enumerate() {
            let a = match j % 7 {
                0 => 0.0,
                1 => 1.0,
                _ => ((j * 37 % 251) as f32 / 250.0 + rng.unit() * 0.1).min(1.0),
            };
            *px = crate::tile::quantize([c[0] * a, c[1] * a, c[2] * a, a]);
        }
        t
    }

    fn layer(id: LayerId, rng: &mut Rng, keys: &[TileKey]) -> Layer {
        let mut l = Layer::new(id, "r");
        l.props.blend = BlendMode::MENU[rng.next() as usize % BlendMode::MENU.len()];
        l.props.opacity = if rng.next().is_multiple_of(9) {
            0.0
        } else {
            0.3 + rng.unit() * 0.7
        };
        l.props.visible = !rng.next().is_multiple_of(10);
        l.props.clipping = rng.next().is_multiple_of(4);
        for &k in keys {
            if !rng.next().is_multiple_of(3) {
                l.tiles.insert(k, tile(rng));
            }
        }
        if rng.next().is_multiple_of(5) {
            let mut m = LayerMask::default();
            for &k in keys {
                let v = m.hide_mut().tile_mut(k);
                for (j, x) in v.iter_mut().enumerate() {
                    *x = (j % 509) as f32 / 400.0;
                }
            }
            l.mask = Some(m);
        }
        match rng.next() % 8 {
            0 => {
                l.props.fringe = Some(crate::layer::Fringe {
                    kind: "watr".into(),
                    width: 1 + (rng.next() % 15) as u16,
                    strength: (rng.next() % 101) as u16,
                })
            }
            1 => {
                l.props.binary = Some(crate::layer::BinaryColor {
                    threshold: rng.next() % 101,
                    extra: 0,
                })
            }
            // a paper texture, if SAI's are installed here
            2 => {
                if let Some(name) = crate::texture::names(crate::texture::Kind::Paper).first() {
                    l.props.paper = Some(crate::layer::PaperTexture {
                        name: name.clone(),
                        strength: 1 + (rng.next() % 100) as u16,
                        scale: 50 + (rng.next() % 200) as u16,
                        flag: 0,
                    });
                }
            }
            _ => {}
        }
        l
    }

    /// A random tree: raster layers, normal and pass-through folders,
    /// clipping, masks, every blend mode, hidden and 0 % layers, water
    /// fringes, binary color, paper.
    fn tree(rng: &mut Rng, next: &mut LayerId, depth: usize, keys: &[TileKey]) -> Vec<Layer> {
        let n = 2 + rng.next() as usize % 5;
        (0..n)
            .map(|_| {
                *next += 1;
                let mut l = layer(*next, rng, keys);
                if depth < 3 && rng.next().is_multiple_of(4) {
                    l.tiles.clear();
                    // paper on a folder stays (it needs SAI's textures here)
                    l.children = Some(tree(rng, next, depth + 1, keys));
                    l.props.pass_through = rng.next().is_multiple_of(2);
                }
                l
            })
            .collect()
    }

    /// The program run on the CPU gives the composite, for random trees.
    #[test]
    fn program_matches_the_composite() {
        // the random effects read SAI's paper textures
        let _roots = crate::texture::ROOT_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let keys = [(0, 0), (1, 0)];
        let mut fx = 0;
        for seed in 1..60u64 {
            let mut rng = Rng(seed * 7919);
            let mut doc = Document::new(400, 200, (seed % 2 == 0).then_some(Color::WHITE)).unwrap();
            let mut next = 1;
            doc.layers = tree(&mut rng, &mut next, 0, &keys);
            // every 效果颜色 (it changes how fringes and paper work)
            doc.effect_color = [
                crate::document::EffectColor::Normal,
                crate::document::EffectColor::Vivid,
                crate::document::EffectColor::Deep,
                crate::document::EffectColor::Multiply,
                crate::document::EffectColor::Ver1,
            ][seed as usize % 5];
            for key in keys {
                let p = doc.tile_program(key, None).unwrap();
                fx += p
                    .sources
                    .iter()
                    .filter(|s| matches!(s.data, SourceData::Effected(_)))
                    .count();
                let got = run(&p, doc.paper_color());
                let mut want = vec![[0.0; 4]; TILE * TILE];
                doc.composite_tile(key, None, &mut want);
                let worst = got
                    .iter()
                    .zip(&want)
                    .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                    .fold(0.0f32, f32::max);
                assert!(worst < 1e-5, "seed {seed} tile {key:?}: {worst}");
            }
        }
        assert!(fx > 20, "{fx} layers with effects");
    }

    /// Through a stroke cache the program gives the composite too, for
    /// every raster layer of random trees, with a preview on it.
    #[test]
    fn cached_program_matches_the_composite() {
        let _roots = crate::texture::ROOT_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let keys = [(0, 0), (1, 0)];
        let (mut loads, mut overs, mut maps) = (0, 0, 0);
        for seed in 1..25u64 {
            let mut rng = Rng(seed * 104_729);
            let mut doc = Document::new(400, 200, (seed % 2 == 0).then_some(Color::WHITE)).unwrap();
            let mut next = 1;
            doc.layers = tree(&mut rng, &mut next, 0, &keys);
            // every third tree all Normal: what lies above is kept as one image
            fn normal(layers: &mut [Layer]) {
                for l in layers {
                    l.props.blend = BlendMode::Normal;
                    l.props.pass_through = false;
                    if let Some(c) = &mut l.children {
                        normal(c);
                    }
                }
            }
            // every third other tree only linear modes: kept as a map
            fn linear(layers: &mut [Layer], rng: &mut Rng) {
                const LINEAR: [BlendMode; 5] = [
                    BlendMode::Normal,
                    BlendMode::Multiply,
                    BlendMode::Screen,
                    BlendMode::Exclusion,
                    BlendMode::HardLight,
                ];
                for l in layers {
                    l.props.blend = LINEAR[rng.next() as usize % LINEAR.len()];
                    if let Some(c) = &mut l.children {
                        linear(c, rng);
                    }
                }
            }
            if seed % 3 == 0 {
                normal(&mut doc.layers);
            } else if seed % 3 == 1 {
                linear(&mut doc.layers, &mut rng);
            }
            let rasters: Vec<LayerId> = doc
                .walk()
                .iter()
                .filter(|l| !l.is_folder())
                .map(|l| l.id)
                .collect();
            // a few of them: the bottom, the top and one between
            let picks = [0, rasters.len() / 2, rasters.len() - 1];
            for &layer in picks.iter().map(|&i| &rasters[i]) {
                // the preview: other pixels on the layer
                let tiles: std::collections::HashMap<TileKey, Tile> =
                    keys.iter().map(|&k| (k, tile(&mut rng))).collect();
                let mask = std::collections::HashMap::new();
                let preview = StrokePreview {
                    layer,
                    tiles: &tiles,
                    mask: &mask,
                };
                let cache = doc.stroke_cache(layer).unwrap();
                doc.prepare_kept(&keys, Some(&preview), &cache);
                for key in keys {
                    let p = doc
                        .tile_program_cached(key, Some(&preview), &cache)
                        .unwrap();
                    for op in &p.ops {
                        match op {
                            Op::Load { .. } => loads += 1,
                            Op::Map { .. } => maps += 1,
                            Op::Layer { src, .. }
                                if matches!(p.sources[*src as usize].data, SourceData::Kept(_)) =>
                            {
                                overs += 1
                            }
                            _ => {}
                        }
                    }
                    let got = run(&p, doc.paper_color());
                    let mut want = vec![[0.0; 4]; TILE * TILE];
                    doc.composite_tile(key, Some(&preview), &mut want);
                    let worst = got
                        .iter()
                        .zip(&want)
                        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                        .fold(0.0f32, f32::max);
                    assert!(
                        worst < 1e-5,
                        "seed {seed} layer {layer} tile {key:?}: {worst}"
                    );
                }
            }
        }
        println!("{loads} loads, {overs} kept overs, {maps} kept maps");
        assert!(
            loads > 30 && overs > 15 && maps > 15,
            "{loads} loads, {overs} kept overs, {maps} kept maps"
        );
    }

    #[test]
    fn effects_are_programs_and_deep_folders_unsupported() {
        let mut doc = Document::new(64, 64, None).unwrap();
        let mut t = Tile::transparent();
        t.raw_mut()[0] = [100, 100, 100, 200];
        doc.layers[0].tiles.insert((0, 0), t.clone());
        doc.layers[0].props.binary = Some(crate::layer::BinaryColor {
            threshold: 50,
            extra: 0,
        });
        // a raster layer's effect is worked out on the CPU
        let p = doc.tile_program((0, 0), None).unwrap();
        assert!(matches!(p.sources[0].data, SourceData::Effected(_)));
        let mut f = Layer::new(40, "papered");
        f.children = Some(std::mem::take(&mut doc.layers));
        f.props.paper = Some(crate::layer::PaperTexture {
            name: "x".into(),
            strength: 50,
            scale: 100,
            flag: 0,
        });
        doc.layers = vec![f];
        // a folder's paper is an operation, left out when the texture is
        // not found (as the CPU composite leaves it out)
        let p = doc.tile_program((0, 0), None).unwrap();
        assert!(!p.ops.iter().any(|o| matches!(o, Op::Paper { .. })));
        let mut l = Layer::new(50, "deep");
        l.tiles.insert((0, 0), t);
        for i in 0..PROGRAM_DEPTH as u32 + 1 {
            let mut f = Layer::new(60 + i, "f");
            f.children = Some(vec![l]);
            l = f;
        }
        doc.layers = vec![l];
        assert_eq!(
            doc.tile_program((0, 0), None).unwrap_err(),
            Unsupported::TooDeep
        );
    }
}
