//! Canvas background modes adapted from GrazySAI, crates/paint-core/src/document.rs
//! (set_background and display_bg, commit 0dece6ff, MIT).

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// An opaque sRGB color, written as `"#rrggbb"` in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub [u8; 3]);

impl Color {
    pub const BLACK: Color = Color([0, 0, 0]);
    pub const WHITE: Color = Color([255, 255, 255]);

    /// Straight (non-premultiplied) channels in 0..=1.
    pub fn to_f32(self) -> [f32; 3] {
        self.0.map(|c| f32::from(c) / 255.0)
    }
}

/// SAI stores the display mode and the chosen custom color independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CanvasBackground {
    pub mode: u8,
    pub color: Color,
}

impl CanvasBackground {
    pub fn from_paper(paper: Option<Color>) -> Self {
        let gray = Color([0x80; 3]);
        let (mode, color) = match paper {
            None => (0x00, gray),
            Some(Color::WHITE) => (0x01, gray),
            Some(Color::BLACK) => (0x11, gray),
            Some(color) => (0x21, color),
        };
        Self { mode, color }
    }

    pub fn is_selectable(self) -> bool {
        matches!(
            self.mode,
            0x00 | 0x10 | 0x20 | 0x30 | 0x40 | 0x01 | 0x11 | 0x21
        )
    }

    /// The composited paper, including the opaque-white fallback for unknown kinds.
    pub fn paper(self) -> Option<Color> {
        match (self.mode & 0xf != 0, self.mode >> 4) {
            (false, 0..=4) => None,
            (true, 1) => Some(Color::BLACK),
            (true, 2) => Some(self.color),
            _ => Some(Color::WHITE),
        }
    }

    /// The two alternating colors behind transparent pixels on screen.
    pub fn preview_colors(self) -> [Color; 2] {
        match self.mode {
            0x00 => [Color::WHITE, Color([223; 3])],
            0x10 => [Color([128; 3]), Color([96; 3])],
            0x20 => [Color::WHITE; 2],
            0x30 => [Color::BLACK; 2],
            0x40 => [self.color; 2],
            _ => [self.paper().unwrap_or(Color::WHITE); 2],
        }
    }
}

impl Default for Color {
    fn default() -> Self {
        Color::BLACK
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl FromStr for Color {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("expected a color like \"#1a2b3c\", got {s:?}"));
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string());
        Ok(Color([byte(0)?, byte(2)?, byte(4)?]))
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for Color {
    fn schema_name() -> Cow<'static, str> {
        "Color".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "pattern": "^#?[0-9a-fA-F]{6}$",
            "description": "sRGB color as \"#rrggbb\"",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_hex() {
        let c: Color = "#1A2b3c".parse().unwrap();
        assert_eq!(c, Color([0x1a, 0x2b, 0x3c]));
        assert_eq!(c.to_string(), "#1a2b3c");
        assert!("#12345".parse::<Color>().is_err());
        assert!("zzzzzz".parse::<Color>().is_err());
    }
}
