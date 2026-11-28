use super::{TextLayer, TextRun, fonts};
use crate::tile::{Px, TILE, Tile, TileKey, tile_key};
use ab_glyph::{Font, OutlinedGlyph, ScaleFont};
use std::collections::HashMap;

pub(super) struct Glyph {
    pub outline: OutlinedGlyph,
    baseline: f64,
    sideways: bool,
    italic: bool,
    color: crate::Color,
}
pub(super) struct Layout {
    pub glyphs: Vec<Glyph>,
    carets: Vec<[[f64; 2]; 2]>,
}

fn map(layer: &TextLayer, u: f64, v: f64) -> [f64; 2] {
    let [a, b, c, d] = layer.matrix;
    [
        layer.origin[0] + a * u + c * v,
        layer.origin[1] + b * u + d * v,
    ]
}

struct Character<'a> {
    glyph: ab_glyph::GlyphId,
    sideways: bool,
    run: &'a TextRun,
    face: Option<std::sync::Arc<fonts::Face>>,
    /// A hinted GDI outline in pixels (y up, origin on the baseline).
    native: Option<ab_glyph::Outline>,
    size: f32,
    ascent: f32,
    descent: f32,
    cell_width: f32,
    advance: f32,
    embolden: f32,
}

// SAI rotates outlines from Windows @ faces clockwise. Sumi approximates
// their orientation by code point when the font supplies no vertical form.
fn upright(ch: char) -> bool {
    matches!(ch as u32,
        0x1100..=0x11ff | 0x2e80..=0xa4cf | 0xac00..=0xd7af |
        0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff01..=0xff60 |
        0xffe0..=0xffe6 | 0x20000..=0x3ffff)
}

fn place_line(
    layer: &TextLayer,
    out: &mut Layout,
    chars: &[Character<'_>],
    offset: f32,
    current_size: f32,
) -> f32 {
    // SAI: independent maxima from the actual faces, no external leading.
    let ascent = chars.iter().map(|c| c.ascent).fold(0., f32::max);
    let descent = chars.iter().map(|c| c.descent).fold(0., f32::max);
    let width = if ascent + descent > 0. {
        ascent + descent
    } else {
        current_size
    };
    let caret = |pen: f32| {
        if layer.vertical {
            [
                map(layer, f64::from(-offset - width), f64::from(pen)),
                map(layer, f64::from(-offset), f64::from(pen)),
            ]
        } else {
            [
                map(layer, f64::from(pen), f64::from(offset)),
                map(layer, f64::from(pen), f64::from(offset + width)),
            ]
        }
    };
    let mut pen = 0.;
    for c in chars {
        out.carets.push(caret(pen));
        let sideways = c.sideways;
        let centre = -offset - width / 2.;
        let (x, y) = if sideways {
            // SAI: baseline x = column centre - size/2 + descent, with
            // the ascent side facing right. Rotate (u,v) to (-v,u) later.
            (pen, -(centre - c.size / 2. + c.descent))
        } else if layer.vertical {
            (centre - c.cell_width / 2., pen + c.ascent)
        } else {
            (pen, offset + ascent)
        };
        if let Some(outline) = &c.native {
            let position = ab_glyph::point(x, y);
            out.glyphs.push(Glyph {
                outline: OutlinedGlyph::new(
                    ab_glyph::GlyphId(0).with_scale_and_position(c.size, position),
                    outline.clone(),
                    ab_glyph::PxScaleFactor {
                        horizontal: 1.,
                        vertical: 1.,
                    },
                ),
                baseline: f64::from(position.y),
                sideways,
                // GDI already simulates bold and italic for hinted glyphs.
                italic: false,
                color: c.run.color,
            });
        } else if let Some(face) = &c.face {
            // Sumi approximation of GDI simulation: two copies separated
            // along the layout direction; source-over combines coverage as
            // 1 - (1-a)*(1-b). Real bold/italic faces need no simulation.
            for shift in std::iter::once(0.).chain((c.embolden > 0.).then_some(c.embolden)) {
                let position = if layer.vertical && !sideways {
                    ab_glyph::point(x, y + shift)
                } else {
                    ab_glyph::point(x + shift, y)
                };
                let g = c.glyph.with_scale_and_position(c.size, position);
                if c.size > 0.
                    && let Some(outline) = face.font.outline_glyph(g)
                {
                    out.glyphs.push(Glyph {
                        outline,
                        baseline: f64::from(position.y),
                        sideways,
                        italic: c.run.italic && !face.italic,
                        color: c.run.color,
                    });
                }
            }
        }
        pen += c.advance + c.embolden;
    }
    // This is the boundary before the newline, or the final text boundary.
    out.carets.push(caret(pen));
    width
}

/// Whether hinted outlines are available: SAI's hint path needs GDI's
/// TrueType hinting, so elsewhere the flag is kept but has no effect.
fn hinting(layer: &TextLayer) -> bool {
    cfg!(windows) && layer.hinted()
}

/// SAI 2 rounds the drawing translation to whole pixels when hinting.
/// Hinted advances and line metrics are integers, so glyph origins land
/// on the pixel grid.
fn placed(layer: &TextLayer) -> std::borrow::Cow<'_, TextLayer> {
    if hinting(layer) {
        let mut rounded = layer.clone();
        rounded.origin = layer.origin.map(f64::round);
        std::borrow::Cow::Owned(rounded)
    } else {
        std::borrow::Cow::Borrowed(layer)
    }
}

/// One run through GDI at SAI's rounded size; `None` when the font cannot be
/// created, so the run falls back to the unhinted path.
#[cfg(windows)]
fn hinted_run<'a>(
    layer: &TextLayer,
    run: &'a TextRun,
    size: f32,
) -> Option<Vec<Option<Character<'a>>>> {
    let height = size.round().max(1.);
    let font = super::gdi::Font::new(
        &run.font,
        run.bold,
        run.italic,
        layer.vertical,
        height as i32,
    )?;
    let mut fallback_fonts = HashMap::new();
    Some(
        run.text
            .chars()
            .map(|ch| {
                // Line breaks are handled by the caller.
                if ch < ' ' {
                    return None;
                }
                let selected = font
                    .glyph(ch)
                    .map(|g| (g, font.ascent, font.descent))
                    .or_else(|| {
                        let key = fonts::fallback_family(ch, run.bold, run.italic)?;
                        let face = fallback_fonts
                            .entry(key)
                            .or_insert_with_key(|(name, bold, italic)| {
                                super::gdi::Font::new(
                                    name,
                                    *bold,
                                    *italic,
                                    layer.vertical,
                                    height as i32,
                                )
                            })
                            .as_ref()?;
                        face.glyph(ch).map(|g| (g, face.ascent, face.descent))
                    });
                let (glyph, ascent, descent) = match selected {
                    Some((g, a, d)) => (Some(g), a, d),
                    None => (font.missing_glyph(), font.ascent, font.descent),
                };
                let advance = glyph.as_ref().map_or(0., |g| g.advance);
                Some(Character {
                    glyph: ab_glyph::GlyphId(0),
                    // SAI turns every outline of the @ face clockwise.
                    sideways: layer.vertical,
                    run,
                    face: None,
                    native: glyph.and_then(|g| g.outline),
                    size: height,
                    ascent,
                    descent,
                    cell_width: advance,
                    advance,
                    embolden: 0.,
                })
            })
            .collect(),
    )
}

#[cfg(not(windows))]
fn hinted_run<'a>(_: &TextLayer, _: &'a TextRun, _: f32) -> Option<Vec<Option<Character<'a>>>> {
    None
}

pub(super) fn layout(layer: &TextLayer) -> Layout {
    let mut out = Layout {
        glyphs: Vec::new(),
        carets: Vec::new(),
    };
    let mut chars = Vec::new();
    let mut offset = 0.;
    let mut size = 20.;
    let hinted = hinting(layer);
    for run in &layer.runs {
        // Invalid sizes cannot be passed to the outline rasterizer.
        size = if run.size.is_finite() && run.size > 0. {
            run.size.min(1000.)
        } else {
            0.
        };
        if hinted && let Some(native) = hinted_run(layer, run, size) {
            size = size.round().max(1.);
            for c in native {
                match c {
                    Some(c) => chars.push(c),
                    None => {
                        offset += place_line(layer, &mut out, &chars, offset, size);
                        chars.clear();
                    }
                }
            }
            continue;
        }
        let main = fonts::font(&run.font, run.bold, run.italic);
        for ch in run.text.chars() {
            // SAI treats every stream code below U+0020 as a line break.
            if ch < ' ' {
                offset += place_line(layer, &mut out, &chars, offset, size);
                chars.clear();
                continue;
            }
            let selected = main
                .as_ref()
                .filter(|f| f.font.glyph_id(ch).0 != 0)
                .cloned()
                .or_else(|| fonts::fallback(ch, run.bold, run.italic))
                .or_else(|| main.clone());
            let upright = layer.vertical && upright(ch);
            let base = selected
                .as_ref()
                .map_or(ab_glyph::GlyphId(0), |f| f.font.glyph_id(ch));
            // Dashes, quotation marks and ellipses outside the CJK blocks
            // can also have dedicated upright vertical forms.
            let alternate = if layer.vertical && (upright || matches!(ch, '\u{2010}'..='\u{2026}'))
            {
                selected.as_ref().and_then(|f| f.vertical_glyph(ch, base))
            } else {
                None
            };
            let glyph = alternate.unwrap_or(base);
            let upright = upright || alternate.is_some();
            let (ascent, descent, cell_width, advance) = selected.as_ref().map_or(
                (
                    size,
                    0.,
                    size * 0.5,
                    if upright { size } else { size * 0.5 },
                ),
                |face| {
                    // PxScale is cell height (ascent - signed descent), as in SAI.
                    let scaled = face.font.as_scaled(size);
                    let horizontal = scaled.h_advance(glyph);
                    let (cell_width, advance) = if upright {
                        // Sumi centres the scaled em in the column so that
                        // the outline retains its bearings within the cell.
                        // Faces without vertical features keep their old placement.
                        let width = if face.has_vertical_forms() {
                            face.font
                                .units_per_em()
                                .map_or(horizontal, |em| em * scaled.h_scale_factor())
                        } else {
                            horizontal
                        };
                        (
                            width,
                            face.vertical_advance(glyph, size)
                                .unwrap_or(scaled.ascent() - scaled.descent()),
                        )
                    } else {
                        (horizontal, horizontal)
                    };
                    (scaled.ascent(), -scaled.descent(), cell_width, advance)
                },
            );
            let embolden = if run.bold && selected.as_ref().is_none_or(|f| !f.bold) {
                (size / 34.).max(0.5)
            } else {
                0.
            };
            chars.push(Character {
                glyph,
                sideways: layer.vertical && !upright,
                run,
                face: selected,
                native: None,
                size,
                ascent,
                descent,
                cell_width,
                advance,
                embolden,
            });
        }
    }
    place_line(layer, &mut out, &chars, offset, size);
    out
}

fn glyph_map(layer: &TextLayer, glyph: &Glyph, u: f64, v: f64) -> [f64; 2] {
    // Sumi approximation: shear in the glyph's own coordinates before rotation.
    let u = u + if glyph.italic {
        (glyph.baseline - v) * 0.209
    } else {
        0.
    };
    let (x, y) = if glyph.sideways { (-v, u) } else { (u, v) };
    map(layer, x, y)
}

fn glyph_bounds(layer: &TextLayer, glyph: &Glyph) -> Option<[f64; 4]> {
    let bb = glyph.outline.px_bounds();
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for x in [bb.min.x, bb.max.x] {
        for y in [bb.min.y, bb.max.y] {
            let [x, y] = glyph_map(layer, glyph, x as f64, y as f64);
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            b[0] = b[0].min(x.floor());
            b[1] = b[1].min(y.floor());
            b[2] = b[2].max(x.floor() + 1.);
            b[3] = b[3].max(y.floor() + 1.);
        }
    }
    Some(b)
}

/// Caret endpoints at every Unicode scalar boundary, including the final one.
pub fn caret_positions(layer: &TextLayer) -> Vec<[[f64; 2]; 2]> {
    layout(&placed(layer)).carets
}

/// Conservative pixel-aligned outline bounds (spaces alone have no ink).
pub fn bounds(layer: &TextLayer) -> Option<[f64; 4]> {
    let layer = &*placed(layer);
    layout(layer)
        .glyphs
        .iter()
        .filter_map(|g| glyph_bounds(layer, g))
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
}

/// Rasterize coverage and composite premultiplied sRGB over sparse canvas tiles.
/// Sumi approximation: transforms map rasterized pixel centers to the canvas;
/// SAI instead transforms outlines before rasterizing them.
pub fn render(layer: &TextLayer, size: (u32, u32)) -> HashMap<TileKey, Tile> {
    let mut tiles: HashMap<TileKey, Tile> = HashMap::new();
    if size.0 == 0 || size.1 == 0 {
        return tiles;
    }
    let layer = &*placed(layer);
    for glyph in layout(layer).glyphs {
        let Some(b) = glyph_bounds(layer, &glyph) else {
            continue;
        };
        if b[2] <= 0. || b[3] <= 0. || b[0] >= size.0 as f64 || b[1] >= size.1 as f64 {
            continue;
        }
        let bb = glyph.outline.px_bounds();
        let rgb = glyph.color.to_f32();
        glyph.outline.draw(|x, y, coverage| {
            if coverage <= 0. {
                return;
            }
            let [x, y] = glyph_map(
                layer,
                &glyph,
                bb.min.x as f64 + x as f64 + 0.5,
                bb.min.y as f64 + y as f64 + 0.5,
            );
            if x < 0.
                || y < 0.
                || x >= size.0 as f64
                || y >= size.1 as f64
                || x > i32::MAX as f64
                || y > i32::MAX as f64
            {
                return;
            }
            let (x, y) = (x.floor() as i32, y.floor() as i32);
            let tile = tiles
                .entry(tile_key(x, y))
                .or_insert_with(Tile::transparent);
            let (x, y) = (x as usize % TILE, y as usize % TILE);
            let old = tile.get(x, y);
            let a = coverage.clamp(0., 1.);
            let source: Px = [rgb[0] * a, rgb[1] * a, rgb[2] * a, a];
            tile.set(x, y, std::array::from_fn(|i| source[i] + old[i] * (1. - a)));
        });
    }
    tiles
}
