//! Import pen lines in Ver.1 documents.
//!
//! For each line in a Ver.1 pen layer (type 5): create the style, add the
//! nodes and place the path, using the
//! [`Ver1Line`] records parsed by sumi-format.

use super::model::{CurveType, InkStyle, Path, Shape, Style};
use super::{Linework, PenNode};

/// One line object of a Ver.1 pen layer, as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Ver1Line {
    /// Style word 0: the edge hardness, 0..=3 in Ver.1.
    pub hardness: u32,
    /// Style word 1: the width, 16.16 fixed point.
    pub width: i32,
    /// Style word 2: the density, 256 = 1.
    pub density: i32,
    /// Style bytes 18..26: blue, green, red, alpha as u16 (high byte = the
    /// 8-bit value).
    pub color: [u16; 4],
    /// Style byte 17: the line follows pen pressure.
    pub pressure: bool,
    pub nodes: Vec<Ver1Node>,
}

/// A node of a [`Ver1Line`]: 16.16 fixed point, 8 pixels right of and
/// below the canvas point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ver1Node {
    pub x: i32,
    pub y: i32,
    /// 0x10000 = full pressure.
    pub pressure: i32,
    /// Node bytes 12..14: zero marks a sharp corner.
    pub corner: u16,
}

const FIXED: f64 = 1.0 / 65536.0;

/// One (full intensity) on the 14-bit colour scale SAI 2 imports Ver.1 colour at.
const Q14_ONE: u16 = 1 << 14;

/// Convert a 16-bit Ver.1 colour or alpha sample (pen line colour or raster
/// plane) to the 0..=0x4000 (Q14) scale SAI 2 imports it at.
///
/// The sample is multiplied by 0x4000 / 0xff80 in binary fixed point with 17
/// fractional bits. That factor is rounded up (to 0x8041 / 2^17, about
/// 0.250496) so that 0xff80, 255.5 in 8.8 fixed point, lands exactly on
/// 0x4000. The product is truncated, so the result is a little more than a
/// quarter of the sample: 0x7fff gives 8207, 0x8000 gives 8208. Samples from
/// 0xff7f up reach or pass 0x4000 and are clamped to it.
pub fn ver1_sample_to_q14(v: u16) -> u16 {
    const FRACTION_BITS: u32 = 17;
    const FACTOR: u32 = ((Q14_ONE as u32) << FRACTION_BITS).div_ceil(0xff80);
    ((u32::from(v) * FACTOR) >> FRACTION_BITS).min(u32::from(Q14_ONE)) as u16
}

impl Ver1Line {
    /// Import the line's color on the 0x4000 scale (transparent when alpha is zero),
    /// along with width and density. SAI 2 zeros the three renderer parameters and
    /// maps Ver.1's four hardness steps to 0, 1, 3 and 4 on its five-step scale.
    /// The second style word has amplification 1 and flag values 0 and 1.
    pub fn ink(&self) -> InkStyle {
        let [b, g, r, a] = if self.color[3] == 0 {
            [0; 4]
        } else {
            [
                ver1_sample_to_q14(self.color[0]),
                ver1_sample_to_q14(self.color[1]),
                ver1_sample_to_q14(self.color[2]),
                Q14_ONE,
            ]
        };
        let mut color = [0u8; 8];
        for (i, v) in [b, g, r, a].into_iter().enumerate() {
            color[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
        InkStyle {
            color,
            size: (f64::from(self.width) * FIXED).clamp(0.0, 5000.0) as f32,
            density: (self.density as f32 / 256.0).clamp(0.0, 1.0),
            params: [0.0; 3],
            hardness: match self.hardness {
                0 => 0,
                1 => 1,
                2 => 3,
                _ => 4,
            },
            amplify: 1.0,
            flags: [false, true],
            inko_tail: [0, 0],
            has_inkd: true,
            has_inko: true,
            ..InkStyle::default()
        }
    }

    /// Convert the nodes to canvas pixels. Without pressure, every node gets
    /// 0xFFFF. With pressure, clamp the stored value to 0..=0x1FFFF. The density
    /// pressure is 1.
    pub fn pen_nodes(&self) -> Vec<PenNode> {
        self.nodes
            .iter()
            .map(|n| {
                let raw = if self.pressure {
                    n.pressure.clamp(0, 0x1ffff)
                } else {
                    0xffff
                };
                PenNode {
                    density_pressure: Some(1.0),
                    pressure: (f64::from(raw) * FIXED) as f32,
                    sharp: n.corner == 0,
                    ..PenNode::at(f64::from(n.x) * FIXED - 8.0, f64::from(n.y) * FIXED - 8.0)
                }
            })
            .collect()
    }
}

impl Linework {
    /// Add a Ver.1 line on top, as SAI 2 imports it (a "Ver.1 compatible"
    /// curve). Lines without nodes are not added. Returns the path ID.
    pub fn push_ver1(&mut self, line: &Ver1Line) -> Option<u32> {
        if line.nodes.is_empty() {
            return None;
        }
        let shape_id = super::model::first_free_shape_id(&self.shapes);
        let path_id = super::model::first_free_path_id(&self.shapes);
        let mut path = Path {
            id: path_id,
            next_in_layer: 0,
            offset: [0.0; 2],
            curve: CurveType::Ver1,
            closed: false,
            rest: [0; 2],
            points: Vec::new(),
        };
        super::set_nodes(&mut path, &line.pen_nodes());
        self.shapes.push(Shape {
            id: shape_id,
            next: 0,
            style: Style::Ink(line.ink()),
            paths: vec![path],
        });
        super::model::relink(&mut self.shapes);
        Some(path_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linework::model::LineworkKind;

    #[test]
    fn ver1_samples_scale_to_q14_with_truncation_and_clamp() {
        let cases = [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 1),
            (0x80, 32),
            (0x4000, 4104),
            (0x7fff, 8207),
            (0x8000, 8208),
            (0xff7e, 16383),
            (0xff7f, 16384),
            (0xff80, 16384),
            (0xffff, 16384),
        ];
        for (sample, q14) in cases {
            assert_eq!(ver1_sample_to_q14(sample), q14, "{sample:#x}");
        }
    }

    /// The style of the line in a sample saved by SAI Ver.1.0.2d.
    fn sample() -> Ver1Line {
        Ver1Line {
            hardness: 3,
            width: 0x0001_0000,
            density: 0x100,
            color: [0x7580, 0x1880, 0x1980, 0xff80],
            pressure: true,
            nodes: vec![
                Ver1Node {
                    x: 108 << 16,
                    y: 58 << 16,
                    pressure: 0xffff,
                    corner: 0x8000,
                },
                Ver1Node {
                    x: (208 << 16) + 0x8000,
                    y: 158 << 16,
                    pressure: 0xfff1,
                    corner: 0x8000,
                },
            ],
        }
    }

    #[test]
    fn styles_follow_sai2s_import() {
        let ink = sample().ink();
        assert_eq!(ink.size, 1.0);
        assert_eq!(ink.density, 1.0);
        assert_eq!(ink.hardness, 4);
        // 0x7580 → 7534, about 0x75 * 0x4000 / 0xff (7517)
        let b = u16::from_le_bytes([ink.color[0], ink.color[1]]);
        assert_eq!(b, 7534);
        assert_eq!(u16::from_le_bytes([ink.color[6], ink.color[7]]), 0x4000);
        assert_eq!(
            (ink.params, ink.amplify, ink.flags),
            ([0.0; 3], 1.0, [false, true])
        );
        let clear = Ver1Line {
            color: [0x7580, 0x1880, 0x1980, 0],
            ..sample()
        };
        assert_eq!(clear.ink().color, [0; 8]);
        for (v1, v2) in [(0, 0), (1, 1), (2, 3), (3, 4), (9, 4)] {
            let line = Ver1Line {
                hardness: v1,
                ..sample()
            };
            assert_eq!(line.ink().hardness, v2);
        }
    }

    #[test]
    fn nodes_are_placed_on_the_canvas_with_their_pressure() {
        let nodes = sample().pen_nodes();
        assert_eq!((nodes[0].x, nodes[0].y), (100.0, 50.0));
        assert_eq!((nodes[1].x, nodes[1].y), (200.5, 150.0));
        assert!((nodes[1].pressure - 0xfff1 as f32 / 65536.0).abs() < 1e-6);
        assert!(!nodes[0].sharp);
        let flat = Ver1Line {
            pressure: false,
            ..sample()
        };
        assert!(
            flat.pen_nodes()
                .iter()
                .all(|n| n.pressure == 0xffff as f32 / 65536.0)
        );
        let heavy = Ver1Line {
            nodes: vec![Ver1Node {
                pressure: 0x7fff_ffff,
                corner: 0,
                ..sample().nodes[0]
            }],
            ..sample()
        };
        let n = heavy.pen_nodes();
        assert!(n[0].sharp && n[0].pressure < 2.0);
    }

    #[test]
    fn lines_become_ver1_curves_on_a_pen_layer() {
        let mut lw = Linework::new(LineworkKind::Ink);
        let id = lw.push_ver1(&sample()).unwrap();
        assert!(
            lw.push_ver1(&Ver1Line {
                nodes: vec![],
                ..sample()
            })
            .is_none()
        );
        let info = lw.path_info(id).unwrap();
        assert_eq!(info.nodes.len(), 2);
        assert_eq!((info.nodes[0].x, info.nodes[0].y), (100.0, 50.0));
        assert_eq!(lw.shapes[0].paths[0].curve, CurveType::Ver1);
        // it draws something between the nodes
        let tiles = lw.render((256, 256), None, None);
        assert!(!tiles.is_empty());
        // and survives a .sai2 round trip
        let back = Linework::from_file(&lw.to_file(), LineworkKind::Ink).unwrap();
        assert_eq!(back.paths(), lw.paths());
    }
}
