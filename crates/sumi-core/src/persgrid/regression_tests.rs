//! Exact-result regression sweep for the perspective grid and ruler edits.
//!
//! Every result of the edits below, over a fixed set of hand-picked and
//! pseudo-random inputs, is folded into one FNV-1a hash: f64 values by their
//! bits, indices, and whether an edit returned `None`. A rewrite of these
//! edits that keeps the recorded hash keeps every result bit for bit.

use super::*;
use crate::persruler::PerspectiveRuler;

struct Fnv {
    hash: u64,
    cases: u64,
}

impl Fnv {
    fn new() -> Self {
        Self {
            hash: 0xcbf2_9ce4_8422_2325,
            cases: 0,
        }
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.hash ^= u64::from(b);
            self.hash = self.hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    fn f64(&mut self, v: f64) {
        self.u64(v.to_bits());
    }
    fn point(&mut self, p: Point) {
        self.f64(p[0]);
        self.f64(p[1]);
    }
    fn case(&mut self) {
        self.cases += 1;
        self.u64(0x5eed_ca5e);
    }
    fn none(&mut self) {
        self.u64(0x0000_dead);
    }
    fn grid(&mut self, g: &PerspectiveGrid) {
        self.u64(u64::from(g.points));
        self.u64(g.surface as u64);
        for n in g.divisions {
            self.u64(u64::from(n));
        }
        for v in [g.depth_distance, g.depth_ratio, g.angle] {
            self.f64(v);
        }
        for p in [g.offset, g.anchor, g.red].into_iter().chain(g.corners) {
            self.point(p);
        }
        self.bytes(&[u8::from(g.red_finite), u8::from(g.fixed)]);
        self.bytes(&g.detect);
        self.bytes(&g.snap);
        self.u64(g.extra.len() as u64);
        self.bytes(&g.extra);
    }
    fn maybe_grid(&mut self, g: &Option<PerspectiveGrid>) {
        match g {
            Some(g) => self.grid(g),
            None => self.none(),
        }
    }
    fn ruler(&mut self, r: &PerspectiveRuler) {
        self.u64(u64::from(r.points));
        self.f64(r.angle);
        self.f64(r.shear);
        self.point(r.offset);
        for p in r.controls {
            self.point(p);
        }
        self.bytes(&r.fixed.map(u8::from));
        self.bytes(&r.detect);
        self.u64(r.extra.len() as u64);
        self.bytes(&r.extra);
    }
    fn maybe_ruler(&mut self, r: &Option<PerspectiveRuler>) {
        match r {
            Some(r) => self.ruler(r),
            None => self.none(),
        }
    }
    fn lines(&mut self, lines: &[GridLine]) {
        self.u64(lines.len() as u64);
        for l in lines {
            self.point(l.a);
            self.point(l.b);
            self.u64(l.axis as u64);
            self.bytes(&[u8::from(l.border)]);
        }
    }
}

/// Knuth's MMIX linear congruential generator.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 11
    }
    /// Uniform in [0, 1).
    fn unit(&mut self) -> f64 {
        self.next() as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn point(&mut self, lo: f64, hi: f64) -> Point {
        [self.range(lo, hi), self.range(lo, hi)]
    }
}

fn edit_fixture() -> PerspectiveGrid {
    let mut g = PerspectiveGrid::square(3, [0., 0.], 80.);
    g.red = [160., -190.];
    g.divisions = [4, 5, 6];
    g.angle = 0.2;
    g.offset = [17., 21.];
    g.fixed = true;
    g.detect = [3, 135];
    g.snap = [1, 2];
    g.extra = b"test\0\0\0\0".to_vec();
    g
}

fn image_of_square() -> PerspectiveGrid {
    let mut g = PerspectiveGrid::new(3, 200, 200);
    g.corners = [
        [0.0, 0.0],
        [8.0 / 3.0, 0.0],
        [16.0 / 7.0, 12.0 / 7.0],
        [0.0, 2.4],
    ];
    g.red = [3.0, -8.0];
    g
}

/// Hand-picked grids, including exact ties between edge distances in
/// `red_divisions` (symmetric footprints and vanishing points).
fn fixed_grids() -> Vec<PerspectiveGrid> {
    let mut grids = vec![
        edit_fixture(),
        image_of_square(),
        PerspectiveGrid::square(3, [0., 0.], 80.),
        PerspectiveGrid::square(2, [0., 0.], 80.),
        PerspectiveGrid::for_canvas(3, 640, 480),
        PerspectiveGrid::for_canvas(2, 640, 480),
        PerspectiveGrid::for_canvas(3, 3, 2),
        PerspectiveGrid::new(3, 500, 400),
        PerspectiveGrid::new(2, 500, 400),
        PerspectiveGrid::new(3, 400, 400),
    ];
    // Square with the red point on the center, on an axis and on a diagonal.
    for red in [
        [0., 0.],
        [150., 0.],
        [0., -150.],
        [150., 150.],
        [-150., 150.],
        [150., -20.],
        [80., 80.],
    ] {
        for ratio in [0.5, -0.4, 0., -0.0, 0.95, -10.] {
            let mut g = PerspectiveGrid::square(3, [0., 0.], 80.);
            g.red = red;
            g.depth_ratio = ratio;
            grids.push(g);
        }
    }
    // Footprints symmetric about the diagonal y = x, with finite and
    // parallel red.
    for corners in [
        [[0., 0.], [4., 1.], [5., 5.], [1., 4.]],
        [[0., 0.], [40., 10.], [50., 50.], [10., 40.]],
        [[0., 0.], [40., -10.], [30., 30.], [-10., 40.]],
        [[-30., -30.], [30., -20.], [20., 20.], [-20., 30.]],
    ] {
        for (red_finite, red) in [
            (true, [100., 100.]),
            (true, [-50., -50.]),
            (true, [20., 20.]),
            (false, [1., 0.]),
            (false, [0.6, 0.8]),
            (false, [-0.6, 0.8]),
        ] {
            for ratio in [0.3, -0.3] {
                let mut g = PerspectiveGrid::square(3, [0., 0.], 1.);
                g.corners = corners;
                g.red_finite = red_finite;
                g.red = red;
                g.depth_ratio = ratio;
                g.depth_distance = 25.;
                grids.push(g);
            }
        }
    }
    let mut parallel = PerspectiveGrid::square(3, [0., 0.], 80.);
    parallel.red_finite = false;
    parallel.red = [1., 0.];
    grids.push(parallel.clone());
    parallel.red = [0., 1.];
    parallel.depth_distance = -40.;
    grids.push(parallel);
    let mut flat = PerspectiveGrid::square(3, [0., 0.], 80.);
    flat.corners = [[0., 0.], [1., 0.], [2., 0.], [3., 0.]];
    grids.push(flat);
    let mut nan = PerspectiveGrid::square(3, [0., 0.], 80.);
    nan.corners[2] = [f64::NAN, 1.];
    grids.push(nan);
    grids
}

fn random_grid(rng: &mut Lcg) -> PerspectiveGrid {
    let center = rng.point(-300., 300.);
    let half = rng.range(5., 200.);
    let mut g = PerspectiveGrid::square(
        if rng.chance(85) {
            3
        } else {
            2 + 2 * rng.below(2) as u32 - u32::from(rng.chance(50))
        },
        center,
        half,
    );
    let jitter = half * rng.range(0., 0.9);
    for c in &mut g.corners {
        *c = add(*c, rng.point(-jitter, jitter));
    }
    if rng.chance(20) {
        // A trapezoid: one pair of edges stays parallel.
        g.corners[3][1] = g.corners[0][1] + (g.corners[2][1] - g.corners[1][1]);
    }
    g.red_finite = rng.chance(75);
    g.red = if g.red_finite {
        if rng.chance(10) {
            g.center().unwrap_or(center)
        } else {
            add(center, rng.point(-2000., 2000.))
        }
    } else {
        let a = rng.range(0., std::f64::consts::TAU);
        let len = if rng.chance(80) {
            1.
        } else {
            rng.range(0.1, 5.)
        };
        [len * a.cos(), len * a.sin()]
    };
    g.depth_ratio = match rng.below(10) {
        0 => rng.range(-12., -9.),
        1 => rng.range(0.9, 1.1),
        2 => 0.,
        _ => rng.range(-1.5, 0.9),
    };
    g.depth_distance = rng.range(-400., 400.);
    g.anchor = add(center, rng.point(-50., 50.));
    g.angle = if rng.chance(30) {
        0.
    } else {
        rng.range(-4., 4.)
    };
    g.offset = rng.point(-100., 100.);
    g.surface = rng.below(9) as i32 - 1;
    g.divisions = std::array::from_fn(|_| match rng.below(20) {
        0 => 0,
        1 => 101,
        _ => 1 + rng.below(100) as u32,
    });
    g.fixed = rng.chance(50);
    g.detect = [rng.below(256) as u8, rng.below(256) as u8];
    g
}

fn fixed_rulers() -> Vec<PerspectiveRuler> {
    let mut rulers = Vec::new();
    for points in 0..=4 {
        rulers.push(PerspectiveRuler::for_canvas(points, 640, 480));
        rulers.push(PerspectiveRuler::new(points, [10., 20.], 100.));
    }
    let mut tilted = PerspectiveRuler::for_canvas(3, 640, 480);
    tilted.angle = 0.25;
    rulers.push(tilted.clone());
    tilted.shear = 0.3;
    rulers.push(tilted);
    let mut locked = PerspectiveRuler::new(3, [0.; 2], 100.);
    locked.fixed = [true; 3];
    rulers.push(locked.clone());
    // Side corners close to, on, and across the horizon.
    for y in [0., 1e-9, -1e-9, 5., -5., 9.99, 10., 10.01, -10., 30.] {
        let mut r = locked.clone();
        r.controls[0][1] = y;
        rulers.push(r.clone());
        r.controls[1][1] = -y;
        rulers.push(r.clone());
        r.controls[2][1] = 0.;
        rulers.push(r);
    }
    // Red construction through the blue side.
    let mut r = locked.clone();
    r.controls[0][0] = 0.;
    rulers.push(r.clone());
    r.controls[0][0] = 1e-6;
    rulers.push(r);
    // Coincident controls.
    let mut r = locked;
    r.controls = [[0., 50.]; 5];
    rulers.push(r);
    rulers
}

fn random_ruler(rng: &mut Lcg) -> PerspectiveRuler {
    let points = match rng.below(10) {
        0 => 1,
        1 | 2 => 2,
        _ => 3,
    };
    let mut r = PerspectiveRuler::new(points, rng.point(-200., 800.), rng.range(20., 300.));
    if points > 1 || rng.chance(30) {
        for p in &mut r.controls {
            *p = add(*p, rng.point(-60., 60.));
        }
    }
    if rng.chance(25) {
        // Keep both uprights on one horizontal line, as edits do.
        r.controls[4][1] = r.controls[3][1];
    }
    if rng.chance(15) {
        let i = rng.below(2) as usize;
        r.controls[i][1] = r.controls[2][1] * rng.range(-0.15, 0.15);
    }
    if rng.chance(5) {
        r.controls[rng.below(5) as usize][0] = 0.;
    }
    r.angle = if rng.chance(30) {
        0.
    } else {
        rng.range(-3.2, 3.2)
    };
    if rng.chance(20) {
        r.shear = rng.range(-1., 1.);
    }
    r.fixed = std::array::from_fn(|_| rng.chance(40));
    r.detect = [rng.below(256) as u8, rng.below(256) as u8];
    r
}

fn sweep_grid(h: &mut Fnv, rng: &mut Lcg, g: &PerspectiveGrid) {
    h.case();
    h.lines(&g.red_divisions());
    for selection in 0..8u8 {
        h.case();
        let next = g.with_surface(selection);
        h.maybe_grid(&next);
        if let Some(next) = next {
            h.case();
            h.lines(&next.red_divisions());
            let again = rng.below(6) as u8;
            h.case();
            h.maybe_grid(&next.with_surface(again));
        }
    }
    // The same footprint from every stored surface number.
    for surface in -1..=6 {
        let mut s = g.clone();
        s.surface = surface;
        for selection in 0..6u8 {
            h.case();
            h.maybe_grid(&s.with_surface(selection));
        }
    }
}

fn sweep_ruler(h: &mut Fnv, rng: &mut Lcg, r: &PerspectiveRuler, grids: &[PerspectiveGrid]) {
    for i in 0..5 {
        h.case();
        h.bytes(&[u8::from(r.handle_visible(i))]);
    }
    for axis in [Axis::Green, Axis::Blue, Axis::Red] {
        h.case();
        let v = r.vanishing(axis);
        for x in v {
            h.f64(x);
        }
    }
    for i in 0..6 {
        let near = if i < 5 {
            r.to_canvas(r.controls[i])
        } else {
            r.offset
        };
        let targets = [
            add(near, rng.point(-30., 30.)),
            add(near, rng.point(-300., 300.)),
            near,
            r.offset,
            [f64::NAN, 0.],
        ];
        for target in targets {
            for fixed in 0..8u8 {
                let mut f = r.clone();
                f.fixed = std::array::from_fn(|k| fixed & (1 << k) != 0);
                h.case();
                let edited = f.with_control(i, target);
                h.maybe_ruler(&edited);
                if let Some(e) = edited {
                    let k = rng.below(5) as usize;
                    h.case();
                    h.maybe_ruler(&e.with_control(k, add(target, rng.point(-20., 20.))));
                }
            }
        }
    }
    for mask in [0u8, 1, 2, 4, 7, 5, 0x7f, 0xff] {
        for backup in [0u8, 0x80, 0x81, 0x87, 0x05, 0xff] {
            for i in 0..4 {
                for exclusive in [false, true] {
                    let mut t = r.clone();
                    t.detect = [mask, backup];
                    t.toggle_detection(i, exclusive);
                    h.case();
                    h.bytes(&t.detect);
                }
            }
        }
    }
    let mut t = r.clone();
    for _ in 0..12 {
        t.toggle_detection(rng.below(4) as usize, rng.chance(50));
        h.case();
        h.bytes(&t.detect);
    }
    for g in grids {
        for plane in [
            RulerPlane::GreenRed,
            RulerPlane::BlueRed,
            RulerPlane::GreenBlue,
        ] {
            h.case();
            let fitted = g.on_ruler_plane(r, plane);
            h.maybe_grid(&fitted);
            if let Some(f) = fitted {
                h.case();
                h.lines(&f.red_divisions());
                h.case();
                h.maybe_grid(&f.with_surface(rng.below(6) as u8));
            }
        }
    }
}

fn sweep() -> Fnv {
    let mut h = Fnv::new();
    let mut rng = Lcg(0x5u64.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut grids = fixed_grids();
    for _ in 0..600 {
        grids.push(random_grid(&mut rng));
    }
    for g in &grids {
        sweep_grid(&mut h, &mut rng, g);
    }
    // Grids for the ruler planes: valid and invalid, 2- and 3-point.
    let plane_grids: Vec<_> = grids.iter().step_by(23).cloned().collect();
    let mut rulers = fixed_rulers();
    for _ in 0..400 {
        rulers.push(random_ruler(&mut rng));
    }
    for r in &rulers {
        sweep_ruler(&mut h, &mut rng, r, &plane_grids);
    }
    h
}

/// The recording holds the last bits of sines and square roots, which differ
/// between the C libraries of the systems.
#[test]
#[cfg_attr(not(windows), ignore = "recorded with the Windows C library")]
fn perspective_edits_match_recorded_results() {
    let h = sweep();
    assert_eq!((h.cases, h.hash), (470_120, 0x23ed_e745_cc40_42c5));
}
