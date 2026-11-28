//! Ported from GrazySAI (`crates/paint-core/src/stroke.rs`, commit 0dece6f, MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md.
//!
//! Pure reflection and rotation geometry, extended with arbitrary axes and dab orientation.
//! Unlike the reference's upward zero axis, angles here start at +x.

use std::f32::consts::TAU;

/// Where one dab is repeated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Image {
    pub x: f32,
    pub y: f32,
    /// Rotation relative to the original, radians, counter-clockwise in canvas coordinates.
    /// Because canvas y points down, positive rotation looks clockwise on screen.
    /// For flipped images, reflect across the +x axis first, then apply this rotation:
    /// a dab direction theta becomes rotation - theta instead of rotation + theta.
    pub rotation: f32,
    /// Whether a directional dab shape must be mirrored before rotation.
    pub flipped: bool,
}

#[derive(
    Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Symmetry {
    /// Mirror across the line through center at angle radians from +x.
    Line { center: [f32; 2], angle: f32 },
    /// Rotational copies around center, with the first division axis at angle.
    /// Mirroring adds a reflected copy in each division, giving twice as many images.
    Point {
        center: [f32; 2],
        angle: f32,
        divisions: u8,
        mirror: bool,
    },
}

impl Symmetry {
    pub const MAX_DIVISIONS: u8 = 20;

    /// Clamp divisions to 1..=20; replace non-finite coordinates and angles with zero.
    /// Reduce angles to [0, TAU) to keep trigonometry well conditioned.
    pub fn normalized(self) -> Self {
        match self {
            Self::Line { center, angle } => Self::Line {
                center: center.map(finite),
                angle: finite(angle).rem_euclid(TAU),
            },
            Self::Point {
                center,
                angle,
                divisions,
                mirror,
            } => Self::Point {
                center: center.map(finite),
                angle: finite(angle).rem_euclid(TAU),
                divisions: divisions.clamp(1, Self::MAX_DIVISIONS),
                mirror,
            },
        }
    }

    /// All images, original first, then increasing rotations, then their mirrored copies.
    /// Coincident images are retained so the count and orientation metadata stay predictable.
    /// Ruler fields are normalized automatically; input dab coordinates are preserved.
    pub fn images(&self, x: f32, y: f32) -> Vec<Image> {
        let (center, angle, divisions, mirror) = match self.normalized() {
            Self::Line { center, angle } => (center, angle, 1, true),
            Self::Point {
                center,
                angle,
                divisions,
                mirror,
            } => (center, angle, divisions, mirror),
        };
        let mut out = Vec::with_capacity(usize::from(divisions) * if mirror { 2 } else { 1 });
        // Keep the original exact, avoiding cancellation when the center is far away.
        out.push(Image {
            x,
            y,
            rotation: 0.0,
            flipped: false,
        });
        let v = [x - center[0], y - center[1]];
        for k in 1..divisions {
            let rotation = TAU * f32::from(k) / f32::from(divisions);
            let p = rotate(v, rotation);
            out.push(Image {
                x: center[0] + p[0],
                y: center[1] + p[1],
                rotation,
                flipped: false,
            });
        }
        if mirror {
            for k in 0..divisions {
                // R(t) S(angle) = R(t + 2*angle) S(0). This also determines dab orientation.
                let rotation = 2.0 * angle + TAU * f32::from(k) / f32::from(divisions);
                let p = rotate([v[0], -v[1]], rotation);
                out.push(Image {
                    x: center[0] + p[0],
                    y: center[1] + p[1],
                    rotation,
                    flipped: true,
                });
            }
        }
        out
    }

    /// Guide segments in canvas pixels. Line spans length in each direction (2*length total);
    /// Point emits one outward ray of length per division at angle + k*TAU/divisions.
    /// These rays also serve as the mirror axes. Negative or non-finite lengths become zero.
    pub fn guides(&self, length: f32) -> Vec<[[f32; 2]; 2]> {
        let length = finite(length).max(0.0);
        match self.normalized() {
            Self::Line { center, angle } => {
                let d = rotate([length, 0.0], angle);
                vec![[
                    [center[0] - d[0], center[1] - d[1]],
                    [center[0] + d[0], center[1] + d[1]],
                ]]
            }
            Self::Point {
                center,
                angle,
                divisions,
                ..
            } => (0..divisions)
                .map(|k| {
                    let d = rotate(
                        [length, 0.0],
                        angle + TAU * f32::from(k) / f32::from(divisions),
                    );
                    [center, [center[0] + d[0], center[1] + d[1]]]
                })
                .collect(),
        }
    }
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn rotate(v: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "{a} != {b}");
    }

    fn point(divisions: u8, mirror: bool) -> Symmetry {
        Symmetry::Point {
            center: [100.0, 100.0],
            angle: FRAC_PI_2,
            divisions,
            mirror,
        }
    }

    #[test]
    fn line_mirror_across_45_degree_axis() {
        let s = Symmetry::Line {
            center: [10.0, 20.0],
            angle: FRAC_PI_4,
        };
        let images = s.images(14.0, 22.0);
        assert_eq!(images.len(), 2);
        close(images[1].x, 12.0);
        close(images[1].y, 24.0);
        close(images[1].rotation, FRAC_PI_2);
        assert!(images[1].flipped);
    }

    #[test]
    fn center_images_retain_count_and_orientation() {
        for s in [
            Symmetry::Line {
                center: [100.0, 100.0],
                angle: 0.3,
            },
            point(3, false),
            point(3, true),
        ] {
            let images = s.images(100.0, 100.0);
            let expected = match s {
                Symmetry::Line { .. } => 2,
                Symmetry::Point { mirror, .. } => {
                    if mirror {
                        6
                    } else {
                        3
                    }
                }
            };
            assert_eq!(images.len(), expected);
            for image in images {
                assert_eq!([image.x, image.y], [100.0, 100.0]);
            }
        }
    }

    #[test]
    fn three_divisions_preserve_radius_and_120_degree_spacing() {
        let images = point(3, false).images(130.0, 60.0);
        assert_eq!(images.len(), 3);
        for (k, image) in images.iter().enumerate() {
            close((image.x - 100.0).hypot(image.y - 100.0), 50.0);
            close(image.rotation, TAU * k as f32 / 3.0);
            assert!(!image.flipped);
            let next = images[(k + 1) % 3];
            let a = [image.x - 100.0, image.y - 100.0];
            let b = [next.x - 100.0, next.y - 100.0];
            close(
                (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]),
                TAU / 3.0,
            );
        }
    }

    /// Port of the reference test, retaining its vertical first mirror axis.
    #[test]
    fn radial_symmetry_copies() {
        let images = point(3, true).images(130.0, 60.0);
        assert_eq!(images.len(), 6);
        for image in &images {
            close((image.x - 100.0).hypot(image.y - 100.0), 50.0);
        }
        assert_eq!([images[0].x, images[0].y], [130.0, 60.0]);
        close(images[3].x, 70.0);
        close(images[3].y, 60.0);
        assert_eq!(point(3, false).images(130.0, 60.0).len(), 3);
        assert_eq!(
            point(1, false).images(130.0, 60.0),
            vec![Image {
                x: 130.0,
                y: 60.0,
                rotation: 0.0,
                flipped: false
            }]
        );
    }

    #[test]
    fn mirrored_pairs_are_symmetric_to_each_division_axis() {
        let angle = 0.37;
        let s = Symmetry::Point {
            center: [100.0, 100.0],
            angle,
            divisions: 3,
            mirror: true,
        };
        let images = s.images(130.0, 60.0);
        assert_eq!(images.len(), 6);
        assert_eq!(images.iter().filter(|i| i.flipped).count(), 3);
        for k in 0..3 {
            let a = images[k];
            let b = images[k + 3];
            let axis = angle + TAU * k as f32 / 3.0;
            let (sin, cos) = axis.sin_cos();
            // Parallel projections agree, perpendicular projections are opposites.
            close(
                (a.x - 100.0) * cos + (a.y - 100.0) * sin,
                (b.x - 100.0) * cos + (b.y - 100.0) * sin,
            );
            close(
                -(a.x - 100.0) * sin + (a.y - 100.0) * cos,
                (b.x - 100.0) * sin - (b.y - 100.0) * cos,
            );
            close(b.rotation, 2.0 * angle + a.rotation);
        }
    }

    #[test]
    fn normalization_clamps_divisions_and_cleans_nonfinite_fields() {
        for (divisions, expected) in [(0, 1), (1, 1), (20, 20), (255, 20)] {
            for mirror in [false, true] {
                let s = point(divisions, mirror);
                assert_eq!(s.normalized(), point(expected, mirror));
                assert_eq!(
                    s.images(1.0, 2.0).len(),
                    usize::from(expected) * if mirror { 2 } else { 1 }
                );
                assert_eq!(s.guides(10.0).len(), usize::from(expected));
            }
        }
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let line = Symmetry::Line {
                center: [bad, 5.0],
                angle: bad,
            };
            assert_eq!(
                line.normalized(),
                Symmetry::Line {
                    center: [0.0, 5.0],
                    angle: 0.0
                }
            );
            let s = Symmetry::Point {
                center: [bad, bad],
                angle: bad,
                divisions: 0,
                mirror: true,
            };
            assert_eq!(
                s.normalized(),
                Symmetry::Point {
                    center: [0.0, 0.0],
                    angle: 0.0,
                    divisions: 1,
                    mirror: true
                }
            );
            assert!(
                s.images(1.0, 2.0)
                    .iter()
                    .all(|i| i.x.is_finite() && i.y.is_finite() && i.rotation.is_finite())
            );
        }
        let line = Symmetry::Line {
            center: [0.0; 2],
            angle: -FRAC_PI_2,
        };
        assert_eq!(
            line.normalized(),
            Symmetry::Line {
                center: [0.0; 2],
                angle: TAU - FRAC_PI_2
            }
        );
    }

    #[test]
    fn original_is_always_exactly_first() {
        let original = Image {
            x: 0.125,
            y: -0.25,
            rotation: 0.0,
            flipped: false,
        };
        for divisions in 0..=255 {
            for mirror in [false, true] {
                let s = Symmetry::Point {
                    center: [1e10, -1e10],
                    angle: 1.3,
                    divisions,
                    mirror,
                };
                assert_eq!(s.images(original.x, original.y)[0], original);
            }
        }
        assert_eq!(
            Symmetry::Line {
                center: [1e10, -1e10],
                angle: 0.8
            }
            .images(original.x, original.y)[0],
            original
        );
    }

    #[test]
    fn guides_have_expected_extent_and_angles() {
        let s = Symmetry::Line {
            center: [10.0, 20.0],
            angle: FRAC_PI_2,
        };
        let guides = s.guides(5.0);
        assert_eq!(guides.len(), 1);
        close(guides[0][0][0], 10.0);
        close(guides[0][0][1], 15.0);
        close(guides[0][1][0], 10.0);
        close(guides[0][1][1], 25.0);
        for mirror in [false, true] {
            let guides = point(3, mirror).guides(10.0);
            assert_eq!(guides.len(), 3);
            for (k, [from, to]) in guides.into_iter().enumerate() {
                assert_eq!(from, [100.0, 100.0]);
                let d = rotate(
                    [to[0] - from[0], to[1] - from[1]],
                    -FRAC_PI_2 - TAU * k as f32 / 3.0,
                );
                close(d[0], 10.0);
                close(d[1], 0.0);
            }
        }
        for length in [-1.0, 0.0, f32::NAN, f32::INFINITY] {
            assert_eq!(s.guides(length), vec![[[10.0, 20.0]; 2]]);
        }
    }

    #[test]
    fn serde_round_trip() {
        for s in [
            Symmetry::Line {
                center: [12.0, -3.0],
                angle: 0.7,
            },
            point(3, true),
            point(20, false),
        ] {
            let json = serde_json::to_string(&s).expect("serialize symmetry");
            let expected_kind = match s {
                Symmetry::Line { .. } => "line",
                Symmetry::Point { .. } => "point",
            };
            let value: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
            assert_eq!(value["kind"], expected_kind);
            assert_eq!(
                serde_json::from_str::<Symmetry>(&json).expect("deserialize symmetry"),
                s
            );
        }
    }
}
