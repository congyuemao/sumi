//! Mixing tools: the paint takes the canvas color and drags it along.
//!
//! Ported from GrazySAI (`crates/paint-core/tests/mixing.rs`, commit
//! 0dece6f, MIT License, Copyright (c) 2026 grazyping); see
//! THIRD-PARTY-NOTICES.md.

use sumi_core::document::unpremultiply_u8;
use sumi_core::{BrushParams, Color, Command, Document, Editor, StrokePoint, ToolKind};

/// Mixing settings as in GrazySAI's `MixParams::new(blending, dilution,
/// persistence)`.
fn brush(blending: f32, dilution: f32, persistence: f32, by_pressure: bool) -> BrushParams {
    BrushParams {
        size: 16.0,
        hardness: 1.0,
        size_by_pressure: false,
        density_by_pressure: false,
        color: Color([0, 0, 255]),
        blending,
        dilution,
        persistence,
        blend_by_pressure: by_pressure,
        ..ToolKind::Brush.preset()
    }
}

/// A 200×60 canvas: a white layer with a red stripe at x 40..60. A blue
/// stroke from left to right along y = 30.
fn smear(brush: BrushParams, pressure: f32) -> Editor {
    let mut doc = Document::new(200, 60, None).unwrap();
    let layer = doc.layers[0].id;
    let l = doc.layer_mut(layer).unwrap();
    for y in 0..60 {
        for x in 0..200 {
            l.set_pixel(
                x,
                y,
                if (40..60).contains(&x) {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [1.0; 4]
                },
            );
        }
    }
    let mut ed = Editor::new(doc);
    let points = (0..=160)
        .map(|i| StrokePoint {
            x: 20.0 + i as f32,
            y: 30.0,
            pressure,
            tip_angle: None,
        })
        .collect();
    ed.apply(Command::Stroke {
        layer,
        brush,
        points,
        target: Default::default(),
        symmetry: None,
    })
    .unwrap();
    ed
}

fn at(ed: &Editor, x: i32) -> [u8; 4] {
    unpremultiply_u8(ed.document().layers[0].pixel(x, 30))
}

#[test]
fn no_blending_paints_the_brush_colour() {
    let ed = smear(brush(0.0, 0.0, 0.0, false), 1.0);
    for x in [30, 50, 100, 170] {
        assert_eq!(at(&ed, x), [0, 0, 255, 255], "x = {x}");
    }
}

#[test]
fn blending_drags_the_stripe_colour_along_the_stroke() {
    let ed = smear(brush(0.8, 0.0, 0.8, false), 1.0);
    let after = at(&ed, 70);
    let far = at(&ed, 170);
    assert!(
        after[0] > 100 && after[0] > after[2] / 2,
        "right after the stripe the paint is reddish: {after:?}"
    );
    assert!(
        far[0] < after[0],
        "further on there is less red: {far:?} vs {after:?}"
    );
    assert_eq!(
        at(&ed, 5),
        [255, 255, 255, 255],
        "outside the stroke the canvas is untouched"
    );
}

#[test]
fn light_pressure_smudges_without_adding_colour() {
    let ed = smear(brush(0.0, 0.0, 0.5, true), 0.3);
    let px = at(&ed, 30);
    assert!(
        px[2] < 10 || (px[0] > 200 && px[1] > 200),
        "no blue before the stripe: {px:?}"
    );
    assert!(
        at(&ed, 70)[0] > 200,
        "red smeared to the right: {:?}",
        at(&ed, 70)
    );
}

#[test]
fn mixed_stroke_is_one_undo_step() {
    let mut ed = smear(brush(0.3, 0.3, 0.5, true), 1.0);
    assert_ne!(at(&ed, 100), [255, 255, 255, 255]);
    ed.undo().unwrap();
    assert!(!ed.can_undo());
    assert_eq!(at(&ed, 100), [255, 255, 255, 255]);
    assert_eq!(at(&ed, 50), [255, 0, 0, 255]);
}

/// A sheet to look at: `MIX_SHEET=file.png cargo test -p sumi-core --test
/// mixing -- sheet`.
/// A transparent 200×60 layer with an opaque red stripe at x 20..60, and a
/// blue stroke along y = 30 from the stripe onto the empty part.
fn smear_onto_transparent(brush: BrushParams) -> Editor {
    let mut doc = Document::new(200, 60, None).unwrap();
    let layer = doc.layers[0].id;
    let l = doc.layer_mut(layer).unwrap();
    for y in 0..60 {
        for x in 0..200 {
            let red = (20..60).contains(&x);
            l.set_pixel(x, y, if red { [1.0, 0.0, 0.0, 1.0] } else { [0.0; 4] });
        }
    }
    let mut ed = Editor::new(doc);
    let points = (0..=150)
        .map(|i| StrokePoint {
            x: 30.0 + i as f32,
            y: 30.0,
            pressure: 1.0,
            tip_angle: None,
        })
        .collect();
    ed.apply(Command::Stroke {
        layer,
        brush,
        points,
        target: Default::default(),
        symmetry: None,
    })
    .unwrap();
    ed
}

fn keeping(mut b: BrushParams, keep: bool) -> BrushParams {
    b.details.keep_opacity = keep;
    b
}

/// SAI 保持不透明度 (keepaf): sampled pixels at or below 3/4 of the last
/// sample's opacity count as that sample.
/// With dabs two diameters apart every dab past the stripe samples only
/// empty canvas. Without keepaf that sample is transparent, so the mixing
/// color falls back to the brush color and the red picked up on the stripe
/// fades into blue; with keepaf the empty pixels count as the last (red)
/// sample and the paint stays as it left the stripe.
#[test]
fn keep_opacity_carries_the_last_sample_over_an_empty_layer() {
    let b = BrushParams {
        spacing: 2.0,
        ..brush(0.5, 0.0, 0.5, false)
    };
    let off = smear_onto_transparent(keeping(b.clone(), false));
    let on = smear_onto_transparent(keeping(b, true));
    let px = |ed: &Editor, x: i32| ed.document().layers[0].pixel(x, 30);
    // dab centres past the stripe: 94, 126, 158
    let first = px(&on, 94);
    for x in [126, 158] {
        let (p_on, p_off) = (px(&on, x), px(&off, x));
        assert!(
            p_on[3] > 0.99 && p_off[3] > 0.99,
            "x {x}: {p_on:?} {p_off:?}"
        );
        assert!(
            (p_on[0] - first[0]).abs() < 0.01,
            "x {x}: {p_on:?} vs {first:?}"
        );
        assert!(p_off[0] < p_on[0] - 0.2, "x {x}: {p_off:?} vs {p_on:?}");
    }
}

/// Where every sampled pixel is opaque the threshold never applies.
#[test]
fn keep_opacity_changes_nothing_over_opaque_paint() {
    let b = brush(0.6, 0.2, 0.7, false);
    let off = smear(keeping(b.clone(), false), 1.0);
    let on = smear(keeping(b, true), 1.0);
    for x in 0..200 {
        assert_eq!(at(&on, x), at(&off, x), "x = {x}");
    }
}

#[test]
fn sheet() {
    let Ok(out) = std::env::var("MIX_SHEET") else {
        return;
    };
    let rows = [
        (brush(0.0, 0.0, 0.5, false), 1.0),
        (brush(0.5, 0.0, 0.5, false), 1.0),
        (brush(0.8, 0.0, 0.8, false), 1.0),
        (brush(0.3, 0.3, 0.5, false), 1.0),
        (brush(0.5, 0.8, 0.5, false), 1.0),
        (brush(0.0, 0.0, 0.5, true), 0.6),
    ];
    let mut img = vec![0u8; 200 * 60 * rows.len() * 4];
    for (r, (b, p)) in rows.iter().enumerate() {
        let ed = smear(b.clone(), *p);
        for y in 0..60 {
            for x in 0..200i32 {
                let i = ((r * 60 + y) * 200 + x as usize) * 4;
                let px = ed.document().layers[0].pixel(x, y as i32);
                img[i..i + 4].copy_from_slice(&unpremultiply_u8(px));
            }
        }
    }
    let png = sumi_core::io::encode_png(&img, 200, 60 * rows.len() as u32).unwrap();
    std::fs::write(out, png).unwrap();
}
