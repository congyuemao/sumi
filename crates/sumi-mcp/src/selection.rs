//! Selection command conversion and document bounds.

use serde_json::json;
use sumi_core::selection::{Combine, content_bounds};
use sumi_core::{Command, Document, LayerId, SampleSource};

use crate::{SelectArgs, SelectShape};

/// `null` without a selection, else `{"bounds": [x0, y0, x1, y1]}` (x1/y1
/// exclusive).
pub(super) fn selection_json(doc: &Document) -> serde_json::Value {
    match doc.selection_bounds() {
        Some((x0, y0, x1, y1)) => json!({ "bounds": [x0, y0, x1, y1] }),
        None => serde_json::Value::Null,
    }
}

/// Default area for grid warps: the selection's bounds, or the layer's
/// painted area.
pub(super) fn default_area(doc: &Document, layer: LayerId) -> Result<Option<[f64; 4]>, String> {
    let l = doc.layer(layer).map_err(|e| e.to_string())?;
    let b = if doc.selection().tiles.is_empty() {
        content_bounds(&l.tiles)
    } else {
        doc.selection_bounds()
    };
    Ok(b.map(|(x0, y0, x1, y1)| [x0, y0, x1, y1].map(f64::from)))
}

/// The core command for a `select` call.
pub(super) fn select_command(a: SelectArgs) -> Result<Command, String> {
    let shape = a.shape;
    let need = |v: Option<f64>, name: &str| v.ok_or(format!("shape {shape:?} needs `{name}`"));
    Ok(match shape {
        SelectShape::Rect => {
            let [x0, y0, x1, y1] = a
                .rect
                .ok_or("shape \"rect\" needs `rect`: [x0, y0, x1, y1]")?;
            Command::SelectRect {
                x0,
                y0,
                x1,
                y1,
                combine: a.combine,
            }
        }
        SelectShape::Ellipse => {
            let [x0, y0, x1, y1] = a
                .rect
                .ok_or("shape \"ellipse\" needs `rect`: [x0, y0, x1, y1]")?;
            Command::SelectEllipse {
                x0,
                y0,
                x1,
                y1,
                combine: a.combine,
                antialias: a.antialias.unwrap_or(true),
            }
        }
        SelectShape::Polygon => Command::SelectPolygon {
            points: a.points.ok_or("shape \"polygon\" needs `points`")?,
            combine: a.combine,
            antialias: a.antialias.unwrap_or(true),
        },
        SelectShape::Wand => Command::SelectWand {
            x: need(a.x, "x")?,
            y: need(a.y, "y")?,
            source: a
                .source
                .unwrap_or_else(|| a.layer.map_or(SampleSource::Flattened, SampleSource::Layer)),
            tolerance: a.tolerance.unwrap_or(0),
            mode: a.mode,
            gap: a.gap.unwrap_or(0),
            expand: a.expand.unwrap_or(0),
            omissions: a.omissions.unwrap_or(false),
            antialias: a.antialias.unwrap_or(false),
            ignore_selected: a.ignore_selected,
            combine: a.combine,
        },
        SelectShape::LayerOpacity => Command::SelectFromLayerOpacity {
            layer: a.layer.ok_or("shape \"layer_opacity\" needs `layer`")?,
            combine: a.combine,
        },
        SelectShape::All => match a.combine {
            Combine::Replace => Command::SelectAll,
            _ => return Err("shape \"all\" only works with combine \"replace\"".into()),
        },
    })
}
