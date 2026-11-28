//! V-HSV conversion adapted from GrazySAI, crates/paint-app/src/sai_ui.rs
//! at 0dece6ff075471c662c1aaf62d67ff750df37fc9 (MIT; see THIRD-PARTY-NOTICES.md).
//!
//! Colour maths and the textures of SAI's colour panel: the hue ring, the
//! saturation / value square and the toggle-button icons.
//!
//! SAI's wheel: hue grows clockwise with yellow (60°) at the top, so red
//! sits at about ten o'clock; the square has saturation left → right and
//! value top → bottom.

use eframe::egui::{Color32, ColorImage};

use super::config::HsvMode;

impl HsvMode {
    pub(crate) fn components(self, rgb: [f32; 3]) -> (f32, f32, f32) {
        match self {
            Self::VHsv => rgb_to_vhsv(rgb),
            Self::Hsl => rgb_to_hsl(rgb),
            Self::Hsv => rgb_to_hsv(rgb),
        }
    }

    pub(crate) fn rgb(self, h: f32, s: f32, v: f32) -> [f32; 3] {
        match self {
            Self::VHsv => vhsv_to_rgb(h, s, v),
            Self::Hsl => hsl_to_rgb(h, s, v),
            Self::Hsv => hsv_to_rgb(h, s, v),
        }
    }
}

/// RGB (0..=1) → hue (degrees), saturation, value (0..=1).
pub fn rgb_to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0], c[1], c[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    rgb_from_chroma(h, v * s, v)
}

fn rgb_from_chroma(h: f32, c: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

pub fn rgb_to_vhsv(rgb: [f32; 3]) -> (f32, f32, f32) {
    let (h, _, v) = rgb_to_hsv(rgb);
    let c = v - rgb[0].min(rgb[1]).min(rgb[2]);
    if c <= 1e-6 {
        return (0.0, 0.0, v);
    }
    // Solve c = s - (1-v)*s*s/2 without subtracting nearly equal numbers.
    let s = 2.0 * c / (1.0 + (1.0 - 2.0 * (1.0 - v) * c).sqrt());
    (h, s, v)
}

pub fn vhsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = s + (v - 1.0) * 0.5 * s * s;
    // SAI clips each RGB channel after hue interpolation when chroma exceeds value.
    rgb_from_chroma(h, c, v).map(|channel| channel.max(0.0))
}

/// RGB → hue, saturation, lightness (HSL).
pub fn rgb_to_hsl(c: [f32; 3]) -> (f32, f32, f32) {
    let (h, _, _) = rgb_to_hsv(c);
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d <= 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    (h, s.clamp(0.0, 1.0), l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let v = l + c / 2.0;
    let sv = if v <= 0.0 { 0.0 } else { c / v };
    hsv_to_rgb(h, sv, v)
}

pub fn to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub fn c32(c: [f32; 3]) -> Color32 {
    let [r, g, b] = to_u8(c);
    Color32::from_rgb(r, g, b)
}

/// Hue at a screen angle (radians, 0 = right, clockwise): SAI puts 60° at
/// the top.
pub fn hue_at_angle(a: f32) -> f32 {
    (a.to_degrees() + 150.0).rem_euclid(360.0)
}

pub fn angle_of_hue(h: f32) -> f32 {
    (h - 150.0).to_radians()
}

/// The ring of a `d`-pixel wheel: grey 1-px circles at the outer edge and
/// inside the ring, the hue band `band` pixels wide between them.
pub fn ring_image(d: usize, band: f32) -> ColorImage {
    let mut img = ColorImage::filled([d, d], Color32::TRANSPARENT);
    let c = d as f32 / 2.0;
    let r_out = c - 0.5; // centre of the outer grey circle
    let band_out = r_out - 1.5;
    let band_in = band_out - band;
    let r_in = band_in - 1.5; // inner grey circle
    let grey = Color32::from_gray(0xa0);
    for y in 0..d {
        for x in 0..d {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt();
            let cov = |edge: f32| (1.0 - (r - edge).abs()).clamp(0.0, 1.0);
            let mut px = Color32::TRANSPARENT;
            if r >= band_in - 0.5 && r <= band_out + 0.5 {
                let a = ((r - (band_in - 0.5)).min(band_out + 0.5 - r)).clamp(0.0, 1.0);
                let h = hue_at_angle(dy.atan2(dx));
                let col = c32(hsv_to_rgb(h, 1.0, 1.0));
                px = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), (a * 255.0) as u8);
            }
            for edge in [r_out, r_in] {
                let k = cov(edge);
                if k > 0.0 {
                    px = Color32::from_rgba_unmultiplied(
                        grey.r(),
                        grey.g(),
                        grey.b(),
                        (k * 255.0) as u8,
                    );
                }
            }
            img[(x, y)] = px;
        }
    }
    img
}

/// The wheel square maps x to saturation and y to value or lightness.
pub fn sv_image(n: usize, hue: f32, mode: HsvMode) -> ColorImage {
    let mut img = ColorImage::filled([n, n], Color32::WHITE);
    let last = (n - 1).max(1) as f32;
    for y in 0..n {
        for x in 0..n {
            img[(x, y)] = c32(mode.rgb(hue, x as f32 / last, 1.0 - y as f32 / last));
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip() {
        for c in [
            [1.0, 0.0, 0.0],
            [0.2, 0.6, 0.9],
            [0.5, 0.5, 0.5],
            [0.0, 0.0, 0.0],
        ] {
            let (h, s, v) = rgb_to_hsv(c);
            let back = hsv_to_rgb(h, s, v);
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-4, "{c:?} {back:?}");
            }
            let (h, s, l) = rgb_to_hsl(c);
            let back = hsl_to_rgb(h, s, l);
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-3, "hsl {c:?} {back:?}");
            }
        }
    }

    #[test]
    fn wheel_orientation_matches_sai() {
        use std::f32::consts::PI;
        assert!((hue_at_angle(-PI / 2.0) - 60.0).abs() < 1e-3); // top: yellow
        assert!((hue_at_angle(0.0) - 150.0).abs() < 1e-3); // right
        assert!((hue_at_angle(PI / 2.0) - 240.0).abs() < 1e-3); // bottom: blue
        assert!((hue_at_angle(angle_of_hue(0.0)) - 0.0).abs() < 1e-3);
    }
}
