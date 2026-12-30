//! SAI 2 text blocks and deterministic outline text layout.
//! Matrix order is [a, b, c, d]: (u, v) maps to (a*u+c*v, b*u+d*v).
mod block;
mod fonts;
#[cfg(windows)]
mod gdi;
mod layout;
pub(crate) use block::{MAX_CHARS, MAX_RUNS, fits};
pub use block::{parse, to_bytes};
pub use fonts::{baseline_below_middle, system_fonts, warm_up as warm_up_fonts};
pub use layout::{bounds, caret_positions, render};

/// One stretch of text with the same attributes.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TextRun {
    pub text: String,
    /// GDI family name.
    pub font: String,
    /// Pixel size, stored in hundredths by SAI.
    pub size: f32,
    /// Straight sRGB.
    pub color: crate::Color,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
}

impl TextRun {
    pub fn same_style(&self, other: &Self) -> bool {
        self.font == other.font
            && self.size == other.size
            && self.color == other.color
            && self.bold == other.bold
            && self.italic == other.italic
    }
}

/// Remove empty runs and join adjacent stretches with identical attributes.
pub fn normalize_runs(runs: Vec<TextRun>) -> Vec<TextRun> {
    let mut result: Vec<TextRun> = Vec::new();
    for run in runs.into_iter().filter(|r| !r.text.is_empty()) {
        if let Some(last) = result.last_mut().filter(|r| r.same_style(&run)) {
            last.text.push_str(&run.text);
        } else {
            result.push(run);
        }
    }
    result
}

/// Editable text and its canvas placement.
#[derive(Clone, Debug, PartialEq)]
pub struct TextLayer {
    pub origin: [f64; 2],
    pub vertical: bool,
    pub matrix: [f64; 4],
    pub runs: Vec<TextRun>,
    /// Original block, including opaque flags, records and attribute bits.
    /// Unchanged content is saved verbatim; placement edits patch its header.
    /// Content edits regenerate `data`, preserving other original records.
    pub extra: Vec<u8>,
}

impl TextLayer {
    pub fn new(origin: [f64; 2], run: TextRun) -> Self {
        Self {
            origin,
            vertical: false,
            matrix: [1., 0., 0., 1.],
            runs: vec![run],
            extra: Vec::new(),
        }
    }

    pub fn plain_text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// SAI image-size rule: normalize both scaled columns by the new y length
    /// and fold the new/old y-length ratio into sizes stored in hundredths.
    pub fn resampled(&self, sx: f64, sy: f64) -> Option<Self> {
        if !sx.is_finite() || !sy.is_finite() || sx <= 0. || sy <= 0. {
            return None;
        }
        let [a, b, c, d] = self.matrix;
        let old_y = c.hypot(d);
        let new_y = (c * sx).hypot(d * sy);
        if !old_y.is_finite() || !new_y.is_finite() || old_y == 0. || new_y == 0. {
            return None;
        }
        let mut next = self.clone();
        next.origin = [self.origin[0] * sx, self.origin[1] * sy];
        next.matrix = [
            a * sx / new_y,
            b * sy / new_y,
            c * sx / new_y,
            d * sy / new_y,
        ];
        if next
            .origin
            .iter()
            .chain(&next.matrix)
            .any(|v| !v.is_finite())
        {
            return None;
        }
        for run in &mut next.runs {
            let size = f64::from(run.size) * (new_y / old_y);
            // Use the f32 lower endpoint so an existing 0.01px run stays legal.
            if !(f64::from(0.01f32)..=1000.).contains(&size) {
                return None;
            }
            run.size = ((size * 100.).round() / 100.) as f32;
        }
        Some(next)
    }

    /// Apply a canvas affine matrix, preserving the original block and runs.
    pub fn transformed(&self, m: [f64; 6]) -> Option<Self> {
        let mut next = self.clone();
        let [x, y] = self.origin;
        next.origin = [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]];
        let [a, b, c, d] = self.matrix;
        next.matrix = [
            m[0] * a + m[1] * b,
            m[3] * a + m[4] * b,
            m[0] * c + m[1] * d,
            m[3] * c + m[4] * d,
        ];
        // Sumi deliberately mirrors text with the canvas; SAI's behavior is unverified.
        next.origin
            .iter()
            .chain(&next.matrix)
            .all(|v| v.is_finite())
            .then_some(next)
    }
}

#[cfg(test)]
mod tests;
