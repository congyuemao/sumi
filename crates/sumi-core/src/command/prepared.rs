//! Results worked out before a command is applied (a filter dialog's preview,
//! a stroke drawn live) and reused when it is: the command is still recorded
//! as itself, so undo, the journal and recovery see no difference.

use std::collections::HashMap;

use super::{Command, Editor, PreparedEffect, Revert, check_locks, tree};
use crate::error::Result;
use crate::layer::{LayerId, Target};
use crate::stroke::StrokeBuilder;
use crate::tile::{Tile, TileKey};

/// What a stroke drawn live started from: the editor, its state and the
/// brush resources (textures, bristles) loaded at the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrokeStart {
    instance: u64,
    state: u64,
    textures: u64,
}

/// A pixel stroke's replacement tiles, painted live from a [`StrokeStart`]
/// (made by [`Editor::prepare_live_stroke`]).
pub struct PreparedStroke {
    start: StrokeStart,
    layer: LayerId,
    /// The command these tiles answer. Compared as a whole on commit: the
    /// command is what gets recorded, so tiles painted for another one would
    /// make the journal disagree with the picture.
    cmd: Command,
    tiles: HashMap<TileKey, Tile>,
}

/// A result for [`Editor::apply_prepared`].
pub enum Prepared {
    Effect(PreparedEffect),
    Stroke(PreparedStroke),
}

impl From<PreparedEffect> for Prepared {
    fn from(p: PreparedEffect) -> Self {
        Prepared::Effect(p)
    }
}

impl From<PreparedStroke> for Prepared {
    fn from(p: PreparedStroke) -> Self {
        Prepared::Stroke(p)
    }
}

impl Prepared {
    pub(super) fn matches(&self, editor: &Editor, cmd: &Command) -> bool {
        match self {
            Prepared::Effect(p) => p.matches(editor, cmd),
            Prepared::Stroke(p) => p.start == editor.stroke_start() && p.cmd == *cmd,
        }
    }

    pub(super) fn commit(self, doc: &mut crate::Document) -> Result<Revert> {
        match self {
            Prepared::Effect(p) => p.commit(doc),
            Prepared::Stroke(p) => tree::install_stroke(doc, p.layer, p.tiles),
        }
    }
}

impl Editor {
    /// Note what a stroke about to be drawn live starts from (see
    /// [`Self::prepare_live_stroke`]).
    pub fn stroke_start(&self) -> StrokeStart {
        StrokeStart {
            instance: self.instance(),
            state: self.state_id(),
            textures: crate::texture::generation(),
        }
    }

    /// Finish a stroke drawn live with `builder` since `start`, for
    /// [`Self::apply_prepared`] with `cmd` (the [`Command::Stroke`] of the
    /// builder's points). Replaying the points gives the pixels the builder
    /// already holds, so applying reuses them instead of painting the stroke
    /// again. `None` (apply `cmd` as usual) for a stroke on a mask or the
    /// selection, or when anything the stroke depends on changed since
    /// `start`: the document, the brush resources or the builder's setup.
    /// Either way the command is recorded as itself.
    pub fn prepare_live_stroke(
        &self,
        cmd: &Command,
        start: StrokeStart,
        mut builder: StrokeBuilder,
    ) -> Option<PreparedStroke> {
        let Command::Stroke {
            layer,
            brush,
            points,
            target: Target::Pixels,
            symmetry,
        } = cmd
        else {
            return None;
        };
        let doc = self.document();
        if start != self.stroke_start()
            || points.is_empty()
            || check_locks(doc, cmd).is_err()
            || !builder.paints_pixels_as(
                brush,
                (doc.width, doc.height),
                &doc.selection_arc(),
                *symmetry,
            )
        {
            return None;
        }
        let l = doc.raster(*layer).ok()?;
        builder.finish(l);
        Some(PreparedStroke {
            start,
            layer: *layer,
            cmd: cmd.clone(),
            tiles: builder.into_tiles(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::Document;
    use crate::brush::{BrushParams, StrokePoint, ToolKind};
    use crate::color::Color;
    use crate::symmetry::Symmetry;

    fn painted_doc() -> Document {
        let mut doc = Document::new(600, 400, Some(Color::WHITE)).unwrap();
        let id = doc.layers[0].id;
        let l = doc.layer_mut(id).unwrap();
        // something to mix with, across tile edges, with soft alpha
        for y in 0..400 {
            for x in 200..330 {
                let a = 0.4 + 0.6 * ((x + y) % 7) as f32 / 6.0;
                l.set_pixel(x, y, [0.1 * a, 0.2 * a, 0.7 * a, a]);
            }
        }
        doc
    }

    fn points(n: usize) -> Vec<StrokePoint> {
        (0..n)
            .map(|i| {
                let t = i as f32 / n as f32;
                StrokePoint {
                    x: 20.0 + t * 560.0,
                    y: 200.0 + (t * 9.0).sin() * 150.0,
                    pressure: 0.3 + 0.7 * (t * 5.0).cos().abs(),
                    tip_angle: None,
                }
            })
            .collect()
    }

    /// Commit `cmd` both ways: from a live builder (as the window does) and
    /// by replaying it. Returns the two editors and whether the live result
    /// was reused.
    fn both_ways(doc: &Document, cmd: &Command) -> (Editor, Editor, bool) {
        let Command::Stroke {
            layer,
            brush,
            points,
            target,
            symmetry,
        } = cmd
        else {
            unreachable!()
        };
        let mut live = Editor::new(doc.clone());
        let start = live.stroke_start();
        let mut builder = StrokeBuilder::for_target(brush.clone(), live.document(), *target)
            .unwrap()
            .with_symmetry(*symmetry);
        for &p in points {
            builder
                .push(live.document().layer(*layer).unwrap(), p)
                .unwrap();
        }
        let prepared = live.prepare_live_stroke(cmd, start, builder);
        let reused = prepared.is_some();
        match prepared {
            Some(p) => live.apply_prepared(cmd.clone(), p).unwrap(),
            None => live.apply(cmd.clone()).unwrap(),
        };
        let mut replayed = Editor::new(doc.clone());
        replayed.apply(cmd.clone()).unwrap();
        (live, replayed, reused)
    }

    #[test]
    fn a_live_stroke_commits_the_pixels_a_replay_paints() {
        // another test changing the asset folders in the middle of a stroke
        // would (rightly) make it be replayed instead of reused
        let _roots = crate::texture::ROOT_TEST
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let base = painted_doc();
        let id = base.layers[0].id;
        let mut selected = base.clone();
        selected.selection = Arc::new(crate::selection::rect(50., 60., 450., 330.));
        let mirror = Some(Symmetry::Line {
            center: [300., 200.],
            angle: 1.2,
        });
        for tool in ToolKind::ALL {
            for (doc, symmetry, n) in [
                (&base, None, 400),
                (&selected, None, 120),
                (&base, mirror, 120),
            ] {
                let cmd = Command::Stroke {
                    layer: id,
                    brush: BrushParams {
                        size: 60.0,
                        density: 0.7,
                        color: Color([200, 30, 60]),
                        ..tool.preset()
                    },
                    points: points(n),
                    target: Target::Pixels,
                    symmetry,
                };
                let (mut live, mut replayed, reused) = both_ways(doc, &cmd);
                assert!(reused, "{tool:?}");
                let painted = replayed.document().layers[0].tiles.clone();
                let a = &live.document().layers[0].tiles;
                assert!(*a != doc.layers[0].tiles, "{tool:?} painted nothing");
                assert!(*a == painted, "{tool:?} {symmetry:?} {n}");
                live.undo().unwrap();
                replayed.undo().unwrap();
                assert!(live.document().layers[0].tiles == doc.layers[0].tiles);
                assert!(replayed.document().layers[0].tiles == doc.layers[0].tiles);
                live.redo().unwrap();
                assert!(live.document().layers[0].tiles == painted, "{tool:?} redo");
            }
        }
    }

    #[test]
    fn a_live_stroke_is_replayed_when_its_start_no_longer_holds() {
        let doc = painted_doc();
        let id = doc.layers[0].id;
        let brush = ToolKind::Brush.preset();
        let stroke = |brush: &BrushParams, target, symmetry| Command::Stroke {
            layer: id,
            brush: brush.clone(),
            points: points(20),
            target,
            symmetry,
        };
        let cmd = stroke(&brush, Target::Pixels, None);
        let builder = |ed: &Editor| {
            let mut b =
                StrokeBuilder::for_target(brush.clone(), ed.document(), Target::Pixels).unwrap();
            for p in points(20) {
                b.push(ed.document().layer(id).unwrap(), p).unwrap();
            }
            b
        };
        // the document changed since the stroke began
        let mut ed = Editor::new(doc.clone());
        let start = ed.stroke_start();
        let b = builder(&ed);
        ed.apply(cmd.clone()).unwrap();
        assert!(ed.prepare_live_stroke(&cmd, start, b).is_none());
        // a start from another editor
        let other = Editor::new(doc.clone());
        let ed = Editor::new(doc.clone());
        assert!(
            ed.prepare_live_stroke(&cmd, other.stroke_start(), builder(&ed))
                .is_none()
        );
        // a builder made for another brush, size or symmetry
        let ed = Editor::new(doc.clone());
        let thin = BrushParams {
            size: 3.0,
            ..brush.clone()
        };
        let thin = stroke(&thin, Target::Pixels, None);
        assert!(
            ed.prepare_live_stroke(&thin, ed.stroke_start(), builder(&ed))
                .is_none()
        );
        let line = Symmetry::Line {
            center: [1., 1.],
            angle: 0.,
        };
        let mirrored = stroke(&brush, Target::Pixels, Some(line));
        assert!(
            ed.prepare_live_stroke(&mirrored, ed.stroke_start(), builder(&ed))
                .is_none()
        );
        // a locked layer: replaying reports the lock
        let mut locked = doc.clone();
        locked.layers[0].props.locks.paint = true;
        let mut ed = Editor::new(locked);
        let b = StrokeBuilder::for_target(brush.clone(), ed.document(), Target::Pixels).unwrap();
        assert!(ed.prepare_live_stroke(&cmd, ed.stroke_start(), b).is_none());
        assert!(ed.apply(cmd.clone()).is_err());
        // strokes on a mask are replayed
        let mut masked = doc.clone();
        masked.layers[0].mask = Some(crate::LayerMask::new());
        let ed = Editor::new(masked);
        let mask_cmd = stroke(&brush, Target::Mask, None);
        let b = StrokeBuilder::for_target(brush.clone(), ed.document(), Target::Mask).unwrap();
        assert!(
            ed.prepare_live_stroke(&mask_cmd, ed.stroke_start(), b)
                .is_none()
        );
    }
}
