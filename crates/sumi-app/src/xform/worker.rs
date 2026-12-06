//! The raster transform preview runs on a background thread, as in SAI 2
//! (build 2024-08-14). Each drag move queues a preview job. Releasing the
//! mouse returns immediately while the worker makes the full-quality preview.
//! The canvas shows the last preview until a newer one arrives.
//!
//! sumi's own choices: one thread per open transform frame, requests are
//! "latest wins" (requests that arrive while one is computed are dropped
//! except the newest), and results come back over a channel the UI polls.

use std::sync::{Arc, mpsc};

use eframe::egui;
use sumi_core::gridwarp::{self, GridWarp};
use sumi_core::resample::Mode;
use sumi_core::selection::{Mask, Tiles};
use sumi_core::transform::drag::{self, DragSource, DragTarget};
use sumi_core::transform::{self, Moved, Warp};
use sumi_core::{Document, LayerId};

use super::{Preview, mask_as_tiles, raster_preview};

/// What a preview moves (owned, to send to the thread).
#[derive(Clone)]
pub enum Target {
    Warp(Warp),
    Grid(GridWarp),
}

impl Target {
    fn as_drag(&self) -> DragTarget<'_> {
        match self {
            Target::Warp(w) => DragTarget::Warp(*w),
            Target::Grid(g) => DragTarget::Grid(g),
        }
    }

    fn run(&self, src: &Tiles, sel: &Mask, mode: Mode) -> Moved {
        match self {
            Target::Warp(w) => transform::warp_pixels(src, sel, *w, mode),
            Target::Grid(g) => gridwarp::warp_pixels(src, sel, g, mode),
        }
    }
}

/// One preview to compute.
#[derive(Clone)]
pub enum Job {
    /// While a handle is dragged: the drag preview at a pyramid level, with
    /// the drag kernel.
    Drag {
        target: Target,
        level: u32,
        mode: Mode,
    },
    /// The stationary preview: the exact warp with the preview kernel.
    Still { target: Target, mode: Mode },
}

/// The layer's pixels, mask and the selection, copied when the worker
/// starts (the document does not change while the frame is open).
struct Source {
    layer: LayerId,
    tiles: Tiles,
    mask: Option<Tiles>,
    sel: Arc<Mask>,
    canvas: (u32, u32),
}

/// A drag source with the source rectangle it was made for.
type Kept = Option<((i32, i32, i32, i32), DragSource)>;

/// The drag sources of the pixels and of the mask, each kept while its own
/// source rectangle stays the same (switching between the grid and the
/// other modes changes the pixels' and the mask's rectangles differently).
#[derive(Default)]
struct DragCache {
    pixels: Kept,
    mask: Kept,
}

/// The preview was refused: what the status line says.
fn too_large() -> &'static str {
    crate::i18n::tr("变换范围过大，无法预览（确定时也将被拒绝），请选择较小的区域")
}

/// `src`'s drag source for `target`, from `kept` when the rectangle is the
/// same; `Err` when the area is over the transform limit, `Ok(None)` when
/// nothing moves.
fn source<'a>(
    kept: &'a mut Kept,
    src: &Tiles,
    sel: &Mask,
    target: DragTarget<'_>,
) -> Result<Option<&'a mut DragSource>, &'static str> {
    let Some(bounds) = drag::source_bounds(src, sel, target) else {
        return Ok(None);
    };
    drag::check_area(bounds, target).map_err(|_| too_large())?;
    if kept.as_ref().is_none_or(|(b, _)| *b != bounds) {
        *kept = Some((bounds, DragSource::new(src, sel, bounds)));
    }
    Ok(kept.as_mut().map(|(_, s)| s))
}

impl Source {
    /// The drag preview; `Ok(None)` when nothing moves (the caller then
    /// makes the exact one, which is cheap for an empty layer).
    fn drag(
        &self,
        cache: &mut DragCache,
        target: &Target,
        level: u32,
        mode: Mode,
    ) -> Result<Option<Preview>, &'static str> {
        let t = target.as_drag();
        let Some(pixels) = source(&mut cache.pixels, &self.tiles, &self.sel, t)? else {
            return Ok(None);
        };
        let pixels = pixels.render(t, level, mode, self.canvas);
        let mut out = Preview {
            layer: self.layer,
            ..Default::default()
        };
        out.add_tiles(pixels.tiles, pixels.touched);
        if let Some(m) = &self.mask
            && let Some(ms) = source(&mut cache.mask, m, &self.sel, t)?
        {
            let mf = ms.render(t, level, mode, self.canvas);
            out.add_mask(mf.tiles, mf.touched);
        }
        Ok(Some(out))
    }

    /// The exact preview (refused over the transform limit, like the
    /// commit).
    fn still(&self, target: &Target, mode: Mode) -> Result<Preview, &'static str> {
        let t = target.as_drag();
        for src in std::iter::once(&self.tiles).chain(&self.mask) {
            if let Some(b) = drag::source_bounds(src, &self.sel, t) {
                drag::check_area(b, t).map_err(|_| too_large())?;
            }
        }
        Ok(raster_preview(
            self.layer,
            &self.tiles,
            self.mask.as_ref(),
            |src| target.run(src, &self.sel, mode),
        ))
    }
}

/// What a job gives: the preview (`None`: the layer is shown unchanged)
/// or why there is none.
pub type Outcome = Result<Option<Preview>, &'static str>;

/// A finished job: the request number, whether it was a drag preview, and
/// its outcome.
type Done = (u64, bool, Outcome);

/// The background thread of one open transform frame.
pub struct Worker {
    state: u64,
    layer: LayerId,
    tx: mpsc::Sender<(u64, Job)>,
    rx: mpsc::Receiver<Done>,
    sent: u64,
    received: u64,
}

impl Worker {
    /// A worker for a raster layer (`None` for vector layers, which keep the
    /// synchronous preview, or when the thread cannot start).
    pub fn start(
        doc: &Document,
        layer: LayerId,
        state: u64,
        ctx: &egui::Context,
    ) -> Option<Worker> {
        let l = doc.layer(layer).ok()?;
        if l.linework.is_some() {
            return None;
        }
        doc.raster(layer).ok()?;
        let source = Source {
            layer,
            tiles: l.tiles.clone(),
            mask: l
                .mask
                .as_ref()
                .filter(|m| !m.hide.tiles.is_empty())
                .map(|m| mask_as_tiles(&m.hide)),
            sel: doc.selection_arc(),
            canvas: (doc.width, doc.height),
        };
        let (tx, jobs) = mpsc::channel::<(u64, Job)>();
        let (done, rx) = mpsc::channel::<Done>();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("transform preview".into())
            .spawn(move || {
                sumi_core::parallelism::enter_background();
                let mut cache = DragCache::default();
                while let Ok(mut next) = jobs.recv() {
                    // latest wins
                    while let Ok(newer) = jobs.try_recv() {
                        next = newer;
                    }
                    let (id, job) = next;
                    let run = || -> Outcome {
                        match &job {
                            Job::Drag {
                                target,
                                level,
                                mode,
                            } => match source.drag(&mut cache, target, *level, *mode)? {
                                Some(p) => Ok(Some(p)),
                                None => source.still(target, *mode).map(Some),
                            },
                            Job::Still { target, mode } => source.still(target, *mode).map(Some),
                        }
                    };
                    // a panic shows the layer unchanged
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
                        .unwrap_or(Ok(None));
                    let drag = matches!(job, Job::Drag { .. });
                    if done.send((id, drag, result)).is_err() {
                        break;
                    }
                    wake.request_repaint();
                }
            })
            .ok()?;
        Some(Worker {
            state,
            layer,
            tx,
            rx,
            sent: 0,
            received: 0,
        })
    }

    /// Made for this document state and layer.
    pub fn matches(&self, state: u64, layer: LayerId) -> bool {
        self.state == state && self.layer == layer
    }

    pub fn send(&mut self, job: Job) {
        self.sent += 1;
        let _ = self.tx.send((self.sent, job));
    }

    /// The newest finished preview, if one arrived since the last poll:
    /// (was a drag preview, the preview).
    pub fn poll(&mut self) -> Option<(bool, Outcome)> {
        let mut newest = None;
        while let Ok((id, drag, p)) = self.rx.try_recv() {
            self.received = id;
            newest = Some((drag, p));
        }
        newest
    }

    /// A request is still being computed (or waiting).
    pub fn busy(&self) -> bool {
        self.received < self.sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::tile::{TILE_I32, Tile, tile_key};

    fn doc_with_square() -> (Document, LayerId) {
        let mut doc = Document::new(600, 500, None).unwrap();
        let layer = doc.layers[0].id;
        let tiles = &mut doc.raster_mut(layer).unwrap().tiles;
        for y in 100..300 {
            for x in 150..400 {
                tiles
                    .entry(tile_key(x, y))
                    .or_insert_with(Tile::transparent)
                    .set(
                        x.rem_euclid(TILE_I32) as usize,
                        y.rem_euclid(TILE_I32) as usize,
                        [0.2, 0.4, 0.6, 1.0],
                    );
            }
        }
        (doc, layer)
    }

    fn wait(w: &mut Worker) -> (bool, Outcome) {
        let start = std::time::Instant::now();
        loop {
            // the newest result, once nothing newer is pending
            if let Some(r) = w.poll()
                && !w.busy()
            {
                return r;
            }
            assert!(start.elapsed().as_secs() < 20, "worker timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn still_preview_is_the_synchronous_one_and_latest_wins() {
        let ctx = egui::Context::default();
        let (doc, layer) = doc_with_square();
        let m = transform::scale_rotate_matrix((1.2, 0.9), 17.0, (10.0, -5.0), (275.0, 200.0));
        let target = Target::Warp(Warp::Affine(m));
        let mut w = Worker::start(&doc, layer, 1, &ctx).expect("raster layer");
        assert!(w.matches(1, layer) && !w.matches(2, layer));
        // a burst of drags, then the stationary request: only the newest
        // needs to arrive, and it is the stationary one
        for level in [0, 1, 2, 3] {
            w.send(Job::Drag {
                target: target.clone(),
                level,
                mode: Mode::Bilinear,
            });
        }
        w.send(Job::Still {
            target: target.clone(),
            mode: Mode::Bicubic,
        });
        let (drag, p) = wait(&mut w);
        assert!(!drag);
        let p = p.unwrap().expect("a preview");
        let sync = super::super::compute_preview(
            &doc,
            layer,
            |s| target.run(s, doc.selection(), Mode::Bicubic),
            |_| None,
        )
        .unwrap();
        assert_eq!(p.touched, sync.touched);
        for k in &p.touched {
            assert_eq!(p.tiles.get(k), sync.tiles.get(k), "tile {k:?}");
        }
    }

    #[test]
    fn drag_preview_comes_back_marked_as_drag() {
        let ctx = egui::Context::default();
        let (doc, layer) = doc_with_square();
        let m = transform::scale_rotate_matrix((1.0, 1.0), 30.0, (0.0, 0.0), (275.0, 200.0));
        let mut w = Worker::start(&doc, layer, 1, &ctx).unwrap();
        w.send(Job::Drag {
            target: Target::Warp(Warp::Affine(m)),
            level: 2,
            mode: Mode::Nearest,
        });
        let (drag, p) = wait(&mut w);
        assert!(drag);
        assert!(!p.unwrap().expect("a preview").touched.is_empty());
    }

    #[test]
    fn far_apart_pixels_refuse_the_preview() {
        let ctx = egui::Context::default();
        let mut doc = Document::new(200, 200, None).unwrap();
        let layer = doc.layers[0].id;
        let tiles = &mut doc.raster_mut(layer).unwrap().tiles;
        for (x, y) in [(0, 0), (65535, 65535)] {
            tiles
                .entry(tile_key(x, y))
                .or_insert_with(Tile::transparent)
                .set(
                    x.rem_euclid(TILE_I32) as usize,
                    y.rem_euclid(TILE_I32) as usize,
                    [1.0; 4],
                );
        }
        let m = transform::scale_rotate_matrix((1.0, 1.0), 5.0, (0.0, 0.0), (0.0, 0.0));
        let mut w = Worker::start(&doc, layer, 1, &ctx).unwrap();
        for job in [
            Job::Drag {
                target: Target::Warp(Warp::Affine(m)),
                level: 0,
                mode: Mode::Bilinear,
            },
            Job::Still {
                target: Target::Warp(Warp::Affine(m)),
                mode: Mode::Bilinear,
            },
        ] {
            w.send(job);
            let (_, outcome) = wait(&mut w);
            assert_eq!(outcome.err(), Some(too_large()));
        }
    }

    #[test]
    fn mask_source_follows_its_own_rectangle_across_modes() {
        use sumi_core::gridwarp::GridKind;
        use sumi_core::layer::LayerMask;
        // a mask hiding the pixels and a ring around them (review 060 app #5)
        let mut doc = Document::new(16, 8, None).unwrap();
        let layer = doc.layers[0].id;
        let l = doc.raster_mut(layer).unwrap();
        let mut mask = LayerMask::new();
        for y in 2..6 {
            for x in 3..9 {
                mask.hide_mut().set(x, y, 1.0);
            }
        }
        l.mask = Some(mask);
        sumi_core::selection::write_pixels(&mut l.tiles, 4, 2, 4, 4, &[[1.0; 4]; 16]);
        let ctx = egui::Context::default();
        let grid = GridWarp::new([4.0, 2.0, 8.0, 6.0], 1, 1, GridKind::Mesh);
        let shift = Target::Warp(Warp::Affine([1.0, 0.0, 0.5, 0.0, 1.0, 0.0]));
        let drag = |t: Target| Job::Drag {
            target: t,
            level: 0,
            mode: Mode::Bilinear,
        };
        let mut reused = Worker::start(&doc, layer, 1, &ctx).unwrap();
        reused.send(drag(Target::Grid(grid)));
        wait(&mut reused).1.unwrap();
        reused.send(drag(shift.clone()));
        let a = wait(&mut reused).1.unwrap().unwrap();
        let mut fresh = Worker::start(&doc, layer, 1, &ctx).unwrap();
        fresh.send(drag(shift));
        let b = wait(&mut fresh).1.unwrap().unwrap();
        let alpha = |p: &Preview| doc.render_tile_rgba8((0, 0), Some(&p.as_stroke_preview()));
        assert_eq!(alpha(&a), alpha(&b));
    }
}
