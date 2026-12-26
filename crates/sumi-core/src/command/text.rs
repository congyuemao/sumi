//! Text content swaps and their rendered tiles, in one undo step.
use std::{collections::HashSet, sync::Arc};

use super::{Outcome, Revert, tree};
use crate::{
    Color, Document, Error, LayerId, Result,
    text::{self, TextLayer, TextRun},
};

/// Windows (`\r\n`) and old Mac (`\r`) line breaks as `\n`. The layout takes
/// every control character for a line break, so a pair would make two.
pub(super) fn line_breaks(text: String) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    }
}

fn validate(t: &TextLayer) -> Result<()> {
    // The file reader gives up on longer text, so a layer over the limit would
    // be saved and not come back. Every way to set text passes here.
    if t.runs.len() > text::MAX_RUNS
        || t.runs.iter().map(|r| r.text.chars().count()).sum::<usize>() > text::MAX_CHARS
    {
        return Err(Error::Invalid(format!(
            "text allows at most {} characters and {} runs",
            text::MAX_CHARS,
            text::MAX_RUNS,
        )));
    }
    if !text::fits(&t.runs) {
        return Err(Error::Invalid(
            "too much text at this size: the squared sizes of all characters may add up to \
             67108864 (for example 6710 characters of size 100), with at most 256 fonts"
                .into(),
        ));
    }
    if t.origin.iter().any(|v| !v.is_finite() || v.abs() > 1e7)
        || t.runs
            .iter()
            .any(|r| !r.size.is_finite() || !(0.01..=1000.0).contains(&r.size))
    {
        return Err(Error::Invalid(
            "text requires finite x/y within ±10000000 and size in 0.01..=1000".into(),
        ));
    }
    Ok(())
}

pub(super) fn add(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
    content: TextLayer,
) -> Result<(Outcome, Revert)> {
    validate(&content)?;
    let name = name.or_else(|| {
        // the first line that shows something: a layer name is one line
        let plain = content.plain_text();
        let line = plain.lines().find(|l| !l.trim().is_empty())?;
        Some(line.chars().take(16).collect())
    });
    let named = name.is_some();
    let drawn = text::render(&content, (doc.width, doc.height));
    let (outcome, revert) = tree::add_layer(doc, name, above, parent, None)?;
    if let Outcome::LayerAdded { layer } = outcome {
        let l = doc.layer_mut(layer)?;
        if !named {
            l.props.name = crate::names::text_layer(layer);
        }
        l.tiles = drawn;
        l.text = Some(Arc::new(content));
    }
    Ok((outcome, revert))
}

pub(super) fn replace(doc: &mut Document, layer: LayerId, new: TextLayer) -> Result<Revert> {
    validate(&new)?;
    let old = doc
        .layer(layer)?
        .text
        .clone()
        .ok_or_else(|| Error::Invalid(format!("layer {layer} is not a text layer")))?;
    let mut drawn = text::render(&new, (doc.width, doc.height));
    let l = doc.layer_mut(layer)?;
    let keys: HashSet<_> = l.tiles.keys().chain(drawn.keys()).copied().collect();
    let tiles = keys
        .into_iter()
        .map(|key| {
            let before = match drawn.remove(&key) {
                Some(t) => l.tiles.insert(key, t),
                None => l.tiles.remove(&key),
            };
            (key, before)
        })
        .collect();
    l.text = Some(Arc::new(new));
    Ok(Revert::Group(vec![
        Revert::Tiles { layer, tiles },
        Revert::Text {
            layer,
            text: Some(old),
        },
    ]))
}

#[derive(Default)]
pub(super) struct Change {
    pub runs: Option<Vec<TextRun>>,
    pub text: Option<String>,
    pub font: Option<String>,
    pub size: Option<f32>,
    pub color: Option<Color>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub vertical: Option<bool>,
    pub hinted: Option<bool>,
    pub x: Option<f64>,
    pub y: Option<f64>,
}

pub(super) fn set(doc: &mut Document, layer: LayerId, change: Change) -> Result<Revert> {
    let old = doc.layer(layer)?.text.clone().ok_or_else(|| {
        Error::Invalid(format!(
            "layer {layer} is not a text layer (add one with add_text)"
        ))
    })?;
    let mut new = (*old).clone();
    let Change {
        runs,
        text,
        font,
        size,
        color,
        bold,
        italic,
        vertical,
        hinted,
        x,
        y,
    } = change;
    let attributes = text.is_some()
        || font.is_some()
        || size.is_some()
        || color.is_some()
        || bold.is_some()
        || italic.is_some();
    if let Some(runs) = runs {
        if attributes {
            return Err(Error::Invalid(
                "choose either runs or text/font/size/color/bold/italic, not both".into(),
            ));
        }
        new.runs = runs;
        validate(&new)?;
        new.runs = text::normalize_runs(new.runs);
        if new.runs.is_empty() {
            // Match legacy clearing, including the previous first-run style.
            let mut run = old.runs.first().cloned().unwrap_or(TextRun {
                text: String::new(),
                font: "Microsoft YaHei".into(),
                size: 24.0,
                color: Color::BLACK,
                bold: false,
                italic: false,
            });
            run.text.clear();
            new.runs.push(run);
        }
    } else if attributes || vertical.is_some() {
        let mut run = new.runs.first().cloned().unwrap_or(TextRun {
            text: String::new(),
            font: "Microsoft YaHei".into(),
            size: 24.0,
            color: Color::BLACK,
            bold: false,
            italic: false,
        });
        run.text = text.unwrap_or_else(|| new.plain_text());
        if let Some(v) = font {
            run.font = v;
        }
        if let Some(v) = size {
            run.size = v;
        }
        if let Some(v) = color {
            run.color = v;
        }
        if let Some(v) = bold {
            run.bold = v;
        }
        if let Some(v) = italic {
            run.italic = v;
        }
        new.runs = vec![run];
    }
    if let Some(v) = vertical {
        new.vertical = v;
    }
    if let Some(v) = hinted {
        new.set_hinted(v);
    }
    if let Some(v) = x {
        new.origin[0] = v;
    }
    if let Some(v) = y {
        new.origin[1] = v;
    }
    replace(doc, layer, new)
}
