//! Defects found by the audit of 2026-12-24, one test each (A-27, A-44, A-45).

use sumi_core::layer::LayerMask;
use sumi_core::selection::Mask;
use sumi_core::{Color, Command, Document, Editor, Layer, Target};

/// A-27: a folder has no pixels, but its own mask changes the picture. The
/// window repaints only what `display_damage` names after an AI call.
#[test]
fn a_change_to_a_folders_mask_is_display_damage() {
    let mut doc = Document::new(32, 32, None).unwrap();
    let mut child = doc.layers.remove(0);
    child.set_pixel(3, 3, [1.0, 0.0, 0.0, 1.0]);
    let mut folder = Layer::folder(42, "folder", vec![child]);
    folder.mask = Some(LayerMask::new());
    doc.layers.push(folder);
    let mut ed = Editor::new(doc);
    let old = ed.document().clone();
    ed.apply(Command::Fill {
        layer: 42,
        target: Target::Mask,
        opacity: 1.0,
        color: Color::BLACK,
    })
    .unwrap();
    assert_ne!(ed.document().render_rgba8(), old.render_rgba8());
    let damage = ed.document().display_damage(&old);
    assert!(damage.is_none_or(|keys| keys.contains(&(0, 0))));
}

/// A-44: moving a softly selected pixel by nothing used to thin it out.
#[test]
fn moving_by_zero_keeps_soft_selection_edges() {
    let mut doc = Document::new(8, 8, None).unwrap();
    let layer = doc.layers[0].id;
    doc.layers[0].set_pixel(1, 1, [0.0, 0.0, 0.0, 1.0]);
    let mut soft = Mask::new();
    soft.set(1, 1, 0.5);
    doc.restore_selection(std::sync::Arc::new(soft));
    let mut ed = Editor::new(doc);
    ed.apply(Command::MovePixels {
        layer,
        dx: 0,
        dy: 0,
    })
    .unwrap();
    assert_eq!(ed.document().layers[0].pixel(1, 1), [0.0, 0.0, 0.0, 1.0]);
}

/// A-45: an empty layer's mask has to follow a matrix move too.
#[test]
fn a_matrix_moves_the_mask_of_an_empty_layer() {
    let mut doc = Document::new(8, 8, None).unwrap();
    let layer = doc.layers[0].id;
    let mut mask = LayerMask::new();
    mask.hide_mut().set(1, 1, 1.0);
    doc.layers[0].mask = Some(mask);
    let mut ed = Editor::new(doc);
    let json = format!(r#"{{"op":"transform_layer","layer":{layer},"matrix":[1,0,1,0,1,0]}}"#);
    ed.apply(serde_json::from_str(&json).unwrap()).unwrap();
    let mask = ed.document().layers[0].mask.as_ref().unwrap();
    assert_eq!((mask.value(2, 1), mask.value(1, 1)), (1.0, 0.0));
}
