//! "自动" rendering: measure what a frame costs per tile when the CPU or the
//! GPU draws the canvas and use whichever is cheaper, separately for each
//! kind of work (a plain redraw, a one-layer preview), since the CPU's
//! preview cache changes the balance.
//! Both displays stay up to date (invalidation reaches both), so switching
//! costs only the tiles the other side has not drawn yet.
//! A frame's cost is all of its CPU time (eframe reports it a frame later),
//! not only the compositing: uploading CPU tiles, the navigator catching up
//! and everything else the chosen side makes the frame do count. For the
//! GPU it is the longer of that and the GPU's own work (see
//! `GpuDisplay::end_frame`).

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Work {
    /// Undo, layer changes, panning into new tiles...
    Plain,
    /// Moving, transforming or a gradient on one layer.
    Preview,
}

impl Work {
    pub(crate) fn of(preview: bool) -> Self {
        if preview { Work::Preview } else { Work::Plain }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    Cpu,
    Gpu,
}

/// The other side is used only once it is this much faster (no flip-flop on
/// noise).
const MARGIN: f64 = 0.8;
/// The slower side is measured again after this many frames of work on the
/// faster one (documents change: more layers, a bigger view).
const RETRY: u32 = 60;
/// Weight of a new measurement.
const WEIGHT: f64 = 0.3;
/// The first measurements of a side keep their minimum: a first frame
/// carries one-off costs (a driver compiling, caches filling) that later
/// frames do not, and a single outlier must not decide for a minute.
const EARLY: u32 = 3;
/// Measurements of each side before the faster is chosen.
const TRIES: u32 = 2;

#[derive(Clone, Copy, Debug, Default)]
struct Estimate {
    /// Milliseconds per tile.
    ms: f64,
    samples: u32,
    /// Frames of work done by the other side since this was measured.
    age: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Choice {
    /// Per work kind, CPU then GPU.
    cost: [[Estimate; 2]; 2],
    using: [Option<Backend>; 2],
}

fn side(b: Backend) -> usize {
    match b {
        Backend::Cpu => 0,
        Backend::Gpu => 1,
    }
}

impl Choice {
    /// Which side draws this frame's `work`.
    pub(crate) fn pick(&mut self, work: Work) -> Backend {
        let [cpu, gpu] = self.costs(work);
        let samples = self.samples(work);
        // try both first: the CPU (always possible), then the GPU
        if samples[0] == 0 {
            return Backend::Cpu;
        }
        if samples[1] < TRIES {
            return Backend::Gpu;
        }
        if samples[0] < TRIES {
            return Backend::Cpu;
        }
        let current = self.using[work as usize].unwrap_or(if gpu < cpu {
            Backend::Gpu
        } else {
            Backend::Cpu
        });
        let (mine, other, other_side) = match current {
            Backend::Cpu => (cpu, gpu, Backend::Gpu),
            Backend::Gpu => (gpu, cpu, Backend::Cpu),
        };
        let next = if other < mine * MARGIN {
            other_side
        } else {
            current
        };
        self.using[work as usize] = Some(next);
        let loser = if next == Backend::Cpu {
            Backend::Gpu
        } else {
            Backend::Cpu
        };
        if self.cost[work as usize][side(loser)].age >= RETRY {
            return loser;
        }
        next
    }

    /// What [`Choice::pick`] would answer, without counting a frame.
    pub(crate) fn peek(&self, work: Work) -> Backend {
        self.clone().pick(work)
    }

    /// A frame in which `backend` drew `tiles` of `work` cost `took`.
    /// Frames that drew nothing teach nothing.
    pub(crate) fn record(&mut self, work: Work, backend: Backend, took: Duration, tiles: usize) {
        if tiles == 0 {
            return;
        }
        let per = took.as_secs_f64() * 1000.0 / tiles as f64;
        let e = &mut self.cost[work as usize][side(backend)];
        e.ms = if e.samples == 0 {
            per
        } else if e.samples < EARLY {
            e.ms.min(per)
        } else {
            e.ms * (1.0 - WEIGHT) + per * WEIGHT
        };
        e.samples += 1;
        e.age = 0;
        self.drew(work, backend, tiles);
    }

    /// `tiles` drawn by `backend` without a measurement: they count towards
    /// measuring the other side again.
    pub(crate) fn drew(&mut self, work: Work, backend: Backend, tiles: usize) {
        if tiles == 0 {
            return;
        }
        let other = &mut self.cost[work as usize][1 - side(backend)];
        other.age = other.age.saturating_add(1);
    }

    /// Measurements so far, CPU then GPU.
    pub(crate) fn samples(&self, work: Work) -> [u32; 2] {
        self.cost[work as usize].map(|e| e.samples)
    }

    /// Milliseconds per tile, CPU then GPU.
    pub(crate) fn costs(&self, work: Work) -> [f64; 2] {
        self.cost[work as usize].map(|e| e.ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: f64) -> Duration {
        Duration::from_secs_f64(v / 1000.0)
    }

    /// Measure both sides `TRIES` times.
    fn tried(c: &mut Choice, work: Work, cpu: f64, gpu: f64) {
        for _ in 0..TRIES {
            c.record(work, Backend::Cpu, ms(cpu), 1);
            c.record(work, Backend::Gpu, ms(gpu), 1);
        }
    }

    #[test]
    fn tries_both_then_keeps_the_faster() {
        let mut c = Choice::default();
        assert_eq!(c.pick(Work::Plain), Backend::Cpu);
        c.record(Work::Plain, Backend::Cpu, ms(40.0), 4);
        // the GPU is tried until it has been measured twice
        for _ in 0..TRIES {
            assert_eq!(c.pick(Work::Plain), Backend::Gpu);
            c.record(Work::Plain, Backend::Gpu, ms(12.0), 4);
        }
        assert_eq!(c.pick(Work::Plain), Backend::Cpu);
        c.record(Work::Plain, Backend::Cpu, ms(40.0), 4);
        for _ in 0..RETRY {
            assert_eq!(c.pick(Work::Plain), Backend::Gpu);
            c.record(Work::Plain, Backend::Gpu, ms(12.0), 4);
        }
        // the slower side is measured again now and then
        assert_eq!(c.pick(Work::Plain), Backend::Cpu);
        c.record(Work::Plain, Backend::Cpu, ms(40.0), 4);
        assert_eq!(c.pick(Work::Plain), Backend::Gpu);
        // each kind of work has its own answer
        assert_eq!(c.pick(Work::Preview), Backend::Cpu);
    }

    #[test]
    fn a_slow_first_frame_does_not_decide() {
        // the GPU's first frame paid for uploads and a driver compiling
        let mut c = Choice::default();
        c.record(Work::Plain, Backend::Cpu, ms(6.0), 10);
        c.record(Work::Plain, Backend::Gpu, ms(58.0), 10);
        assert_eq!(c.pick(Work::Plain), Backend::Gpu);
        c.record(Work::Plain, Backend::Gpu, ms(3.5), 10);
        c.record(Work::Plain, Backend::Cpu, ms(6.0), 10);
        assert_eq!(c.pick(Work::Plain), Backend::Gpu);
        let [cpu, gpu] = c.costs(Work::Plain);
        assert!((gpu - 0.35).abs() < 1e-9 && (cpu - 0.6).abs() < 1e-9);
    }

    #[test]
    fn switches_only_for_a_clear_win_and_follows_change() {
        let mut c = Choice::default();
        tried(&mut c, Work::Preview, 10.0, 9.0);
        // the early minimum: 9 against 10 is no clear win, so the
        // first choice is the cheaper one and stays
        assert_eq!(c.pick(Work::Preview), Backend::Gpu);
        // CPU becomes slightly faster: not enough to switch
        for _ in 0..3 {
            c.record(Work::Preview, Backend::Cpu, ms(8.0), 1);
        }
        assert_eq!(c.pick(Work::Preview), Backend::Gpu);
        // GPU becomes much slower (a document with many more layers)
        for _ in 0..10 {
            c.record(Work::Preview, Backend::Gpu, ms(30.0), 1);
        }
        assert_eq!(c.pick(Work::Preview), Backend::Cpu);
        // nothing drawn, nothing learned
        let before = c.costs(Work::Preview);
        c.record(Work::Preview, Backend::Cpu, ms(500.0), 0);
        assert_eq!(c.costs(Work::Preview), before);
    }

    #[test]
    fn unmeasured_frames_still_age_the_other_side() {
        let mut c = Choice::default();
        tried(&mut c, Work::Preview, 30.0, 10.0);
        assert_eq!(c.pick(Work::Preview), Backend::Gpu);
        for _ in 0..RETRY {
            c.drew(Work::Preview, Backend::Gpu, 10);
        }
        assert_eq!(c.pick(Work::Preview), Backend::Cpu);
    }

    #[test]
    fn due_gpu_retry_waits_for_a_measurement() {
        let mut c = Choice::default();
        let work = Work::Preview;
        tried(&mut c, work, 1.0, 5.0);
        for _ in 0..EARLY {
            c.record(work, Backend::Gpu, ms(5.0), 1);
        }
        for _ in 0..RETRY {
            assert_eq!(c.pick(work), Backend::Cpu);
            c.record(work, Backend::Cpu, ms(1.0), 1);
        }
        assert_eq!(c.pick(work), Backend::Gpu);
        // a frame that uploaded (not measured) keeps the retry due
        c.drew(work, Backend::Gpu, 1);
        assert_eq!(c.pick(work), Backend::Gpu);
        c.record(work, Backend::Gpu, ms(5.0), 1);
        assert_eq!(c.pick(work), Backend::Cpu);
    }
}
