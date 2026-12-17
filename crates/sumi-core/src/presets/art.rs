//! The Art palette. Keep material names distinct from imported brush folders.

use crate::BrushParams;
use crate::brush::{Bristle, BrushShape, BrushTexture, ShapeKind};

fn paper(name: &str, strength: f32) -> BrushTexture {
    BrushTexture {
        name: Some(name.into()),
        strength,
        scale: 100,
        // Pressure already drives density. Applying minimum density to
        // grain too can erase the entire core of a light pencil stroke.
        by_min_density: false,
    }
}

fn tip(name: &str, kind: ShapeKind, strength: f32) -> BrushShape {
    BrushShape {
        name: name.into(),
        kind,
        strength,
        scale: 100,
        bristle: Bristle::default(),
    }
}

pub(super) fn configure(cell: usize, b: &mut BrushParams) {
    b.ver1_density = false;
    b.amplify = 0.0;
    b.blend_by_pressure = false;
    b.blur_pressure = 0.0;
    b.details.scratch_pressure = 0.0;
    b.details.density_sensitivity = 100;
    match cell {
        0 => {
            // Graphite: keep an unbroken centre and let the tooth show at the edges.
            b.size = 9.0;
            b.min_size = 0.31;
            b.hardness = 0.75;
            b.density = 0.84;
            b.min_density = 0.16;
            b.shape = None;
            b.texture = Some(paper("sumi 石墨", 0.62));
            b.details.scratch_pressure = 0.06;
        }
        4 => {
            // Pigment pools along a ragged edge, with colour even at low pressure.
            b.size = 58.0;
            b.min_size = 0.46;
            b.hardness = 0.9;
            b.density = 0.85;
            b.min_density = 0.18;
            b.blending = 0.43;
            b.dilution = 0.21;
            b.persistence = 0.72;
            b.shape = Some(tip("sumi 湿边", ShapeKind::Blot, 0.68));
            b.details.sharp_blot = Some(true);
            b.texture = Some(paper("sumi 棉纸", 0.57));
        }
        5 => {
            // A loaded, asymmetric filbert. Overlapping tufts in the belly;
            // the two outermost hairs leave narrow drag marks.
            b.size = 50.0;
            b.min_size = 0.32;
            b.min_density = 0.24;
            b.blending = 0.51;
            b.dilution = 0.10;
            b.persistence = 0.67;
            b.details.density_sensitivity = 115;
            b.details.keep_opacity = true;
            b.shape = Some(BrushShape {
                bristle: Bristle {
                    hair_size: 0.69,
                    hair_min: 0.50,
                    randomize: 0.035,
                    direction: 1,
                },
                ..tip("sumi 榛形", ShapeKind::Bristle, 1.0)
            });
        }
        6 => {
            // Gouache covers the previous colour, with a broken satin edge.
            b.min_size = 0.49;
            b.min_density = 0.79;
            b.hardness = 0.9;
            b.blending = 0.05;
            b.persistence = 0.16;
            b.shape = Some(tip("sumi 湿边", ShapeKind::Blot, 0.46));
            b.details.sharp_blot = Some(true);
            b.texture = Some(paper("sumi 棉纸", 0.28));
        }
        7 => {
            // Side of a pastel stick: broad, dry, and visibly granular.
            b.size = 38.0;
            b.density = 0.79;
            b.min_density = 0.27;
            b.hardness = 0.75;
            b.blending = 0.04;
            b.persistence = 0.1;
            b.shape = None;
            b.texture = Some(paper("sumi 砂纸", 0.89));
            b.details.scratch_pressure = 0.13;
        }
        _ => unreachable!("unknown Art cell"),
    }
}
