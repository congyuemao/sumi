//! The editor's damage report must be enough: a display that repaints only the
//! tiles [`Editor::take_dirty`] names has to show what a full repaint shows.
//!
//! A report that is too small leaves stale squares on the canvas, a bug that is
//! easy to miss by eye, so random layer trees are changed at random here and
//! the patched display is compared with a fresh one after every step.

use proptest::prelude::*;
use proptest::sample::Index;
use std::collections::HashMap;
use std::sync::Arc;
use sumi_core::layer::{Fringe, LayerMask};
use sumi_core::selection::Mask;
use sumi_core::tile::Tile;
use sumi_core::{BlendMode, Command, Dirty, Document, Editor, Layer, LayerId, MaskInit};

const SIDE: u32 = 512; // 2 × 2 tiles
const KEYS: [(i32, i32); 4] = [(0, 0), (1, 0), (0, 1), (1, 1)];

/// What a window keeps: one composited picture per tile.
struct Display(HashMap<(i32, i32), Vec<u8>>);

impl Display {
    fn repaint(&mut self, ed: &Editor, keys: impl IntoIterator<Item = (i32, i32)>) {
        for key in keys {
            // damage may name tiles outside the canvas; nobody shows them
            if KEYS.contains(&key) {
                self.0
                    .insert(key, ed.document().render_tile_rgba8(key, None));
            }
        }
    }

    fn update(&mut self, ed: &mut Editor) -> Dirty {
        let dirty = ed.take_dirty();
        match &dirty {
            Dirty::Nothing => {}
            Dirty::Tiles(keys) => self.repaint(ed, keys.iter().copied()),
            Dirty::All => self.repaint(ed, KEYS),
        }
        dirty
    }
}

/// One layer of the random start picture.
#[derive(Clone, Debug)]
struct Spec {
    tiles: [bool; 4],
    color: [u8; 3],
    clipping: bool,
    hidden: bool,
    multiply: bool,
    masked: bool,
    fringe: bool,
    /// Put the layers so far (since the last folder) into a folder first.
    folder: Option<bool>,
}

fn spec() -> impl Strategy<Value = Spec> {
    (
        any::<[bool; 4]>(),
        any::<[u8; 3]>(),
        any::<[bool; 5]>(),
        prop::option::weighted(0.25, any::<bool>()),
    )
        .prop_map(
            |(tiles, color, [clipping, a, multiply, masked, b], folder)| Spec {
                tiles,
                color,
                clipping,
                hidden: a && b,
                multiply,
                masked: masked && !a,
                fringe: b && !a,
                folder,
            },
        )
}

fn picture(specs: &[Spec]) -> Document {
    let mut doc = Document::new(SIDE, SIDE, None).unwrap();
    let mut layers = vec![doc.layers.remove(0)];
    for (i, s) in specs.iter().enumerate() {
        let id = 10 + 2 * i as LayerId;
        if let Some(pass_through) = s.folder {
            let mut folder = Layer::folder(id + 1, "folder", std::mem::take(&mut layers));
            folder.props.pass_through = pass_through;
            folder.props.clipping = s.clipping;
            layers.push(folder);
        }
        let mut l = Layer::new(id, "layer");
        for (key, _) in KEYS.iter().zip(s.tiles).filter(|(_, on)| *on) {
            let [r, g, b] = s.color.map(|c| f32::from(c) / 255.0 * 0.75);
            l.tiles.insert(*key, Tile::filled([r, g, b, 0.75]));
        }
        l.props.clipping = s.clipping;
        l.props.visible = !s.hidden;
        if s.multiply {
            l.props.blend = BlendMode::Multiply;
        }
        if s.masked {
            // hides the top left tile and a little of the others
            let hide = Mask::all(SIDE / 2 + 40, SIDE / 2 + 40);
            l.mask = Some(LayerMask {
                hide: Arc::new(hide),
                ..LayerMask::new()
            });
        }
        if s.fringe {
            l.props.fringe = Some(Fringe {
                kind: "watr".into(),
                width: 9,
                strength: 80,
            });
        }
        layers.push(l);
    }
    doc.layers = layers;
    doc
}

/// A random change to a random layer. Many are refused (a folder moved into
/// itself, a mask that exists already); those must report nothing.
fn change(ed: &Editor, kind: u8, which: &Index, target: &Index, at: usize) -> Command {
    let layers: Vec<LayerId> = ed.document().walk().iter().map(|l| l.id).collect();
    let folders: Vec<Option<LayerId>> = std::iter::once(None)
        .chain(
            (ed.document().walk().iter())
                .filter(|l| l.is_folder())
                .map(|l| Some(l.id)),
        )
        .collect();
    let layer = *which.get(&layers);
    let parent = *target.get(&folders);
    match kind {
        0 => Command::AddLayer {
            name: None,
            above: Some(layer),
            parent: None,
        },
        1 => Command::AddFolder {
            name: None,
            above: Some(layer),
            parent: None,
            pass_through: at.is_multiple_of(2),
        },
        2 => Command::DeleteLayer { layer },
        3..=5 => Command::MoveLayer {
            layer,
            parent,
            index: at,
        },
        6 => Command::AddMask {
            layer,
            init: MaskInit::HideAll,
        },
        7 => Command::DeleteMask { layer },
        8 => Command::SetMaskEnabled {
            layer,
            enabled: at.is_multiple_of(2),
        },
        9 => Command::ApplyMask { layer },
        10 => Command::InvertMask { layer },
        11 => Command::DuplicateLayer { layer },
        12 => Command::GroupLayers {
            layers: vec![layer],
            name: None,
        },
        13 => Command::Ungroup { folder: layer },
        _ => Command::MergeDown {
            layer,
            keep_upper: false,
        },
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn repainting_the_reported_tiles_shows_the_new_picture(
        specs in prop::collection::vec(spec(), 1..7),
        steps in prop::collection::vec(
            (0u8..15, any::<Index>(), any::<Index>(), 0usize..5, 0u8..4), 1..8),
    ) {
        let mut ed = Editor::new(picture(&specs));
        let mut display = Display(HashMap::new());
        display.update(&mut ed);
        let check = |ed: &mut Editor, display: &mut Display, what: &str| -> Result<(), TestCaseError> {
            let dirty = display.update(ed);
            for key in KEYS {
                prop_assert!(
                    display.0[&key] == ed.document().render_tile_rgba8(key, None),
                    "tile {key:?} is stale after {what}; reported {dirty:?}"
                );
            }
            Ok(())
        };
        for (kind, which, target, at, then) in steps {
            let cmd = change(&ed, kind, &which, &target, at);
            let what = format!("{cmd:?}");
            if ed.apply(cmd).is_err() {
                prop_assert_eq!(ed.take_dirty(), Dirty::Nothing);
                continue;
            }
            check(&mut ed, &mut display, &what)?;
            // undo and redo report their own damage
            if then > 0 {
                ed.undo().unwrap();
                check(&mut ed, &mut display, &format!("undo of {what}"))?;
            }
            if then > 1 {
                ed.redo().unwrap();
                check(&mut ed, &mut display, &format!("redo of {what}"))?;
            }
        }
    }
}

/// The point of it all: the most common structural command costs no repaint.
#[test]
fn adding_an_empty_layer_repaints_nothing() {
    let mut doc = Document::new(SIDE, SIDE, None).unwrap();
    for key in KEYS {
        doc.layers[0].tiles.insert(key, Tile::filled([0.5; 4]));
    }
    let mut ed = Editor::new(doc);
    ed.take_dirty();
    ed.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
    .unwrap();
    assert!(matches!(ed.take_dirty(), Dirty::Tiles(keys) if keys.is_empty()));
    ed.undo().unwrap();
    assert!(matches!(ed.take_dirty(), Dirty::Tiles(keys) if keys.is_empty()));
}

/// Pasting over a selection is one step made of "deselect" and "new layer".
/// Undoing it brings the selection back, redoing it takes it away: the window
/// must hear of both, or an outline is missing while painting is limited.
#[test]
fn undoing_a_merged_paste_reports_the_selection() {
    let mut ed = Editor::new(Document::new(64, 64, None).unwrap());
    ed.apply(Command::SelectAll).unwrap();
    ed.apply_merging(Command::Deselect, 5).unwrap();
    ed.apply_merging(
        Command::PasteImage {
            name: None,
            above: None,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        },
        5,
    )
    .unwrap();
    ed.take_selection_dirty();
    ed.undo().unwrap();
    assert!(ed.take_selection_dirty());
    ed.redo().unwrap();
    assert!(ed.take_selection_dirty());
}
