//! Replies of changing tools: the outcome, how long it took and, when the
//! caller asks with `preview`, a picture of the result in the same reply.

use std::time::Instant;

use base64::Engine as _;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use sumi_core::{BrushParams, Command, Dirty, Document, Editor, Outcome, ToolKind};

use crate::args::{Look, Preview, PreviewMode};
use crate::response::{ToolResult, ok_json, tool_error};
use crate::{SumiServer, view};

/// Default longest side of a preview image.
const PREVIEW_SIZE: u32 = 512;

/// Milliseconds since `t`, rounded to 0.1.
pub(crate) fn ms_since(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0
}

/// The JSON of one command's outcome (as `run` always reported it).
pub(crate) fn outcome_json(o: &Outcome) -> Value {
    match o {
        Outcome::LayerAdded { layer } => json!({ "ok": true, "layer": layer }),
        Outcome::PathAdded { layer, path } => json!({ "ok": true, "layer": layer, "path": path }),
        Outcome::Done => json!({ "ok": true }),
    }
}

/// Canvas area a stroke can change: its points grown by the brush. `None`
/// when that is not known cheaply (symmetry, scatter, other commands).
pub(crate) fn stroke_bounds(cmd: &Command) -> Option<[f32; 4]> {
    let Command::Stroke {
        points,
        brush,
        symmetry: None,
        ..
    } = cmd
    else {
        return None;
    };
    if points.is_empty() || brush.tool == ToolKind::Scatter {
        return None;
    }
    let reach = reach(brush);
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in points {
        b = [
            b[0].min(p.x - reach),
            b[1].min(p.y - reach),
            b[2].max(p.x + reach),
            b[3].max(p.y + reach),
        ];
    }
    Some(b)
}

/// How far paint can land from the stroke line: half the brush, bristle
/// tufts spread a little wider, and the watercolor blur a little more.
fn reach(brush: &BrushParams) -> f32 {
    let r = brush.size / 2.0;
    let r = if brush.shape.is_some() { r * 1.2 } else { r };
    r + 4.0
}

/// The union of several areas (`None` if any is unknown).
pub(crate) fn union(areas: impl IntoIterator<Item = Option<[f32; 4]>>) -> Option<[f32; 4]> {
    let mut out: Option<[f32; 4]> = None;
    for a in areas {
        let a = a?;
        out = Some(match out {
            None => a,
            Some(b) => [
                b[0].min(a[0]),
                b[1].min(a[1]),
                b[2].max(a[2]),
                b[3].max(a[3]),
            ],
        });
    }
    out
}

/// The "auto" preview area: the changed area (`bounds`, else the changed
/// tiles) with context around it, inside the canvas. `None` = the whole
/// canvas (everything changed, or nothing did).
/// The canvas area a change touched: the strokes' `bounds` when known,
/// else the changed tiles; the whole canvas when everything changed;
/// `None` when nothing did.
fn changed_area(doc: &Document, bounds: Option<[f32; 4]>, dirty: &Dirty) -> Option<[f32; 4]> {
    let (cw, ch) = (doc.width as f32, doc.height as f32);
    let b = match (bounds, dirty) {
        (_, Dirty::Nothing) => return None,
        (Some(b), _) => b,
        (None, Dirty::Tiles(keys)) if !keys.is_empty() => {
            let t = sumi_core::tile::TILE as f32;
            let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for &(x, y) in keys {
                let (x, y) = (x as f32 * t, y as f32 * t);
                b = [b[0].min(x), b[1].min(y), b[2].max(x + t), b[3].max(y + t)];
            }
            b
        }
        (None, Dirty::Tiles(_)) => return None,
        (None, Dirty::All) => [0.0, 0.0, cw, ch],
    };
    let b = [b[0].max(0.0), b[1].max(0.0), b[2].min(cw), b[3].min(ch)];
    (b[2] > b[0] && b[3] > b[1]).then_some(b)
}

fn auto_region(doc: &Document, area: Option<[f32; 4]>) -> Option<[u32; 4]> {
    let (cw, ch) = (doc.width as f32, doc.height as f32);
    let area = area?;
    // context: 15 % of the larger side, at least 32 px; at least 96 px
    // shown in each direction so a dot is not blown up to the whole image
    let side = (area[2] - area[0]).max(area[3] - area[1]);
    let m = (side * 0.15).max(32.0);
    let mut r = [area[0] - m, area[1] - m, area[2] + m, area[3] + m];
    for (lo, hi, max) in [(0, 2, cw), (1, 3, ch)] {
        let short = 96.0 - (r[hi] - r[lo]);
        if short > 0.0 {
            r[lo] -= short / 2.0;
            r[hi] += short / 2.0;
        }
        r[lo] = r[lo].max(0.0);
        r[hi] = r[hi].min(max);
    }
    let r = [
        r[0].floor() as u32,
        r[1].floor() as u32,
        r[2].ceil() as u32,
        r[3].ceil() as u32,
    ];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

impl Look {
    fn wanted(&self) -> Option<Preview> {
        match self.preview {
            None | Some(Preview::Mode(PreviewMode::Off)) => None,
            other => other,
        }
    }

    /// Refuse an area that cannot be shown before anything is changed. On a
    /// canvas whose size the call may still change pass `None`: then only
    /// areas that are empty on every canvas are refused.
    pub(crate) fn check(&self, canvas: Option<(u32, u32)>) -> Result<(), String> {
        if let Some(Preview::Region(r)) = self.wanted() {
            let (w, h) = canvas.unwrap_or((u32::MAX, u32::MAX));
            view::clamp_region(w, h, Some(r)).map_err(|e| format!("preview: {e}"))?;
        }
        Ok(())
    }
}

/// Freeze the active guide in the command so journal replay uses the same geometry.
pub(crate) fn resolve_symmetry(doc: &Document, cmd: &mut Command) {
    match cmd {
        Command::Stroke { symmetry, .. }
        | Command::PenStroke { symmetry, .. }
        | Command::PenPath { symmetry, .. }
        | Command::AddFigurePath { symmetry, .. }
        | Command::AddFigure { symmetry, .. }
            if symmetry.is_none() =>
        {
            *symmetry = doc
                .active_symmetry_ruler()
                .and_then(|l| l.symm.as_ref())
                .map(|r| r.symmetry());
        }
        _ => {}
    }
}

impl SumiServer {
    /// Apply one command and reply with its outcome, its time and the
    /// preview `look` asks for.
    pub(crate) fn run_look(&self, mut cmd: Command, look: &Look) -> ToolResult {
        let mut ed = self.lock();
        if let Err(e) = look.check(Some((ed.document().width, ed.document().height))) {
            return tool_error(e);
        }
        resolve_symmetry(ed.document(), &mut cmd);
        let bounds = stroke_bounds(&cmd);
        let note = crate::stroke_notes::command_note(&cmd);
        let color = Self::stroke_color(&cmd);
        ed.take_dirty();
        let t = Instant::now();
        match ed.apply_with_paint(cmd) {
            Ok((o, painted)) => {
                if painted {
                    self.note_paint_color(color);
                }
                let mut body = outcome_json(&o);
                if let Some(note) = note {
                    body["notes"] = json!([format!("stroke 1: {note}")]);
                }
                body["timing"] = json!({ "execute_ms": ms_since(t) });
                self.reply(&mut ed, body, look, bounds)
            }
            Err(e) => tool_error(e),
        }
    }

    /// Finish a change: `body` plus, when `look` asks, a picture of the
    /// result. Call [`Editor::take_dirty`] before the change so the "auto"
    /// area covers only this change.
    ///
    /// The change is already made here. A picture that cannot be produced is
    /// therefore reported beside the result (`preview_error`), never as a
    /// failed call: a client that repeats a "failed" call would paint twice.
    pub(crate) fn reply(
        &self,
        ed: &mut Editor,
        mut body: Value,
        look: &Look,
        bounds: Option<[f32; 4]>,
    ) -> ToolResult {
        let dirty = ed.take_dirty();
        // a dry run is taken back right after: never an autosave
        if body["dry_run"] != json!(true) {
            self.checkpoints
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .maybe_auto(ed);
        }
        let area = changed_area(ed.document(), bounds, &dirty);
        if body.get("changed_area").is_none() {
            body["changed_area"] = json!(area.map(|b| [
                b[0].floor() as u32,
                b[1].floor() as u32,
                b[2].ceil() as u32,
                b[3].ceil() as u32,
            ]));
        }
        let Some(want) = look.wanted() else {
            return ok_json(body);
        };
        let doc = ed.document();
        let asked = match want {
            Preview::Mode(PreviewMode::Auto) => auto_region(doc, area),
            Preview::Region(r) => Some(r),
            _ => None,
        };
        let region = match view::clamp_region(doc.width, doc.height, asked) {
            Ok(r) => r,
            Err(e) => {
                body["preview_error"] = json!(e);
                return ok_json(body);
            }
        };
        let max = look.preview_size.unwrap_or(PREVIEW_SIZE).clamp(16, 2048);
        let t = Instant::now();
        let (pixels, v) = match view::document_image(doc, region, max, look.preview_grid) {
            Ok(v) => v,
            Err(e) => {
                body["preview_error"] = json!(e);
                return ok_json(body);
            }
        };
        let render_ms = ms_since(t);
        let t = Instant::now();
        let v = match v.encode(&pixels) {
            Ok(v) => v,
            Err(e) => {
                body["preview_error"] = json!(e);
                return ok_json(body);
            }
        };
        let encode_ms = ms_since(t);
        body["preview"] = json!({
            "canvas": [doc.width, doc.height],
            "region": v.region,
            "image": [v.size.0, v.size.1],
            "scale": v.scale,
            "scale_x": v.scales[0],
            "scale_y": v.scales[1],
            "grid": v.grid,
            "to_canvas": "canvas_x = region[0] + image_x / scale_x, canvas_y = region[1] + image_y / scale_y",
        });
        if !body["timing"].is_object() {
            body["timing"] = json!({});
        }
        body["timing"]["preview_render_ms"] = json!(render_ms);
        body["timing"]["preview_encode_ms"] = json!(encode_ms);
        self.saw_canvas();
        let data = base64::engine::general_purpose::STANDARD.encode(&v.png);
        Ok(CallToolResult::success(vec![
            ContentBlock::text(body.to_string()),
            ContentBlock::image(data, "image/png"),
        ]))
    }
}
