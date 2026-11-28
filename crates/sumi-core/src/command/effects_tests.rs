use super::*;
use crate::tile::{ONE, Px, round_trip};
use serde_json::{Value, json};

fn document(w: u32, h: u32) -> Document {
    Document::new(w, h, None).unwrap()
}

fn command(doc: &Document, mut fields: Value) -> Command {
    fields["layer"] = json!(doc.layers[0].id);
    serde_json::from_value(fields).unwrap()
}

fn near(actual: Px, expected: Px) {
    for (a, e) in actual.into_iter().zip(expected) {
        assert!(
            (a - e).abs() <= 2.0 / f32::from(ONE),
            "{actual:?} != {expected:?}"
        );
    }
}

fn apply_pixel(pixel: Px, fields: Value) -> Px {
    let mut doc = document(1, 1);
    doc.layers[0].set_pixel(0, 0, pixel);
    let cmd = command(&doc, fields);
    let mut ed = Editor::new(doc);
    ed.apply(cmd).unwrap();
    ed.document().layers[0].pixel(0, 0)
}

fn examples() -> Vec<Value> {
    vec![
        json!({"op":"adjust_hue_saturation", "hue":180}),
        json!({"op":"adjust_brightness_contrast", "brightness":50, "contrast":20, "saturation":-30}),
        json!({"op":"gaussian_blur", "radius":1}),
        json!({"op":"gradient", "from":[0.5,0.5], "to":[3.5,0.5], "start":"#0000ff", "end":"#00ff00"}),
    ]
}

#[test]
fn hue_rotates_straight_color_and_preserves_alpha() {
    near(
        apply_pixel(
            [0.25, 0.0, 0.0, 0.25],
            json!({"op":"adjust_hue_saturation", "hue":180}),
        ),
        [0.0, 0.25, 0.25, 0.25],
    );
    near(
        apply_pixel(
            [1.0, 0.0, 0.0, 1.0],
            json!({"op":"adjust_hue_saturation", "hue":-180}),
        ),
        [0.0, 1.0, 1.0, 1.0],
    );
}

#[test]
fn saturation_and_lightness_extremes() {
    for op in ["adjust_hue_saturation", "adjust_brightness_contrast"] {
        near(
            apply_pixel([0.5, 0.0, 0.0, 0.5], json!({"op":op, "saturation":-100})),
            [0.25, 0.25, 0.25, 0.5],
        );
        let field = if op == "adjust_hue_saturation" {
            "lightness"
        } else {
            "brightness"
        };
        for (amount, value) in [(-100, 0.0), (100, 0.5)] {
            near(
                apply_pixel([0.5, 0.0, 0.0, 0.5], json!({"op":op, field:amount})),
                [value, value, value, 0.5],
            );
        }
    }
}

#[test]
fn colorize_sets_fixed_saturation_and_keeps_lightness() {
    for pixel in [[0.5, 0.5, 0.5, 1.0], [1.0, 0.0, 0.0, 1.0]] {
        near(
            apply_pixel(
                pixel,
                json!({"op":"adjust_hue_saturation", "hue":120, "colorize":true}),
            ),
            [0.25, 0.75, 0.25, 1.0],
        );
        near(
            apply_pixel(
                pixel,
                json!({"op":"adjust_hue_saturation", "hue":120, "saturation":100, "colorize":true}),
            ),
            [0.0, 1.0, 0.0, 1.0],
        );
    }
}

#[test]
fn contrast_scales_around_mid_grey() {
    near(
        apply_pixel(
            [0.25, 0.5, 0.75, 1.0],
            json!({"op":"adjust_brightness_contrast", "contrast":100}),
        ),
        [0.0, 0.5, 1.0, 1.0],
    );
    near(
        apply_pixel(
            [0.25, 0.0, 0.0, 0.25],
            json!({"op":"adjust_brightness_contrast", "contrast":-100}),
        ),
        [0.125, 0.125, 0.125, 0.25],
    );
}

#[test]
fn defaults_are_identity_and_serialization_roundtrips() {
    let doc = document(2, 2);
    for fields in examples() {
        let cmd = command(&doc, fields);
        let serialized = serde_json::to_value(&cmd).unwrap();
        assert_eq!(serde_json::from_value::<Command>(serialized).unwrap(), cmd);
    }
    for op in ["adjust_hue_saturation", "adjust_brightness_contrast"] {
        let p = round_trip([0.123, 0.234, 0.345, 0.456]);
        assert_eq!(apply_pixel(p, json!({"op":op})), p);
        assert_eq!(apply_pixel([0.0; 4], json!({"op":op})), [0.0; 4]);
    }
    assert!(matches!(
        command(&doc, json!({"op":"gaussian_blur"})),
        Command::GaussianBlur { radius: 1.0, .. }
    ));
    assert!(matches!(
        command(
            &doc,
            json!({"op":"gradient", "from":[0,0], "to":[1,0], "start":"#ffffff"})
        ),
        Command::Gradient {
            end: None,
            reverse: false,
            s_curve: false,
            opacity: 1.0,
            ..
        }
    ));
}

#[test]
fn blur_is_symmetric_across_tile_edges_and_preserves_color_and_alpha_mass() {
    let mut doc = document(520, 9);
    doc.layers[0].set_pixel(255, 4, [1.0, 0.0, 0.0, 1.0]);
    let cmd = command(&doc, json!({"op":"gaussian_blur"}));
    let mut ed = Editor::new(doc);
    ed.apply(cmd).unwrap();
    let layer = &ed.document().layers[0];
    assert!(layer.pixel(256, 4)[3] > 0.0);
    for d in 1..=3 {
        assert_eq!(layer.pixel(255 - d, 4), layer.pixel(255 + d, 4));
        assert_eq!(layer.pixel(255, 4 - d), layer.pixel(255, 4 + d));
        assert_eq!(layer.pixel(255 + d, 4), layer.pixel(255, 4 + d));
    }
    let mut alpha = 0.0;
    for tile in layer.tiles.values() {
        for p in tile.raw() {
            assert_eq!(p[0], p[3], "transparent edges retain straight red");
            assert_eq!((p[1], p[2]), (0, 0));
            alpha += f32::from(p[3]) / f32::from(ONE);
        }
    }
    assert!((alpha - 1.0).abs() < 0.002, "total alpha {alpha}");
}

#[test]
fn blur_samples_outside_selection_on_request_and_keeps_unselected_pixels() {
    let mut doc = document(5, 1);
    doc.layers[0].set_pixel(1, 0, [1.0, 0.0, 0.0, 1.0]);
    Arc::make_mut(&mut doc.selection).set(2, 0, 0.5);
    let cmd = command(&doc, json!({"op":"gaussian_blur", "sample_outside": true}));
    let mut ed = Editor::new(doc);
    ed.apply(cmd).unwrap();
    let layer = &ed.document().layers[0];
    assert_eq!(layer.pixel(1, 0), [1.0, 0.0, 0.0, 1.0]);
    // one row: the repeated canvas edge gives the vertical pass all its weight
    near(layer.pixel(2, 0), [0.12103, 0.0, 0.0, 0.12103]);
    assert_eq!(layer.pixel(3, 0), [0.0; 4]);
}

/// Blue on the left, green on the right; the green part is selected.
fn blue_green(radius: f32, sample_outside: bool, select_all: bool) -> Document {
    let mut doc = document(40, 4);
    for y in 0..4 {
        for x in 0..40 {
            let blue = [0.0, 0.0, 1.0, 1.0];
            let green = [0.0, 1.0, 0.0, 1.0];
            doc.layers[0].set_pixel(x, y, if x < 20 { blue } else { green });
            if select_all || x >= 20 {
                Arc::make_mut(&mut doc.selection).set(x, y, 1.0);
            }
        }
    }
    let cmd = command(
        &doc,
        json!({"op":"gaussian_blur", "radius": radius, "sample_outside": sample_outside}),
    );
    let mut ed = Editor::new(doc);
    ed.apply(cmd).unwrap();
    ed.document().clone()
}

#[test]
fn blur_averages_only_selected_pixels_by_default() {
    for radius in [1.0, 6.0, 200.0] {
        // the selected green next to the unselected blue stays pure green
        let doc = blue_green(radius, false, false);
        for x in 20..40 {
            near(doc.layers[0].pixel(x, 2), [0.0, 1.0, 0.0, 1.0]);
        }
        // asked to, it takes in the blue around the selection
        let doc = blue_green(radius, true, false);
        assert!(doc.layers[0].pixel(20, 2)[2] > 0.1);
        // unselected pixels never change
        for sample_outside in [false, true] {
            let doc = blue_green(radius, sample_outside, false);
            for x in 0..20 {
                assert_eq!(doc.layers[0].pixel(x, 2), [0.0, 0.0, 1.0, 1.0]);
            }
        }
    }
}

#[test]
fn selecting_everything_blurs_like_sampling_everything() {
    for radius in [1.0, 6.0] {
        let weighted = blue_green(radius, false, true);
        let plain = blue_green(radius, true, true);
        for x in 0..40 {
            near(weighted.layers[0].pixel(x, 2), plain.layers[0].pixel(x, 2));
        }
        assert!(
            weighted.layers[0].pixel(20, 2)[2] > 0.1,
            "blurred across the colors"
        );
    }
}

#[test]
fn partly_selected_pixels_count_as_much_as_they_are_selected() {
    let mut doc = document(9, 1);
    for x in 0..9 {
        doc.layers[0].set_pixel(x, 0, [0.0, 1.0, 0.0, 1.0]);
        Arc::make_mut(&mut doc.selection).set(x, 0, 1.0);
    }
    // a half-selected red pixel among selected green
    doc.layers[0].set_pixel(4, 0, [1.0, 0.0, 0.0, 1.0]);
    Arc::make_mut(&mut doc.selection).set(4, 0, 0.5);
    let cmd = command(&doc, json!({"op":"gaussian_blur"}));
    let mut ed = Editor::new(doc);
    ed.apply(cmd).unwrap();
    let layer = &ed.document().layers[0];
    let next = layer.pixel(3, 0);
    assert!(next[0] > 0.01 && next[0] < 0.3, "{next:?}");
    near(layer.pixel(0, 0), [0.0, 1.0, 0.0, 1.0]);
}

#[test]
fn gradient_endpoints_clamping_and_reverse() {
    for reverse in [false, true] {
        let doc = document(5, 1);
        let cmd = command(
            &doc,
            json!({"op":"gradient", "from":[1.5,0.5], "to":[3.5,0.5], "start":"#ff0000", "end":"#0000ff", "reverse":reverse}),
        );
        let mut ed = Editor::new(doc);
        ed.apply(cmd).unwrap();
        let layer = &ed.document().layers[0];
        let (a, b) = if reverse {
            ([0.0, 0.0, 1.0, 1.0], [1.0, 0.0, 0.0, 1.0])
        } else {
            ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0])
        };
        for x in [0, 1] {
            assert_eq!(layer.pixel(x, 0), a);
        }
        for x in [3, 4] {
            assert_eq!(layer.pixel(x, 0), b);
        }
        near(layer.pixel(2, 0), [0.5, 0.0, 0.5, 1.0]);
    }
}

#[test]
fn gradient_fade_smoothstep_opacity_and_normal_blending() {
    // At t=.25 smoothstep is .15625; fading alpha=.84375, opacity=.5.
    near(
        apply_pixel(
            [0.0, 0.0, 1.0, 1.0],
            json!({"op":"gradient", "from":[-0.5,0.5], "to":[3.5,0.5], "start":"#ff0000", "s_curve":true, "opacity":0.5}),
        ),
        [0.421875, 0.0, 0.578125, 1.0],
    );
    near(
        apply_pixel(
            [0.0; 4],
            json!({"op":"gradient", "from":[-0.5,0.5], "to":[1.5,0.5], "start":"#ff0000"}),
        ),
        [0.5, 0.0, 0.0, 0.5],
    );
    assert_eq!(
        apply_pixel(
            [0.0; 4],
            json!({"op":"gradient", "from":[-0.5,0.5], "to":[0.5,0.5], "start":"#ff0000"})
        ),
        [0.0; 4]
    );
}

#[test]
fn every_effect_preview_matches_commit_and_one_step_undo_redo() {
    for fields in examples() {
        let mut doc = document(4, 3);
        doc.layers[0].set_pixel(1, 1, [0.5, 0.0, 0.0, 0.5]);
        doc.layers[0].set_pixel(-1, 0, [0.0, 1.0, 0.0, 1.0]);
        let cmd = command(&doc, fields);
        let before = doc.layers[0].tiles.clone();
        let mut ed = Editor::new(doc);
        let selection = ed.document().selection().clone();
        ed.take_dirty();
        let preview = preview_tiles(ed.document(), &cmd).unwrap();
        assert!(ed.document().layers[0].tiles == before);
        assert!(!ed.can_undo());
        assert!(matches!(ed.take_dirty(), Dirty::Nothing));
        ed.apply(cmd.clone()).unwrap();
        assert!(ed.document().layers[0].tiles == preview);
        assert_eq!(ed.document().selection(), &selection);
        assert_eq!(ed.document().layers[0].pixel(-1, 0), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(ed.undo().unwrap(), cmd.label());
        assert!(ed.document().layers[0].tiles == before);
        assert!(!ed.can_undo());
        assert_eq!(ed.redo().unwrap(), cmd.label());
        assert!(ed.document().layers[0].tiles == preview);
    }
}

#[test]
fn every_effect_respects_weighted_selection() {
    for fields in examples() {
        let mut doc = document(4, 1);
        for x in 0..4 {
            doc.layers[0].set_pixel(x, 0, [1.0, 0.0, 0.0, 1.0]);
        }
        let cmd = command(&doc, fields);
        let full = preview_tiles(&doc, &cmd).unwrap();
        let mask = Arc::make_mut(&mut doc.selection);
        mask.set(0, 0, 1.0);
        mask.set(1, 0, 0.5);
        let preview = preview_tiles(&doc, &cmd).unwrap();
        let tile = &preview[&(0, 0)];
        assert_eq!(tile.get(0, 0), full[&(0, 0)].get(0, 0));
        near(
            tile.get(1, 0),
            std::array::from_fn(|c| (full[&(0, 0)].get(1, 0)[c] + [1.0, 0.0, 0.0, 1.0][c]) * 0.5),
        );
        assert_eq!(tile.get(2, 0), [1.0, 0.0, 0.0, 1.0]);
    }
}

#[test]
fn every_effect_respects_alpha_lock() {
    for fields in examples() {
        let mut doc = document(4, 1);
        doc.layers[0].set_pixel(1, 0, [0.5, 0.0, 0.0, 0.5]);
        doc.layers[0].props.locks.alpha = true;
        let cmd = command(&doc, fields);
        let mut ed = Editor::new(doc);
        ed.apply(cmd).unwrap();
        for x in 0..4 {
            assert_eq!(
                ed.document().layers[0].pixel(x, 0)[3],
                if x == 1 { 0.5 } else { 0.0 }
            );
        }
    }
}

#[test]
fn every_effect_refuses_paint_locks_folders_vectors_and_missing_layers() {
    for fields in examples() {
        for kind in 0..5 {
            let mut doc = document(2, 2);
            let cmd = command(&doc, fields.clone());
            match kind {
                0 => doc.layers[0].props.locks.paint = true,
                1 => doc.layers[0].props.locks.all = true,
                2 => doc.layers[0].children = Some(Vec::new()),
                3 => {
                    doc.layers[0].foreign = Some(crate::layer::Foreign {
                        kind: crate::layer::VectorKind::Linework,
                        tag: *b"liwk",
                        blocks: Vec::new(),
                    })
                }
                _ => doc.layers.clear(),
            }
            assert!(preview_tiles(&doc, &cmd).is_err());
            let mut ed = Editor::new(doc);
            assert!(ed.apply(cmd).is_err());
            assert!(!ed.can_undo());
        }
    }
}

#[test]
fn invalid_parameters_are_atomic_and_preview_rejects_other_commands() {
    let mut doc = document(2, 2);
    doc.layers[0].set_pixel(0, 0, [1.0; 4]);
    let before = doc.layers[0].tiles.clone();
    for (op, field, min, max) in [
        ("adjust_hue_saturation", "hue", -180.0, 180.0),
        ("adjust_hue_saturation", "saturation", -100.0, 100.0),
        ("adjust_hue_saturation", "lightness", -100.0, 100.0),
        ("adjust_brightness_contrast", "brightness", -100.0, 100.0),
        ("adjust_brightness_contrast", "contrast", -100.0, 100.0),
        ("adjust_brightness_contrast", "saturation", -100.0, 100.0),
        ("gaussian_blur", "radius", 0.1, 1000.0),
        ("gradient", "opacity", 0.0, 1.0),
    ] {
        for value in [min - 0.01, max + 0.01] {
            let mut fields = if op == "gradient" {
                examples().pop().unwrap()
            } else {
                json!({"op":op})
            };
            fields[field] = json!(value);
            let cmd = command(&doc, fields);
            assert!(preview_tiles(&doc, &cmd).is_err());
            let mut ed = Editor::new(doc.clone());
            assert!(ed.apply(cmd).is_err());
            assert!(ed.document().layers[0].tiles == before);
            assert!(!ed.can_undo());
        }
    }
    let id = doc.layers[0].id;
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for cmd in [
            Command::GaussianBlur {
                layer: id,
                radius: value,
                sample_outside: false,
            },
            Command::AdjustHueSaturation {
                layer: id,
                hue: value,
                saturation: 0.0,
                lightness: 0.0,
                colorize: false,
            },
            Command::AdjustBrightnessContrast {
                layer: id,
                brightness: 0.0,
                contrast: value,
                saturation: 0.0,
            },
        ] {
            assert!(preview_tiles(&doc, &cmd).is_err());
        }
    }
    for to in [[0.0, 0.0], [f64::NAN, 0.0], [f64::MAX, 0.0]] {
        let cmd = Command::Gradient {
            circular: false,
            layer: id,
            from: [0.0, 0.0],
            to,
            start: Color::BLACK,
            end: None,
            reverse: false,
            s_curve: false,
            opacity: 1.0,
        };
        assert!(preview_tiles(&doc, &cmd).is_err());
    }
    assert!(preview_tiles(&doc, &Command::Deselect).is_err());
}

#[test]
fn blur_repeats_the_canvas_edge() {
    let mut doc = document(40, 30);
    for y in 0..30 {
        for x in 0..40 {
            doc.layers[0].set_pixel(x, y, [0.0, 0.0, 1.0, 1.0]);
        }
    }
    for radius in [2.0, 12.0, 1000.0] {
        let cmd = command(&doc, json!({"op":"gaussian_blur", "radius": radius}));
        let tiles = preview_tiles(&doc, &cmd).unwrap();
        let mut layer = doc.layers[0].clone();
        layer.tiles = tiles;
        for (x, y) in [(0, 0), (39, 29), (20, 0), (0, 15)] {
            near(layer.pixel(x, y), [0.0, 0.0, 1.0, 1.0]);
        }
    }
}

#[test]
fn circular_gradient_uses_distance_from_center() {
    let doc = document(9, 9);
    let cmd = command(
        &doc,
        json!({"op":"gradient", "from":[4.5,4.5],
        "to":[8.5,4.5], "start":"#ff0000", "circular":true}),
    );
    let mut ed = Editor::new(doc);
    ed.apply(cmd).unwrap();
    let layer = &ed.document().layers[0];
    assert_eq!(layer.pixel(4, 4), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(layer.pixel(6, 4), layer.pixel(4, 6));
    assert_eq!(layer.pixel(6, 4), layer.pixel(2, 4));
    near(layer.pixel(6, 4), [0.5, 0.0, 0.0, 0.5]);
    assert_eq!(layer.pixel(8, 4), [0.0; 4]);
}

#[test]
fn box_blur_is_close_to_the_exact_kernel() {
    // a dot in the middle of a large canvas: the three-box blur used for
    // large radii stays near the true Gaussian
    let sigma = 6.0f32;
    let exact = effects::gaussian_kernel(sigma);
    let mut doc = document(200, 200);
    doc.layers[0].set_pixel(100, 100, [1.0, 1.0, 1.0, 1.0]);
    let cmd = command(&doc, json!({"op":"gaussian_blur", "radius": sigma}));
    let tiles = preview_tiles(&doc, &cmd).unwrap();
    let mut layer = doc.layers[0].clone();
    layer.tiles = tiles;
    let r = exact.len() / 2;
    let mut mass = 0.0;
    for y in 60..141 {
        for x in 60..141 {
            mass += layer.pixel(x, y)[3];
        }
    }
    assert!((mass - 1.0).abs() < 0.05, "mass {mass}");
    let centre = layer.pixel(100, 100)[3];
    let want = exact[r] * exact[r];
    assert!((centre - want).abs() < want * 0.15, "{centre} vs {want}");
}

#[test]
fn luminance_to_opacity_turns_white_transparent_and_keeps_black() {
    let op = || json!({"op":"luminance_to_opacity"});
    // white -> transparent, black -> unchanged opacity (and black)
    near(apply_pixel([1.0, 1.0, 1.0, 1.0], op()), [0.0; 4]);
    near(
        apply_pixel([0.0, 0.0, 0.0, 1.0], op()),
        [0.0, 0.0, 0.0, 1.0],
    );
    // mid gray: alpha 1 - 0.5
    near(
        apply_pixel([0.5, 0.5, 0.5, 1.0], op()),
        [0.0, 0.0, 0.0, 0.5],
    );
    // pure red at half opacity (premultiplied): 0.5 - 0.5 * 0.299
    near(
        apply_pixel([0.5, 0.0, 0.0, 0.5], op()),
        [0.0, 0.0, 0.0, 0.5 - 0.5 * 9798.0 / 32768.0],
    );
}

#[test]
fn outline_draws_a_band_outside_under_and_inside_over() {
    let run = |position: &str| {
        let mut doc = document(40, 40);
        for y in 10..30 {
            for x in 10..30 {
                doc.layers[0].set_pixel(x, y, [0.0, 0.0, 1.0, 1.0]);
            }
        }
        let cmd = command(
            &doc,
            json!({"op":"outline", "color":"#ff0000", "width":3, "position":position}),
        );
        let mut ed = Editor::new(doc);
        ed.apply(cmd).unwrap();
        let l = &ed.document().layers[0];
        (
            l.pixel(8, 20),
            l.pixel(11, 20),
            l.pixel(20, 20),
            l.pixel(4, 20),
        )
    };
    let (out, edge_in, middle, far) = run("outside");
    near(out, [1.0, 0.0, 0.0, 1.0]); // 2 px outside: red
    near(edge_in, [0.0, 0.0, 1.0, 1.0]); // the blue paint is not covered
    near(middle, [0.0, 0.0, 1.0, 1.0]);
    near(far, [0.0; 4]);
    let (out, edge_in, middle, _) = run("inside");
    near(out, [0.0; 4]);
    near(edge_in, [1.0, 0.0, 0.0, 1.0]); // 1.5 px inside: red over blue
    near(middle, [0.0, 0.0, 1.0, 1.0]);
}

#[test]
fn large_blur_matches_tiles_at_transition() {
    let mut doc = document(301, 57);
    for y in 0..57 {
        for x in 0..301 {
            let v = ((x * 3 + y * 7) % 89) as f32 / 88.0;
            doc.layers[0].set_pixel(x, y, [v, 1.0 - v, 0.0, 1.0]);
            Arc::make_mut(&mut doc.selection).set(x, y, if x < 63 { 0.2 } else { 1.0 });
        }
    }
    for outside in [false, true] {
        let blur = |radius: f32| {
            preview_tiles(
                &doc,
                &command(
                    &doc,
                    json!({"op":"gaussian_blur","radius":radius,"sample_outside":outside}),
                ),
            )
            .unwrap()
        };
        let small = blur(40.0);
        // Same three box widths, opposite sides of the dispatch threshold.
        let large = blur(40.001);
        for y in 0..57 {
            for x in 0..301 {
                let a = crate::selection::pixel(&small, x, y);
                let b = crate::selection::pixel(&large, x, y);
                assert_eq!(b[3], 1.0);
                assert!(a.iter().zip(b).all(|(u, v)| (*u - v).abs() <= 1.0 / 255.0));
            }
        }
    }
}

#[test]
#[ignore = "release performance target for a full 4000 x 3000 layer"]
fn large_blur_performance() {
    let mut doc = document(4000, 3000);
    for y in 0..12 {
        for x in 0..16 {
            let v = ((x + y) % 2) as f32;
            doc.layers[0]
                .tiles
                .insert((x, y), Tile::filled([v, 1.0 - v, 0.0, 1.0]));
        }
    }
    for (radius, limit) in [(200.0, 5.0), (1000.0, 15.0)] {
        let mut editor = Editor::new(doc.clone());
        let cmd = command(&doc, json!({"op":"gaussian_blur","radius":radius}));
        let start = std::time::Instant::now();
        editor.apply(cmd).unwrap();
        let secs = start.elapsed().as_secs_f64();
        eprintln!("radius {radius}: {secs:.3} s");
        assert!(secs < limit);
        assert_eq!(editor.document().layers[0].pixel(2000, 1500)[3], 1.0);
    }
}
