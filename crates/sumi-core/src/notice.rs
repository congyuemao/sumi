//! Problems and notes meant for people, kept as data: sumi.exe words them
//! in its interface language (`i18n::notice` in sumi-app); `Display` gives
//! English, for MCP clients and logs.

use std::fmt;

/// What ran out of memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory {
    /// A filter or other processing of a large area.
    Processing,
    /// A resampled layer or mask.
    Resample,
    /// A preview larger than 16777216 pixels.
    Preview,
    /// Decoding a bitmap needs its whole pixel buffer.
    BitmapDecode,
    /// A layer's expanded tiles exceed the decoding limit.
    LayerTiles,
    /// A file's composite preview exceeds the decoding limit.
    CompositePreview,
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Memory::Processing => "process a smaller area",
            Memory::Resample => "the resampled layer or mask is too large",
            Memory::Preview => "the preview exceeds 16777216 pixels",
            Memory::BitmapDecode => "decoding the bitmap needs its whole pixel buffer",
            Memory::LayerTiles => "a layer's expanded tiles exceed the decoding limit",
            Memory::CompositePreview => "the composite preview exceeds the decoding limit",
        })
    }
}

/// A layer property a Photoshop file can't keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    PaperTexture,
    WatercolorEdge,
    Binarize,
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Lost::PaperTexture => "paper texture",
            Lost::WatercolorEdge => "watercolor edge",
            Lost::Binarize => "color binarization",
        })
    }
}

/// A problem or note for people.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Notice {
    #[error("Out of memory: {0}.")]
    OutOfMemory(Memory),
    #[error("The canvas is wider than the {max}-pixel limit.")]
    CanvasTooWide { max: u32 },
    #[error("The canvas is taller than the {max}-pixel limit.")]
    CanvasTooTall { max: u32 },
    #[error("The canvas width and height must be greater than zero.")]
    CanvasEmpty,
    #[error("There would be more than {max} layers, the limit.")]
    TooManyLayers { max: usize },
    #[error("Each edge can move by at most ±{max} pixels.")]
    EdgeShiftTooLarge { max: u32 },
    #[error("A {format} image's width and height must be greater than zero.")]
    FormatEmpty { format: &'static str },
    #[error("A {format} image can be at most {max} pixels wide and high.")]
    FormatTooLarge { format: &'static str, max: u32 },
    #[error("The BMP file would exceed its 32-bit size field.")]
    BmpTooLarge,
    #[error("The layer records exceed 256 MiB in total.")]
    LayerRecordsTooLarge,
    #[error("“{layer}” has pixels outside the canvas; they were kept.")]
    PixelsOutsideKept { layer: String },
    #[error("“{layer}”: {} not exported.", list(.lost))]
    NotExported { layer: String, lost: Vec<Lost> },
    #[error("“{layer}” was exported as pixels; its paths or text can't be edited after opening.")]
    ExportedAsPixels { layer: String },
    #[error("“{layer}” is a ruler or a layer sumi can't draw; not exported.")]
    LayerSkipped { layer: String },
    #[error("Skipped the SAI Ver.1 virtual file {path}.")]
    Sai1FileSkipped { path: String },
    /// A sentence worded where it happens ([`Notice::keyed`]): `zh` is the
    /// interface key sumi.exe translates, `en` the English for everyone
    /// else; both take `{name}` placeholders from `args`.
    #[error("{}", fill(en, args))]
    Keyed {
        zh: &'static str,
        en: &'static str,
        args: Vec<(&'static str, String)>,
    },
    /// Already worded (English).
    #[error("{0}")]
    Text(String),
}

impl Notice {
    /// A sentence for people: the Chinese text (sumi.exe's translation key,
    /// so it must also be in its `lang/*.txt`), the English text, and the
    /// values of their `{name}` placeholders.
    pub fn keyed(
        zh: &'static str,
        en: &'static str,
        args: &[(&'static str, &dyn fmt::Display)],
    ) -> Notice {
        Notice::Keyed {
            zh,
            en,
            args: args.iter().map(|(k, v)| (*k, v.to_string())).collect(),
        }
    }
}

/// `template` with each `{name}` replaced by its value in `args`.
pub fn fill(template: &str, args: &[(&'static str, String)]) -> String {
    let mut out = template.to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

fn list(lost: &[Lost]) -> String {
    lost.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// As its English sentence (MCP replies).
impl serde::Serialize for Notice {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// The notice an `io::Error` carries, or its text.
impl From<std::io::Error> for Notice {
    fn from(e: std::io::Error) -> Self {
        match e.get_ref().and_then(|inner| inner.downcast_ref::<Notice>()) {
            Some(n) => n.clone(),
            None => Notice::Text(e.to_string()),
        }
    }
}

impl From<String> for Notice {
    fn from(text: String) -> Self {
        Notice::Text(text)
    }
}

impl From<&str> for Notice {
    fn from(text: &str) -> Self {
        Notice::Text(text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_read_as_english() {
        assert_eq!(
            Notice::NotExported {
                layer: "Layer1".into(),
                lost: vec![Lost::PaperTexture, Lost::Binarize]
            }
            .to_string(),
            "“Layer1”: paper texture, color binarization not exported."
        );
        assert_eq!(
            Notice::OutOfMemory(Memory::Preview).to_string(),
            "Out of memory: the preview exceeds 16777216 pixels."
        );
    }
}
