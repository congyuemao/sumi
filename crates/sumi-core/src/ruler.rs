//! Ported from GrazySAI (`crates/paint-app/src/ruler.rs`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//!
//! Pure ruler geometry. Coordinates are canvas pixels; screen-space widths and grips
//! are divided by view zoom. Lines project orthogonally and ellipses along center rays.

/// Width of the straight band in screen pixels; divide by view zoom for canvas pixels.
pub const BAND: f32 = 50.0;
/// Width of the ellipse ring in screen pixels, extending inward from its outer edge.
pub const RING: f32 = 18.0;

/// Ellipse frame grip tolerance in screen pixels; divided by zoom when hit testing.
const GRIP: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
/// Ruler constraint family.
pub enum Kind {
    Straight,
    Ellipse,

    /// Parallel lines through the stroke start (SAI 2017-11 and later).
    Parallel,

    /// Ellipses through the stroke start, preserving the center, shape, and tilt.
    Concentric,

    /// Rays from the stroke start toward the vanishing point at `radial_center`.
    Radial,
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// The part grabbed while editing a ruler.
pub enum Grip {
    Move,
    Rotate,

    /// Ellipse frame side or corner: -1 / 0 / +1 along its local axes.
    Side(i8, i8),

    /// Center of a radial ruler.
    RadialCenter,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Ruler {
    pub kind: Kind,
    pub visible: bool,

    /// Show the ruler without constraining strokes.
    pub ignore: bool,

    /// Rotate even when Ctrl-drag starts inside the straight band.
    pub lock_pivot: bool,

    /// Whether placed on this canvas; otherwise initialize in the view.
    pub placed: bool,

    /// Straight-line pivot; the band extends along the normal (-sin, cos).
    pub pivot: [f32; 2],
    pub angle: f32,

    /// Ellipse center; semi-axes reach the outer ring edge, with rotation `tilt`.
    pub center: [f32; 2],
    pub rx: f32,
    pub ry: f32,
    pub tilt: f32,

    /// Center of the radial ruler, independent of the ellipse frame.
    pub radial_center: [f32; 2],

    /// Anchor for rulers that pass through the start of each stroke.
    pub start: [f32; 2],
}

// Sumi used to serialize all three perspective handles in the same field as
// the radial ruler's center. Only the first handle belongs to a radial ruler.
fn read_radial_center<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[f32; 2], D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Center {
        Point([f32; 2]),
        Old([[f32; 2]; 3]),
    }
    Ok(match <Center as serde::Deserialize>::deserialize(d)? {
        Center::Point(p) => p,
        Center::Old([p, ..]) => p,
    })
}

impl<'de> serde::Deserialize<'de> for Ruler {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(remote = "Ruler")]
        struct ClassicFields {
            kind: Kind,
            visible: bool,
            ignore: bool,
            lock_pivot: bool,
            placed: bool,
            pivot: [f32; 2],
            angle: f32,
            center: [f32; 2],
            rx: f32,
            ry: f32,
            tilt: f32,
            #[serde(alias = "vp", deserialize_with = "read_radial_center")]
            radial_center: [f32; 2],
            start: [f32; 2],
        }
        #[derive(serde::Deserialize)]
        enum OldKind {
            Perspective(serde::de::IgnoredAny),
        }
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Classic(#[serde(deserialize_with = "ClassicFields::deserialize")] Ruler),
            Legacy { kind: OldKind },
        }
        match <Stored as serde::Deserialize>::deserialize(d)? {
            Stored::Classic(r) => Ok(r),
            // A standalone settings record has no document to attach a layer to.
            Stored::Legacy {
                kind: OldKind::Perspective(_),
            } => {
                eprintln!(
                    "sumi: ignored an old perspective ruler setting (no document layer to attach it to)"
                );
                Ok(Self::default())
            }
        }
    }
}

impl Default for Ruler {
    fn default() -> Self {
        Self {
            kind: Kind::Straight,
            visible: false,
            ignore: false,
            lock_pivot: false,
            placed: false,
            pivot: [0.0; 2],
            angle: 0.0,
            center: [0.0; 2],
            rx: 100.0,
            ry: 100.0,
            tilt: 0.0,
            radial_center: [0.0; 2],
            start: [0.0; 2],
        }
    }
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

/// Rotate a vector by angle `a`.
fn rot(v: [f32; 2], a: f32) -> [f32; 2] {
    let (s, c) = a.sin_cos();
    [c * v[0] - s * v[1], s * v[0] + c * v[1]]
}

impl Ruler {
    /// Place a horizontal line and circle at the view center.
    /// The circle diameter is about half `view_min`, the smaller view dimension in canvas pixels.
    pub fn reset(&mut self, view_center: [f32; 2], view_min: f32) {
        self.pivot = view_center;
        self.angle = 0.0;
        self.center = view_center;
        self.rx = (view_min * 0.24).max(4.0);
        self.ry = self.rx;
        self.tilt = 0.0;
        self.lock_pivot = false;
        self.radial_center = view_center;
        self.placed = true;
    }

    /// Whether the constraint passes through the stroke start.
    pub fn starts_from_stroke(&self) -> bool {
        matches!(self.kind, Kind::Parallel | Kind::Concentric | Kind::Radial)
    }

    /// Constrain relative to the stroke start; `first` records it.
    /// Concentric semi-axes scale by the start radius to pass through that point.
    pub fn snap_from(&mut self, p: [f32; 2], first: bool) -> [f32; 2] {
        if first {
            self.start = p;
            return p;
        }
        let st = self.start;
        let line = |dir: [f32; 2]| {
            let l = dir[0].hypot(dir[1]);
            if l < 1e-6 {
                return st;
            }
            let g = [dir[0] / l, dir[1] / l];
            let d = sub(p, st);
            let t = d[0] * g[0] + d[1] * g[1];
            [st[0] + t * g[0], st[1] + t * g[1]]
        };
        match self.kind {
            Kind::Parallel => line([self.angle.cos(), self.angle.sin()]),
            Kind::Radial => line(sub(self.radial_center, st)),
            Kind::Concentric => {
                let k = self.ellipse_scale(st);
                if k < 1e-6 {
                    return st;
                }
                let l = rot(sub(p, self.center), -self.tilt);
                let u = [l[0] / (self.rx * k), l[1] / (self.ry * k)];
                let n = (u[0] * u[0] + u[1] * u[1]).sqrt();
                if n < 1e-6 {
                    return st;
                }
                let e = rot([u[0] / n * self.rx * k, u[1] / n * self.ry * k], self.tilt);
                [self.center[0] + e[0], self.center[1] + e[1]]
            }
            _ => p,
        }
    }

    /// Scale needed for a concentric ellipse to pass through `p`.
    pub fn ellipse_scale(&self, p: [f32; 2]) -> f32 {
        let l = rot(sub(p, self.center), -self.tilt);
        ((l[0] / self.rx.max(1e-6)).powi(2) + (l[1] / self.ry.max(1e-6)).powi(2)).sqrt()
    }

    /// Whether strokes should currently snap to this ruler.
    pub fn active(&self) -> bool {
        self.visible && !self.ignore && self.placed
    }

    /// Project onto the line, or along a ray from the ellipse center in its local axes.
    pub fn snap(&self, p: [f32; 2]) -> [f32; 2] {
        match self.kind {
            Kind::Straight => {
                let (s, c) = self.angle.sin_cos();
                let d = sub(p, self.pivot);
                let t = d[0] * c + d[1] * s;
                [self.pivot[0] + t * c, self.pivot[1] + t * s]
            }
            Kind::Parallel | Kind::Concentric | Kind::Radial => p,
            Kind::Ellipse => {
                let l = rot(sub(p, self.center), -self.tilt);
                let u = [l[0] / self.rx, l[1] / self.ry];
                let n = (u[0] * u[0] + u[1] * u[1]).sqrt();
                if n < 1e-6 {
                    return p;
                }
                let e = rot([u[0] / n * self.rx, u[1] / n * self.ry], self.tilt);
                [self.center[0] + e[0], self.center[1] + e[1]]
            }
        }
    }

    /// Grip selected by Ctrl-press; `zoom` is screen pixels per canvas pixel.
    /// Straight families rotate outside the band even without a locked pivot (SAI 2024-08-14).
    /// `None` leaves the gesture available to the caller.
    pub fn hit(&self, p: [f32; 2], zoom: f32) -> Option<Grip> {
        if !self.visible || !self.placed {
            return None;
        }
        match self.kind {
            Kind::Radial => {
                let d = sub(p, self.radial_center);
                (d[0].hypot(d[1]) * zoom < GRIP + 4.0).then_some(Grip::RadialCenter)
            }
            Kind::Straight | Kind::Parallel => {
                let (s, c) = self.angle.sin_cos();
                let d = sub(p, self.pivot);
                let across = (-s * d[0] + c * d[1]) * zoom;
                Some(if self.lock_pivot || !(-3.0..=BAND).contains(&across) {
                    Grip::Rotate
                } else {
                    Grip::Move
                })
            }
            Kind::Ellipse | Kind::Concentric => {
                let l = rot(sub(p, self.center), -self.tilt);
                let tol = GRIP / zoom;
                let side = |v: f32, r: f32| -> Option<i8> {
                    if (v - r).abs() < tol {
                        Some(1)
                    } else if (v + r).abs() < tol {
                        Some(-1)
                    } else {
                        None
                    }
                };
                let (inx, iny) = (l[0].abs() <= self.rx + tol, l[1].abs() <= self.ry + tol);
                match (side(l[0], self.rx), side(l[1], self.ry)) {
                    (Some(sx), Some(sy)) => Some(Grip::Side(sx, sy)),
                    (Some(sx), None) if iny => Some(Grip::Side(sx, 0)),
                    (None, Some(sy)) if inx => Some(Grip::Side(0, sy)),
                    _ if inx && iny => Some(Grip::Move),
                    _ => Some(Grip::Rotate),
                }
            }
        }
    }

    /// Drag a selected grip from `from` to `to`.
    /// Parallel rulers edit like straight rulers; concentric rulers edit like ellipses.
    /// Ellipse resizing keeps the opposite side fixed and each semi-axis at least one pixel.
    pub fn drag(&mut self, grip: Grip, from: [f32; 2], to: [f32; 2]) {
        let d = sub(to, from);

        let kind = match self.kind {
            Kind::Parallel => Kind::Straight,
            Kind::Concentric => Kind::Ellipse,
            k => k,
        };
        match (kind, grip) {
            (Kind::Straight, Grip::Move) => {
                self.pivot = [self.pivot[0] + d[0], self.pivot[1] + d[1]];
            }
            (Kind::Straight, Grip::Rotate) => {
                self.angle += angle_between(self.pivot, from, to);
            }
            (Kind::Ellipse, Grip::Move) => {
                self.center = [self.center[0] + d[0], self.center[1] + d[1]];
            }
            (Kind::Ellipse, Grip::Rotate) => {
                self.tilt += angle_between(self.center, from, to);
            }
            (Kind::Ellipse, Grip::Side(sx, sy)) => {
                let l = rot(d, -self.tilt);
                let (mut dx, mut dy) = (l[0] * sx as f32, l[1] * sy as f32);

                dx = dx.max(2.0 - 2.0 * self.rx);
                dy = dy.max(2.0 - 2.0 * self.ry);
                self.rx += dx / 2.0;
                self.ry += dy / 2.0;
                let shift = rot([dx / 2.0 * sx as f32, dy / 2.0 * sy as f32], self.tilt);
                self.center = [self.center[0] + shift[0], self.center[1] + shift[1]];
            }
            (Kind::Radial, Grip::RadialCenter) => {
                self.radial_center[0] += d[0];
                self.radial_center[1] += d[1];
            }
            _ => {}
        }
    }
}

/// Signed rotation around `c` from `a` to `b`, ignoring points too close to the pivot.
fn angle_between(c: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (va, vb) = (sub(a, c), sub(b, c));
    if va[0].hypot(va[1]) < 1e-3 || vb[0].hypot(vb[1]) < 1e-3 {
        return 0.0;
    }
    let mut t = vb[1].atan2(vb[0]) - va[1].atan2(va[0]);
    while t > std::f32::consts::PI {
        t -= std::f32::consts::TAU;
    }
    while t < -std::f32::consts::PI {
        t += std::f32::consts::TAU;
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn straight_families_rotate_outside_band_without_lock() {
        for kind in [Kind::Straight, Kind::Parallel] {
            for zoom in [0.5, 1.0, 2.0] {
                let mut r = shown(kind);
                let pivot = r.pivot;
                assert_eq!(r.hit([500.0, 400.0 + BAND / zoom], zoom), Some(Grip::Move));
                for offset in [-4.0, BAND + 1.0] {
                    assert_eq!(
                        r.hit([500.0, 400.0 + offset / zoom], zoom),
                        Some(Grip::Rotate)
                    );
                }
                r.drag(Grip::Rotate, [500.0, 300.0], [600.0, 400.0]);
                assert_eq!(r.pivot, pivot);
                assert!((r.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
                r.lock_pivot = true;
                assert_eq!(r.hit(pivot, zoom), Some(Grip::Rotate));
                r.visible = false;
                assert_eq!(r.hit(pivot, zoom), None);
                r.visible = true;
                r.placed = false;
                assert_eq!(r.hit(pivot, zoom), None);
            }
        }
    }

    #[test]
    fn ruler_serde_round_trip() {
        for kind in [
            Kind::Straight,
            Kind::Ellipse,
            Kind::Parallel,
            Kind::Concentric,
            Kind::Radial,
        ] {
            let r = shown(kind);
            let json = serde_json::to_string(&r).expect("serialize ruler");
            assert_eq!(
                serde_json::from_str::<Ruler>(&json).expect("deserialize ruler"),
                r
            );
        }
    }

    #[test]
    fn reads_old_standalone_ruler_settings() {
        use serde::Deserialize;
        let mut old = serde_json::json!({
            "kind": {"Perspective": 2}, "visible": true, "ignore": false,
            "placed": true, "lock_pivot": false, "pivot": [1,2], "angle": 0,
            "center": [2,3], "rx": 4, "ry": 5, "tilt": 0,
            "vp": [[15,19], [20,30], [35,24]], "start": [0,0], "guide": [0,1]
        });
        assert_eq!(Ruler::deserialize(old.clone()).unwrap(), Ruler::default());
        old["kind"] = serde_json::json!("Radial");
        let mut radial: Ruler = serde_json::from_value(old).unwrap();
        assert_eq!(radial.hit([15., 19.], 1.), Some(Grip::RadialCenter));
        radial.drag(Grip::RadialCenter, [15., 19.], [29., 41.]);
        assert_eq!(radial.radial_center, [29., 41.]);
        assert_eq!(radial.center, [2., 3.]);
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    fn shown(kind: Kind) -> Ruler {
        let mut r = Ruler {
            kind,
            visible: true,
            ..Default::default()
        };
        r.reset([500.0, 400.0], 800.0);
        r
    }

    #[test]
    fn straight_projects_onto_the_line() {
        let mut r = shown(Kind::Straight);
        assert!(close(r.snap([100.0, 50.0]), [100.0, 400.0]));
        assert!(close(r.snap([700.0, 900.0]), [700.0, 400.0]));
        r.angle = std::f32::consts::FRAC_PI_4;
        let p = r.snap([600.0, 400.0]);
        assert!(close(p, [550.0, 450.0]), "{p:?}");
    }

    #[test]
    fn ellipse_projects_along_the_ray_from_the_centre() {
        let mut r = shown(Kind::Ellipse);
        r.rx = 200.0;
        r.ry = 100.0;
        assert!(close(r.snap([900.0, 400.0]), [700.0, 400.0]));
        assert!(close(r.snap([500.0, 410.0]), [500.0, 500.0]));

        r.tilt = std::f32::consts::FRAC_PI_2;
        let p = r.snap([500.0, 0.0]);
        assert!(close(p, [500.0, 200.0]), "{p:?}");
    }

    #[test]
    fn rulers_from_the_stroke_start() {
        let mut r = shown(Kind::Parallel);
        r.angle = 0.0;
        r.snap_from([10.0, 50.0], true);
        assert!(close(r.snap_from([40.0, 70.0], false), [40.0, 50.0]));
        let mut r = shown(Kind::Radial);
        r.radial_center = [100.0, 100.0];
        r.snap_from([0.0, 100.0], true);
        assert!(close(r.snap_from([50.0, 130.0], false), [50.0, 100.0]));
        let mut r = shown(Kind::Concentric);
        r.center = [0.0, 0.0];
        r.rx = 20.0;
        r.ry = 10.0;
        r.tilt = 0.0;
        r.snap_from([40.0, 0.0], true);

        assert!(close(r.snap_from([0.0, 5.0], false), [0.0, 20.0]));
    }

    #[test]
    fn grips_follow_the_reference() {
        let mut s = shown(Kind::Straight);
        assert_eq!(s.hit([300.0, 420.0], 1.0), Some(Grip::Move));
        assert_eq!(s.hit([300.0, 300.0], 1.0), Some(Grip::Rotate));
        s.drag(Grip::Move, [300.0, 420.0], [300.0, 520.0]);
        assert!(close(s.pivot, [500.0, 500.0]));
        s.lock_pivot = true;
        assert_eq!(s.hit([600.0, 510.0], 1.0), Some(Grip::Rotate));
        s.drag(Grip::Rotate, [600.0, 500.0], [500.0, 600.0]);
        assert!((s.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4);

        let mut e = shown(Kind::Ellipse);
        let r0 = e.rx;
        assert_eq!(e.hit([500.0 + r0, 400.0], 1.0), Some(Grip::Side(1, 0)));
        assert_eq!(e.hit([500.0 + r0, 400.0 + r0], 1.0), Some(Grip::Side(1, 1)));
        assert_eq!(e.hit([520.0, 430.0], 1.0), Some(Grip::Move));
        assert_eq!(
            e.hit([500.0 + r0 + 50.0, 400.0 - r0 - 50.0], 1.0),
            Some(Grip::Rotate)
        );
        e.drag(
            Grip::Side(1, 0),
            [500.0 + r0, 400.0],
            [500.0 + r0 + 100.0, 400.0],
        );
        assert!((e.rx - (r0 + 50.0)).abs() < 1e-3 && (e.ry - r0).abs() < 1e-3);
        assert!(
            close(e.center, [550.0, 400.0]),
            "left side stays fixed: {:?}",
            e.center
        );

        e.drag(Grip::Side(-1, 0), [0.0, 0.0], [5000.0, 0.0]);
        assert!(e.rx >= 1.0);
    }
}
