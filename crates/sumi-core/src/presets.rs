//! The factory tool cells sumi offers (the Ver.1 and Art sets of SAI 2's
//! tool panel), and the SAI 2 tool settings each one stands for.

use std::fmt::Write;

use crate::{BrushParams, saitool};

mod art;

/// A factory cell. Its settings are kept in the units of a SAI 2 tool file so
/// that importing a Ver.1 tool can start from the matching cell.
pub struct BuiltinPreset {
    pub set: usize,
    pub cell: usize,
    pub tool: crate::ToolKind,
    pub name: &'static str,
    /// The tool type id a SAI 2 tool file uses for this cell.
    pub sai_type: &'static str,
    /// The variant id a SAI 2 tool file uses for this cell.
    pub sai_variant: &'static str,
    pub settings: CellSettings,
}

/// The brush material a cell starts with.
#[derive(Clone, Copy)]
pub enum Shape {
    None,
    /// A blot map, by its bundled name.
    Blot(&'static str),
    /// A bristle brush, by its bundled name.
    Bristle(&'static str),
}

/// A factory cell's settings. Sizes are tenths of a pixel; other numbers are
/// percent unless noted.
#[derive(Clone, Copy)]
pub struct CellSettings {
    /// Edge softness step, 0 (softest) to 4; 5 marks a binary tool.
    pub edge: u8,
    /// Index of the size-range button: 0 is the fine range, 1 the normal one.
    pub size_scale: u8,
    pub size_x10: u16,
    pub min_size: u8,
    pub density: u8,
    pub shape: Shape,
    pub shape_strength: u8,
    pub hair_size: u8,
    pub hair_random: u8,
    /// A bundled brush texture, by name.
    pub paper: Option<&'static str>,
    pub paper_strength: u8,
    pub paper_scale: u8,
    /// How much pressure scratches through the texture.
    pub scratch: u8,
    pub sharpness: u8,
    pub amplify: u8,
    pub ver1_density: bool,
    pub flatten: bool,
    pub size_by_pressure: bool,
    pub density_by_pressure: bool,
    /// Pressure sensitivity of density, 100 is linear (range 0 to 200).
    pub density_sensitivity: u8,
    pub blending: u8,
    pub dilution: u8,
    pub persistence: u8,
    pub blur_pressure: u8,
    pub blend_by_pressure: bool,
}

impl CellSettings {
    /// What every cell has unless it says otherwise.
    pub const COMMON: CellSettings = CellSettings {
        edge: 4,
        size_scale: 1,
        size_x10: 500,
        min_size: 50,
        density: 100,
        shape: Shape::None,
        shape_strength: 50,
        hair_size: 50,
        hair_random: 0,
        paper: None,
        paper_strength: 95,
        paper_scale: 100,
        scratch: 0,
        sharpness: 50,
        amplify: 100,
        ver1_density: true,
        flatten: false,
        size_by_pressure: true,
        density_by_pressure: true,
        density_sensitivity: 100,
        blending: 0,
        dilution: 0,
        persistence: 0,
        blur_pressure: 0,
        blend_by_pressure: false,
    };
}

/// Settings no factory cell changes, written so that a cell's tool file is
/// complete: no scatter, no inverted materials, linear size pressure.
const FIXED: &[(&str, &str)] = &[
    ("modstr", "1836216174"),
    ("mindens", "0"),
    ("fomgid", "0"),
    ("blotscl", "100"),
    ("blotinvf", "0"),
    ("blotivtf", "1"),
    ("blotsharpf", "0"),
    ("brslmin", "0"),
    ("brsldir", "1"),
    ("brslturnf", "1"),
    ("scatden", "100"),
    ("scatanc", "1"),
    ("scatang", "0"),
    ("scatanj", "0"),
    ("scatscl", "100"),
    ("scatszj", "0"),
    ("scatspc", "25"),
    ("scatsct", "0"),
    ("scathqsf", "0"),
    ("texgid", "0"),
    ("texinvf", "0"),
    ("texivtf", "1"),
    ("szsens", "100"),
    ("keepaf", "0"),
    ("dlprsf", "0"),
];

impl BuiltinPreset {
    /// The cell as the text of a SAI 2 tool file.
    pub fn sai_text(&self) -> String {
        let s = &self.settings;
        let (shape_kind, shape_name) = match s.shape {
            Shape::None => (0, ""),
            Shape::Blot(name) => (1, name),
            Shape::Bristle(name) => (2, name),
        };
        let (paper_kind, paper_name) = match s.paper {
            Some(name) => (2, name),
            None => (0, ""),
        };
        let mut text = format!(
            "tidstr={}
xidstr={}
name={}
fomcat={shape_kind}
fomnam={shape_name}
texcat={paper_kind}
texnam={paper_name}
",
            self.sai_type, self.sai_variant, self.name
        );
        let numbers = [
            ("wavno", u16::from(s.edge)),
            ("curszscl", s.size_scale.into()),
            ("cursize", s.size_x10),
            ("minsize", s.min_size.into()),
            ("curdens", s.density.into()),
            ("blotval", s.shape_strength.into()),
            ("brslsiz", s.hair_size.into()),
            ("brslrnd", s.hair_random.into()),
            ("texval", s.paper_strength.into()),
            ("texscl", s.paper_scale.into()),
            ("texscr", s.scratch.into()),
            ("hardness", s.sharpness.into()),
            ("densamp", s.amplify.into()),
            ("v1dnprsf", s.ver1_density.into()),
            ("flattenf", s.flatten.into()),
            ("szprsf", s.size_by_pressure.into()),
            ("dnprsf", s.density_by_pressure.into()),
            ("dnsens", s.density_sensitivity.into()),
            ("blend", s.blending.into()),
            ("dilution", s.dilution.into()),
            ("persist", s.persistence.into()),
            ("blurthres", s.blur_pressure.into()),
            ("blprsf", s.blend_by_pressure.into()),
        ];
        for (key, n) in numbers {
            writeln!(text, "{key}={n}").unwrap();
        }
        for (key, value) in FIXED {
            writeln!(text, "{key}={value}").unwrap();
        }
        text
    }

    pub fn params(&self) -> BrushParams {
        let mut b = self.previous_params();
        if self.set == 3 {
            art::configure(self.cell, &mut b);
        }
        b
    }

    /// The original settings are also the baseline for upgrading untouched
    /// factory tools. Importing a Ver.1 file still uses the original text.
    pub fn previous_params(&self) -> BrushParams {
        let raw = saitool::parse_tool(&self.sai_text()).expect("factory tool data");
        let mut params = saitool::to_brush(&raw)
            .or_else(|| saitool::to_selection_pen(&raw))
            .expect("supported factory brush");
        // Sumi has always serialized these inactive mixing controls this
        // way for the Art and Ver.1 cells. Keep their saved presets stable
        // when the Basic tool used by the importer has different defaults.
        if !params.tool.mixes() {
            params.blend_by_pressure = true;
            params.blur_pressure = 0.5;
        }
        // Binary tools do not use curdens (SAI clamps that field to zero).
        // Sumi represents their solid coverage with density 1.
        if params.tool.binary() {
            params.density = 1.0;
        }
        params
    }
}

pub fn builtin_preset(set: usize, cell: usize) -> Option<&'static BuiltinPreset> {
    BUILTIN_PRESETS
        .iter()
        .find(|p| p.set == set && p.cell == cell)
}

pub const BUILTIN_PRESETS: &[BuiltinPreset] = &[
    BuiltinPreset {
        set: 2,
        cell: 0,
        tool: crate::ToolKind::Pencil,
        name: "铅笔",
        sai_type: "pencil",
        sai_variant: "v1pencil",
        settings: CellSettings {
            size_scale: 0,
            size_x10: 10,
            min_size: 0,
            density_by_pressure: false,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 1,
        tool: crate::ToolKind::Airbrush,
        name: "喷枪",
        sai_type: "airbrush",
        sai_variant: "v1airbrush",
        settings: CellSettings {
            edge: 0,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 2,
        tool: crate::ToolKind::Brush,
        name: "画笔",
        sai_type: "brush",
        sai_variant: "v1brush",
        settings: CellSettings {
            blending: 50,
            persistence: 80,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 3,
        tool: crate::ToolKind::Watercolor,
        name: "水彩笔",
        sai_type: "water",
        sai_variant: "v1water",
        settings: CellSettings {
            min_size: 60,
            blending: 50,
            dilution: 50,
            persistence: 80,
            blur_pressure: 50,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 4,
        tool: crate::ToolKind::Marker,
        name: "马克笔",
        sai_type: "marker",
        sai_variant: "v1marker",
        settings: CellSettings {
            blending: 50,
            persistence: 80,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 5,
        tool: crate::ToolKind::Eraser,
        name: "橡皮擦",
        sai_type: "eraser",
        sai_variant: "v1eraser",
        settings: CellSettings {
            min_size: 100,
            density_by_pressure: false,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 6,
        tool: crate::ToolKind::Pencil,
        name: "选区笔",
        sai_type: "selpen",
        sai_variant: "v1selpen",
        settings: CellSettings {
            min_size: 100,
            density_by_pressure: false,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 7,
        tool: crate::ToolKind::Eraser,
        name: "选区擦",
        sai_type: "selers",
        sai_variant: "v1selers",
        settings: CellSettings {
            min_size: 100,
            density_by_pressure: false,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 9,
        tool: crate::ToolKind::PixelPen,
        name: "二值笔",
        sai_type: "dotpen",
        sai_variant: "v1binpen",
        settings: CellSettings {
            edge: 5,
            size_x10: 10,
            min_size: 0,
            density: 0,
            sharpness: 0,
            amplify: 0,
            ver1_density: false,
            density_by_pressure: false,
            density_sensitivity: 0,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 16,
        tool: crate::ToolKind::Brush,
        name: "画布＋丙烯",
        sai_type: "brush",
        sai_variant: "v1acrylic1",
        settings: CellSettings {
            shape: Shape::Bristle("圆笔"),
            paper: Some("画布"),
            hair_size: 60,
            paper_strength: 80,
            scratch: 30,
            density_sensitivity: 150,
            blending: 50,
            persistence: 74,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 17,
        tool: crate::ToolKind::Brush,
        name: "图画纸＋丙烯",
        sai_type: "brush",
        sai_variant: "v1acrylic2",
        settings: CellSettings {
            shape: Shape::Bristle("圆笔"),
            paper: Some("图画纸"),
            hair_size: 60,
            paper_strength: 70,
            scratch: 30,
            density_sensitivity: 150,
            blending: 50,
            persistence: 74,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 18,
        tool: crate::ToolKind::Brush,
        name: "蜡笔",
        sai_type: "brush",
        sai_variant: "v1crayon",
        settings: CellSettings {
            shape: Shape::Blot("渗化和杂色"),
            paper: Some("图画纸"),
            edge: 1,
            min_size: 70,
            density: 85,
            paper_strength: 100,
            density_sensitivity: 200,
            blending: 30,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 2,
        cell: 19,
        tool: crate::ToolKind::Watercolor,
        name: "模糊",
        sai_type: "water",
        sai_variant: "v1blur",
        settings: CellSettings {
            min_size: 60,
            blending: 100,
            dilution: 100,
            persistence: 80,
            blur_pressure: 100,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 3,
        cell: 0,
        tool: crate::ToolKind::Pencil,
        name: "铅笔",
        sai_type: "pencil",
        sai_variant: "artpencil",
        settings: CellSettings {
            shape: Shape::Blot("渗化和杂色"),
            paper: Some("图画纸"),
            edge: 0,
            size_scale: 0,
            size_x10: 40,
            min_size: 80,
            density: 70,
            shape_strength: 70,
            paper_strength: 50,
            paper_scale: 50,
            scratch: 50,
            amplify: 0,
            ver1_density: false,
            flatten: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 3,
        cell: 4,
        tool: crate::ToolKind::Watercolor,
        name: "水彩",
        sai_type: "water",
        sai_variant: "artwater",
        settings: CellSettings {
            shape: Shape::Blot("渗化"),
            min_size: 60,
            shape_strength: 40,
            sharpness: 0,
            flatten: true,
            blending: 50,
            dilution: 50,
            persistence: 80,
            blur_pressure: 50,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 3,
        cell: 5,
        tool: crate::ToolKind::Brush,
        name: "油画",
        sai_type: "brush",
        sai_variant: "artoil",
        settings: CellSettings {
            shape: Shape::Bristle("圆笔"),
            hair_random: 20,
            amplify: 0,
            ver1_density: false,
            flatten: true,
            density_sensitivity: 160,
            blending: 50,
            dilution: 25,
            persistence: 50,
            blur_pressure: 50,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 3,
        cell: 6,
        tool: crate::ToolKind::Brush,
        name: "水粉",
        sai_type: "brush",
        sai_variant: "artgouache",
        settings: CellSettings {
            shape: Shape::Bristle("圆笔"),
            hair_random: 20,
            amplify: 0,
            ver1_density: false,
            flatten: true,
            density_sensitivity: 160,
            blending: 50,
            persistence: 50,
            blur_pressure: 50,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
    BuiltinPreset {
        set: 3,
        cell: 7,
        tool: crate::ToolKind::Brush,
        name: "粉笔",
        sai_type: "brush",
        sai_variant: "artchalk",
        settings: CellSettings {
            shape: Shape::Bristle("平面"),
            paper: Some("图画纸"),
            paper_strength: 30,
            scratch: 50,
            amplify: 0,
            ver1_density: false,
            flatten: true,
            size_by_pressure: false,
            density_sensitivity: 160,
            blending: 30,
            persistence: 30,
            blend_by_pressure: true,
            ..CellSettings::COMMON
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::ShapeKind;

    #[test]
    fn factory_cells_have_valid_independent_settings() {
        let expected = [
            (2, 0, "铅笔"),
            (2, 1, "喷枪"),
            (2, 2, "画笔"),
            (2, 3, "水彩笔"),
            (2, 4, "马克笔"),
            (2, 5, "橡皮擦"),
            (2, 6, "选区笔"),
            (2, 7, "选区擦"),
            (2, 9, "二值笔"),
            (2, 16, "画布＋丙烯"),
            (2, 17, "图画纸＋丙烯"),
            (2, 18, "蜡笔"),
            (2, 19, "模糊"),
            (3, 0, "铅笔"),
            (3, 4, "水彩"),
            (3, 5, "油画"),
            (3, 6, "水粉"),
            (3, 7, "粉笔"),
        ];
        assert_eq!(BUILTIN_PRESETS.len(), expected.len());
        for (set, cell, name) in expected {
            let p = builtin_preset(set, cell).unwrap();
            assert_eq!(p.name, name);
            assert_eq!(saitool::parse_tool(&p.sai_text()).unwrap().name, name);
            let b = p.params();
            b.validate().unwrap();
            let json = serde_json::to_string(&b).unwrap();
            assert_eq!(serde_json::from_str::<BrushParams>(&json).unwrap(), b);
            assert_eq!(
                BUILTIN_PRESETS
                    .iter()
                    .filter(|p| p.set == set && p.cell == cell)
                    .count(),
                1
            );
        }
        assert!(builtin_preset(2, 8).is_none());
        assert!(builtin_preset(3, 1).is_none());
        assert!(builtin_preset(0, 0).is_none());
    }

    #[test]
    fn light_strokes_survive_pressure_changes_and_cross_tile_edges() {
        use crate::{Layer, StrokeBuilder, StrokePoint, ToolKind, texture};
        let _guard = texture::ROOT_TEST.lock().unwrap();
        texture::use_builtin(true);
        texture::set_roots(vec![]);
        let art = |cell| builtin_preset(3, cell).unwrap().params();
        for b in [
            ToolKind::Watercolor.basic_preset(),
            art(4),
            art(0),
            ToolKind::Marker.basic_preset(),
        ] {
            if let Some(shape) = &b.shape {
                match shape.kind {
                    ShapeKind::Bristle => assert!(texture::bristle(&shape.name).is_some()),
                    ShapeKind::Blot => {
                        assert!(texture::texture(texture::Kind::Blot, &shape.name).is_some())
                    }
                }
            }
            if let Some(name) = b.texture.as_ref().and_then(|t| t.name.as_deref()) {
                assert!(texture::texture(texture::Kind::BrushTexture, name).is_some());
            }
            let mut layer = Layer::new(1, "pressure");
            let mut s = StrokeBuilder::new(b.clone(), 512, 96).unwrap();
            // Sparse input oscillates through the old blur-only threshold.
            for i in 0..=16 {
                s.push(
                    &layer,
                    StrokePoint {
                        x: 64.0 + 24.0 * i as f32,
                        y: 48.0,
                        pressure: [0.50, 0.58, 0.50, 0.42][i % 4],
                        tip_angle: None,
                    },
                )
                .unwrap();
            }
            s.finish(&layer);
            layer.tiles.extend(s.into_tiles());
            for x in 88..424 {
                let peak = (0..96)
                    .map(|y| layer.pixel(x, y)[3])
                    .fold(0.0_f32, f32::max);
                assert!(peak > 0.08, "{:?} at {x}: {peak}", b.tool);
            }
        }
        texture::use_builtin(false);
        texture::set_roots(vec![]);
    }

    #[test]
    fn recovered_oil_and_legacy_settings() {
        let oil = builtin_preset(3, 5).unwrap().previous_params();
        assert_eq!((oil.size, oil.min_size), (50.0, 0.5));
        assert_eq!(
            (oil.blending, oil.dilution, oil.persistence),
            (0.5, 0.25, 0.5)
        );
        assert!(oil.mix().is_some());
        let shape = oil.shape.unwrap();
        assert_eq!(
            (shape.kind, shape.name.as_str()),
            (ShapeKind::Bristle, "圆笔")
        );
        assert_eq!(
            (shape.bristle.hair_size, shape.bristle.randomize),
            (0.5, 0.2)
        );
        let legacy = builtin_preset(2, 2).unwrap().params();
        assert!(legacy.ver1_density);
        assert_eq!(
            (legacy.sharpness, legacy.amplify, legacy.persistence),
            (0.5, 1.0, 0.8)
        );
        let binary = builtin_preset(2, 9).unwrap().params();
        assert!(binary.tool.binary() && binary.size_by_pressure);
        assert_eq!(binary.density, 1.0);
    }
}
