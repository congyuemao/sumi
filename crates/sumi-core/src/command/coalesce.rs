//! Folding the undo records of one drag into a single small record.
//!
//! A drag (a slider, a pen node, a line being moved) sends one command per
//! pointer move, and [`Editor::apply_merging`](super::Editor::apply_merging)
//! makes them one undo step. Undoing that step only ever needs the state from
//! *before the first* command, yet appending every record would also keep all
//! the states in between. For a pen line that is every tile the line touches,
//! again, for every pointer move: half a megabyte per tile, in the newest step,
//! which [`super::spill`] never moves to disk. A few seconds of dragging then
//! holds gigabytes.
//!
//! So a later record is dropped when an earlier one of the same step already
//! restores the same thing.
//!
//! # Why this gives the same document
//!
//! Records of a group are applied last to first, so for any one *slot* (one
//! tile of one layer, one layer's properties, the canvas background, ...) the
//! earliest record is applied last and decides the result. Dropping the later
//! ones changes nothing for that slot.
//!
//! That argument needs records that only assign to their slot. It fails as soon
//! as a record changes *which* slots exist or where they are: removing or
//! inserting a layer, moving it, replacing the canvas or a whole mask. Then the
//! order between different records matters, and [`merge`] keeps the plain list.
//! [`is_plain`] is the gate. It has no catch-all arm on purpose: a new kind of
//! record must be classified by whoever adds it.
//!
//! Redo is covered too: undoing a merged step returns the inverse record, which
//! holds the state after the last command.

use super::Revert;
use crate::layer::LayerId;
use std::collections::HashSet;

/// Join the record of a merged command (`newer`) to the step's record so far.
pub(super) fn merge(earlier: Revert, newer: Revert) -> Revert {
    let mut parts = match earlier {
        Revert::Group(parts) => parts,
        other => vec![other],
    };
    // Checked on every merge, which stays cheap: the list no longer grows with
    // the length of the drag, only with the number of different things changed.
    if !is_plain(&newer) || !parts.iter().all(is_plain) {
        parts.push(newer);
        return Revert::Group(parts);
    }
    absorb(&mut parts, newer);
    Revert::Group(parts)
}

/// Whether the record only assigns to slots that exist before and after it, so
/// that records of different slots can be applied in any order.
fn is_plain(revert: &Revert) -> bool {
    match revert {
        Revert::CanvasBackground(_)
        | Revert::EffectColor(_)
        | Revert::Tiles { .. }
        | Revert::MaskTiles { .. }
        | Revert::MaskEnabled { .. }
        | Revert::Props { .. }
        | Revert::Print { .. }
        | Revert::Selection { .. }
        | Revert::Text { .. }
        | Revert::SymmetryRuler { .. }
        | Revert::PerspectiveRuler { .. }
        | Revert::Grid { .. }
        | Revert::Linework { .. } => true,
        Revert::Group(parts) => parts.iter().all(is_plain),
        // `Mask` replaces the container that `MaskTiles` and `MaskEnabled`
        // write into; the others add, remove or move layers or resize the
        // canvas. A spilled record cannot be looked into (the step being
        // merged into is loaded first, so this is only a safeguard).
        Revert::Mask { .. }
        | Revert::RemoveLayer { .. }
        | Revert::InsertLayer { .. }
        | Revert::Move { .. }
        | Revert::Canvas { .. }
        | Revert::Spilled { .. } => false,
    }
}

/// Add to `parts` what `newer` restores and `parts` does not yet.
fn absorb(parts: &mut Vec<Revert>, newer: Revert) {
    match newer {
        // A command may restore one slot twice. Its first record is the one
        // applied last, so it must win: absorb the parts in their own order.
        Revert::Group(inner) => inner.into_iter().for_each(|part| absorb(parts, part)),
        Revert::Tiles { layer, mut tiles } => {
            let known: HashSet<_> = parts
                .iter()
                .filter_map(|p| match p {
                    Revert::Tiles { layer: l, tiles } if *l == layer => Some(tiles),
                    _ => None,
                })
                .flatten()
                .map(|(key, _)| *key)
                .collect();
            tiles.retain(|(key, _)| !known.contains(key));
            if !tiles.is_empty() {
                parts.push(Revert::Tiles { layer, tiles });
            }
        }
        Revert::MaskTiles { layer, mut tiles } => {
            let known: HashSet<_> = parts
                .iter()
                .filter_map(|p| match p {
                    Revert::MaskTiles { layer: l, tiles } if *l == layer => Some(tiles),
                    _ => None,
                })
                .flatten()
                .map(|(key, _)| *key)
                .collect();
            tiles.retain(|(key, _)| !known.contains(key));
            if !tiles.is_empty() {
                parts.push(Revert::MaskTiles { layer, tiles });
            }
        }
        other => {
            if !parts.iter().any(|p| slot(p) == slot(&other)) {
                parts.push(other);
            }
        }
    }
}

/// Which single value a record restores. Tiles are left out: one record holds
/// many of them, and [`absorb`] compares them one by one.
fn slot(revert: &Revert) -> Option<(&'static str, Option<LayerId>)> {
    Some(match revert {
        Revert::CanvasBackground(_) => ("background", None),
        Revert::EffectColor(_) => ("effect color", None),
        Revert::Print { .. } => ("print", None),
        Revert::Selection { .. } => ("selection", None),
        Revert::MaskEnabled { layer, .. } => ("mask enabled", Some(*layer)),
        Revert::Props { layer, .. } => ("props", Some(*layer)),
        Revert::Text { layer, .. } => ("text", Some(*layer)),
        Revert::SymmetryRuler { layer, .. } => ("symmetry", Some(*layer)),
        Revert::PerspectiveRuler { layer, .. } => ("perspective", Some(*layer)),
        Revert::Grid { layer, .. } => ("grid", Some(*layer)),
        Revert::Linework { layer, .. } => ("linework", Some(*layer)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Command, Editor, Outcome};
    use crate::color::Color;
    use crate::document::Document;
    use crate::layer::Target;
    use crate::linework::{PenNode, PenStyle};
    use proptest::prelude::*;

    /// A pen layer with one line across two tiles.
    fn pen_editor() -> (Editor, crate::LayerId, u32) {
        let mut ed = Editor::new(Document::new(512, 256, None).unwrap());
        let Outcome::LayerAdded { layer } = ed
            .apply(Command::AddPenLayer {
                name: None,
                above: None,
                parent: None,
            })
            .unwrap()
        else {
            panic!("no layer")
        };
        let Outcome::PathAdded { path, .. } = ed.apply(pen_path(layer)).unwrap() else {
            panic!("no path")
        };
        (ed, layer, path)
    }

    fn pen_path(layer: crate::LayerId) -> Command {
        Command::PenPath {
            layer,
            nodes: vec![PenNode::at(40.0, 100.0), PenNode::at(480.0, 120.0)],
            closed: false,
            style: PenStyle {
                size: 20.0,
                ..Default::default()
            },
            curve: Default::default(),
            symmetry: None,
        }
    }

    fn drag(layer: crate::LayerId, path: u32) -> Command {
        Command::MovePenPaths {
            layer,
            paths: vec![path],
            dx: 0.5,
            dy: 1.0,
        }
    }

    /// The memory a drag holds must not depend on how long it lasts. As
    /// separate records (which is what a merged step used to collect) the same
    /// moves hold many times as much.
    #[test]
    fn a_long_pen_drag_holds_no_more_undo_memory_than_a_short_one() {
        let held = |moves: usize, merge: bool| {
            let (mut ed, layer, path) = pen_editor();
            let before = ed.history_memory();
            for _ in 0..moves {
                if merge {
                    ed.apply_merging(drag(layer, path), 7).unwrap();
                } else {
                    ed.apply(drag(layer, path)).unwrap();
                }
            }
            ed.history_memory() - before
        };
        let (short, long) = (held(2, true), held(30, true));
        assert!(held(30, false) > long * 5);
        assert!(short > 0);
        // The line crosses at most one more row of tiles while it moves.
        assert!(
            long <= short * 2,
            "{long} bytes after 30 moves, {short} after 2"
        );
    }

    /// What a drag can be made of here: every command the window merges that
    /// this editor can take, plus one (adding a layer) that must not be folded.
    fn step(
        kind: u8,
        amount: u8,
        raster: crate::LayerId,
        layer: crate::LayerId,
        path: u32,
    ) -> Command {
        match kind {
            0 => drag(layer, path),
            1 => Command::SetLayer {
                layer,
                name: None,
                opacity: Some(f32::from(amount) / 255.0),
                visible: None,
                blend: None,
                clipping: None,
                pass_through: None,
                locks: None,
                selection_source: None,
            },
            2 => Command::SetPenStyle {
                layer,
                paths: vec![path],
                color: Some(Color([amount, 0, 90])),
                size: Some(4.0 + f32::from(amount) / 16.0),
                density: None,
                hardness: None,
                binary: None,
            },
            3 => Command::SelectRect {
                x0: 0.0,
                y0: 0.0,
                x1: f64::from(amount) + 2.0,
                y1: 80.0,
                combine: crate::selection::Combine::Replace,
            },
            4 => Command::Fill {
                layer: raster,
                color: Color([amount, 200, 0]),
                opacity: 1.0,
                target: Target::Pixels,
            },
            5 => Command::ResizeCanvas {
                width: 400 + u32::from(amount),
                height: 256,
                anchor: crate::command::Anchor::TopLeft,
            },
            _ => Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            },
        }
    }

    /// Everything a user can see of a document.
    fn look(ed: &Editor) -> (Vec<u8>, String) {
        let doc = ed.document();
        let layers: Vec<_> = doc
            .walk()
            .into_iter()
            .map(|l| (l.id, l.props.clone(), l.linework.clone()))
            .collect();
        let mut selected: Vec<_> = doc.selection.tiles.keys().collect();
        selected.sort();
        (doc.render_rgba8(), format!("{layers:?} {selected:?}"))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]
        /// One merged step must undo and redo to exactly what the same
        /// commands give as separate steps, whatever they are and in any
        /// order, including those that switch folding off.
        #[test]
        fn a_merged_step_undoes_and_redoes_like_separate_ones(
            steps in prop::collection::vec((0u8..7, any::<u8>()), 1..7)
        ) {
            let (mut merged, layer, path) = pen_editor();
            // the canvas starts with one raster layer at the bottom
            let raster = merged.document().layers[0].id;
            let (start, state) = (look(&merged), merged.state_id());
            for (kind, amount) in &steps {
                // Some are refused (e.g. a selection hides the target): then
                // nothing is recorded, which is part of what is tested.
                let _ = merged.apply_merging(step(*kind, *amount, raster, layer, path), 9);
            }
            let end = look(&merged);
            if merged.state_id() != state {
                for _ in 0..2 {
                    merged.undo().unwrap();
                    prop_assert!(look(&merged) == start, "undo differs");
                    merged.redo().unwrap();
                    prop_assert!(look(&merged) == end, "redo differs");
                }
            }
        }
    }
}
