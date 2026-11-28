//! Editable SAI symmetry ruler. The native angle describes the local x axis.
use crate::symmetry::Symmetry;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, TAU};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SymmetryRuler {
    pub center: [f64; 2],
    /// Radians from +x. SAI reflects across the perpendicular local y axis.
    pub angle: f64,
    pub divisions: u8,
    pub mirror: bool,
    pub pixel_boundary: bool,
    #[serde(default)]
    raw_flags: [u8; 2],
    #[serde(default)]
    reserved: [u8; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raw_divisions: Option<i32>,
    /// Native tagged extensions, their zero terminator, and any trailing padding.
    #[serde(default = "terminator")]
    pub extra: Vec<u8>,
}

fn terminator() -> Vec<u8> {
    vec![0; 4]
}

fn valid_tail(mut bytes: &[u8]) -> bool {
    while let Some((tag, rest)) = bytes.split_first_chunk::<4>() {
        if *tag == [0; 4] {
            return true;
        }
        let Some((size, body)) = rest.split_first_chunk::<4>() else {
            return false;
        };
        let Some(next) = body.get(u32::from_le_bytes(*size) as usize..) else {
            return false;
        };
        bytes = next;
    }
    false
}

impl SymmetryRuler {
    /// Start with one mirrored division centred on a pixel, as in SAI 2.
    pub fn new(center: [f64; 2]) -> Self {
        Self {
            center: center.map(|v| v.floor() + 0.5),
            angle: 0.,
            divisions: 1,
            mirror: true,
            pixel_boundary: false,
            raw_flags: [0; 2],
            reserved: [0; 2],
            raw_divisions: None,
            extra: terminator(),
        }
    }

    /// Sumi's legacy and per-stroke geometry measures the reflection axis from +x.
    pub fn from_symmetry(symmetry: Symmetry) -> Self {
        let line: crate::linework::LineSymmetry = symmetry.into();
        Self {
            center: line.center,
            angle: line.angle,
            divisions: line.count as u8,
            mirror: line.mirror != 0,
            ..Self::new(line.center)
        }
    }

    pub fn symmetry(&self) -> Symmetry {
        let center = self.center.map(|v| v as f32);
        let angle = (self.angle.rem_euclid(TAU) + FRAC_PI_2).rem_euclid(TAU) as f32;
        if self.mirror && self.divisions == 1 {
            Symmetry::Line { center, angle }
        } else {
            Symmetry::Point {
                center,
                angle,
                divisions: self.divisions,
                mirror: self.mirror,
            }
        }
    }

    pub fn is_valid(&self) -> bool {
        (1..=Symmetry::MAX_DIVISIONS).contains(&self.divisions)
            && self.angle.is_finite()
            && self.center.iter().all(|&v| (v as f32).is_finite())
            && valid_tail(&self.extra)
    }

    /// Drop noncanonical encodings for fields that an edit has replaced.
    /// This keeps later edits identical across memory, undo spill and reopen.
    pub(crate) fn forget_changed_encoding(&mut self) {
        for (raw, enabled) in self
            .raw_flags
            .iter_mut()
            .zip([self.mirror, self.pixel_boundary])
        {
            if !enabled || *raw < 2 {
                *raw = 0;
            }
        }
        self.raw_divisions = self
            .raw_divisions
            .filter(|&n| !(1..=20).contains(&n) && n.clamp(1, 20) == i32::from(self.divisions));
    }

    /// Decode the 0x24-byte symmetry record, clamp the signed division count
    /// and skip length-prefixed extensions, as in SAI 2.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let (head, tail) = bytes.split_first_chunk::<0x24>()?;
        if &head[..4] != b"symm" || !valid_tail(tail) {
            return None;
        }
        let double = |i| f64::from_le_bytes(head[i..i + 8].try_into().unwrap());
        let count = i32::from_le_bytes(head[28..32].try_into().unwrap());
        let divisions = count.clamp(1, i32::from(Symmetry::MAX_DIVISIONS)) as u8;
        let flags = [head[32], head[33]];
        let ruler = Self {
            center: [double(4), double(12)],
            angle: double(20),
            divisions,
            mirror: flags[0] != 0,
            pixel_boundary: flags[1] != 0,
            raw_flags: flags.map(|v| if v > 1 { v } else { 0 }),
            reserved: [head[34], head[35]],
            raw_divisions: (count != i32::from(divisions)).then_some(count),
            extra: tail.to_vec(),
        };
        ruler.is_valid().then_some(ruler)
    }

    /// Write the SAI 2 symmetry record. Preserve imported noncanonical bytes
    /// while the corresponding editable value still matches.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = b"symm".to_vec();
        for v in [self.center[0], self.center[1], self.angle] {
            b.extend(v.to_le_bytes());
        }
        let count = i32::from(self.divisions);
        let stored = self.raw_divisions.filter(|&n| n.clamp(1, 20) == count);
        b.extend(stored.unwrap_or(count).to_le_bytes());
        for (enabled, raw) in [self.mirror, self.pixel_boundary]
            .into_iter()
            .zip(self.raw_flags)
        {
            b.push(if enabled { raw.max(1) } else { 0 });
        }
        b.extend(self.reserved);
        b.extend(&self.extra);
        b
    }

    /// Transform the local x axis to obtain the ruler angle, and align the
    /// transformed centre to the ruler's pixel grid.
    pub fn transformed(&self, [a, b, tx, c, d, ty]: [f64; 6]) -> Option<Self> {
        if a * d - b * c == 0. {
            return None;
        }
        let mut ruler = self.clone();
        let [x, y] = self.center;
        if [a, b, c, d] == [1., 0., 0., 1.] {
            // Reframing the canvas carries the existing axis with the pixels.
            ruler.center = [x + tx, y + ty];
            return ruler.is_valid().then_some(ruler);
        }
        ruler.center = self.aligned_center([a * x + b * y + tx, c * x + d * y + ty]);
        // Resizing scales only the centre, even when the horizontal and
        // vertical scale factors differ.
        if !(b == 0. && c == 0. && a > 0. && d > 0.) {
            let (s, k) = self.angle.sin_cos();
            let dx = a * k + b * s;
            let dy = c * k + d * s;
            ruler.angle = dy.atan2(dx);
        }
        ruler.is_valid().then_some(ruler)
    }

    pub fn aligned_center(&self, point: [f64; 2]) -> [f64; 2] {
        if self.pixel_boundary {
            // Round ties to even on pixel boundaries. SAI 2's exact tie rule is unconfirmed.
            point.map(f64::round_ties_even)
        } else {
            point.map(|v| v.floor() + 0.5)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_bytes_preserve_extensions_flags_count_and_padding() {
        let mut bytes = b"symm".to_vec();
        for v in [-2.25_f64, 111.75, 0.125] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(30_i32.to_le_bytes());
        bytes.extend([3, 9, 0x31, 0x95]);
        bytes.extend(b"cust\x03\0\0\0abc");
        bytes.extend([0; 4]);
        for n in 0..bytes.len() {
            assert!(SymmetryRuler::parse(&bytes[..n]).is_none());
        }
        bytes.push(0);
        let mut r = SymmetryRuler::parse(&bytes).unwrap();
        assert_eq!(
            (r.center, r.angle, r.divisions),
            ([-2.25, 111.75], 0.125, 20)
        );
        assert!(r.mirror && r.pixel_boundary);
        assert_eq!(r.to_bytes(), bytes);
        r.divisions = 4;
        r.pixel_boundary = false;
        bytes[28..32].copy_from_slice(&4_i32.to_le_bytes());
        bytes[33] = 0;
        assert_eq!(r.to_bytes(), bytes);
        r.forget_changed_encoding();
        assert_eq!(r, SymmetryRuler::parse(&bytes).unwrap());
    }

    #[test]
    fn native_vertical_mirror_moves_with_canvas() {
        let r = SymmetryRuler::new([4.1, 8.9]);
        assert_eq!(r.center, [4.5, 8.5]);
        let images = r.symmetry().images(6., 9.);
        assert!((images[1].x - 3.).abs() < 1e-5 && (images[1].y - 9.).abs() < 1e-5);
        let turned = r.transformed([0., -1., 20., 1., 0., 0.]).unwrap();
        assert_eq!(turned.center, [11.5, 4.5]);
        let images = turned.symmetry().images(11., 6.);
        assert!((images[1].x - 11.).abs() < 1e-5 && (images[1].y - 3.).abs() < 1e-5);
        let mut oblique = r;
        oblique.angle = 0.317;
        let resized = oblique.transformed([2., 0., 0., 0., 0.25, 0.]).unwrap();
        assert_eq!(resized.angle, 0.317);
        assert_eq!(resized.center, [9.5, 2.5]);
        let flipped = oblique.transformed([-1., 0., 20., 0., 1., 0.]).unwrap();
        assert!((flipped.angle - (std::f64::consts::PI - 0.317)).abs() < 1e-12);
    }
}
