//! Data exchanged with the UI for one attached call. No UI locks or handles cross threads.
use std::path::PathBuf;
use std::sync::{Arc, MutexGuard};

use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};
use sumi_core::{BrushParams, Color, Command, Document, Editor, Target, ToolKind};

use crate::reference::Reference;
use crate::{
    SumiServer,
    presets::complete_brush,
    response::{ToolResult, ok_json, tool_error},
};

#[derive(Serialize)]
pub struct WindowTool {
    pub uid: i128,
    pub name: String,
    pub kind: String,
    pub panel: &'static str,
    pub group: String,
    pub set: Option<usize>,
    pub cell: usize,
    pub custom: bool,
    pub current: bool,
    #[serde(serialize_with = "brush_json")]
    pub brush: BrushParams,
}

fn brush_json<S: Serializer>(brush: &BrushParams, s: S) -> Result<S::Ok, S::Error> {
    complete_brush(brush).serialize(s)
}

#[derive(Clone)]
pub struct ReferencePixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Serialize)]
pub struct ReferenceInfo {
    /// Stable while the window stays open; pass it to set_reference(window).
    pub id: u64,
    pub index: usize,
    pub filename: String,
    pub width: u32,
    pub height: u32,
}

pub fn accepts_brush(name: &str) -> bool {
    matches!(
        name,
        "draw_stroke" | "apply_commands" | "preview_brush" | "scratch_paint" | "save_brush_preset"
    )
}

/// What a tool call needs from the painting window besides the colors,
/// swatches and reference list every call gets. The window collects only
/// these, so it never has to know what the tools do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// The tool panel ([`WindowState::tools`]).
    pub tools: bool,
    /// A copy of the scratch pad document.
    pub scratch_pad: bool,
    /// The pixels of the reference window named in the `window` argument
    /// ([`WindowState::selected_reference`]).
    pub reference_pixels: bool,
}

pub fn needs(name: &str) -> Needs {
    Needs {
        tools: name == "window_state" || accepts_brush(name),
        scratch_pad: matches!(name, "scratch_paint" | "scratch_pick"),
        reference_pixels: name == "set_reference",
    }
}

pub struct WindowState {
    pub foreground: Color,
    pub background: Color,
    pub tools: Vec<WindowTool>,
    pub swatches: Vec<Option<Color>>,
    pub references: Vec<ReferenceInfo>,
    pub scratch_size: [u32; 2],
    /// Only set_reference(window) receives a source image.
    pub selected_reference: Option<(u64, ReferencePixels)>,
    /// Remaining capacity for an AI image, allowing replacement of its previous window.
    pub reference_budget: usize,
    /// Batches of the active editor that another connected AI client made;
    /// undo and checkpoint restore stop before them.
    pub foreign_batches: Vec<u64>,
}

impl WindowState {
    pub(crate) fn brush(&self, base: &str) -> Result<Value, String> {
        let current = base == "window";
        let key = base.strip_prefix("window:").unwrap_or("");
        let uid = key.strip_prefix('#').and_then(|s| s.parse::<i128>().ok());
        let mut matches = self.tools.iter().filter(|t| {
            if current {
                t.current
            } else if let Some(id) = uid {
                t.uid == id
            } else {
                t.name == key
            }
        });
        let tool = matches
            .next()
            .ok_or_else(|| format!("no matching tool for {base:?}; see window_state"))?;
        let rest: Vec<_> = matches.collect();
        if !rest.is_empty() {
            let candidates: Vec<_> = std::iter::once(tool)
                .chain(rest)
                .map(|t| format!("{} cell {} (window:#{})", t.group, t.cell, t.uid))
                .collect();
            return Err(format!("ambiguous {base:?}: {}", candidates.join(", ")));
        }
        let mut brush = complete_brush(&tool.brush);
        brush["color"] = json!(self.foreground);
        Ok(brush)
    }
}

#[derive(Default)]
pub struct WindowChanges {
    pub scratch: Option<Document>,
    pub foreground: Option<Color>,
    pub background: Option<Color>,
    pub swatches: Vec<SwatchCell>,
    pub close_reference: bool,
    /// Install the decoded image in the UI before committing the MCP reference.
    pub open_reference: Option<(PathBuf, Reference)>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SwatchCell {
    pub index: usize,
    /// An explicit null clears this cell.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    #[schemars(schema_with = "Option::<Color>::json_schema")]
    pub color: Option<Color>,
}

#[derive(Deserialize, JsonSchema)]
struct SwatchArgs {
    cells: Vec<SwatchCell>,
}

#[derive(Deserialize, JsonSchema)]
struct ColorArgs {
    foreground: Option<Color>,
    background: Option<Color>,
}

impl SumiServer {
    /// Called on the worker's server clone before dispatch. Large scratch tiles are COW.
    pub fn attach_window(&mut self, window: WindowState, scratch: Option<Document>) {
        self.window = Some(Arc::new(window));
        self.scratch_before = scratch
            .as_ref()
            .map(|doc| Arc::new(doc.layers[0].tiles.clone()));
        self.scratch = Arc::new(std::sync::Mutex::new(scratch.map(Editor::new)));
        self.window_changes = Default::default();
    }

    pub fn take_window_changes(&self) -> WindowChanges {
        let mut changes = std::mem::take(&mut *self.changes());
        if let Some(ed) = self
            .scratch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            && let Some(before) = &self.scratch_before
        {
            let doc = ed.document();
            let after = &doc.layers[0].tiles;
            if before
                .keys()
                .chain(after.keys())
                .any(|key| doc.tile_pixels_changed(*key, before.get(key), after.get(key)))
            {
                changes.scratch = Some(doc.clone());
            }
        }
        changes
    }

    pub(crate) fn changes(&self) -> MutexGuard<'_, WindowChanges> {
        self.window_changes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn stroke_color(cmd: &Command) -> Option<Color> {
        match cmd {
            Command::Stroke {
                brush,
                target: Target::Pixels,
                ..
            } if !matches!(
                brush.tool,
                ToolKind::Eraser | ToolKind::BinaryEraser | ToolKind::Blur | ToolKind::Smudge
            ) =>
            {
                Some(brush.color)
            }
            Command::PenStroke { style, .. } | Command::PenPath { style, .. } => Some(style.color),
            _ => None,
        }
    }

    pub(crate) fn note_paint_color(&self, color: Option<Color>) {
        if self.attached && color.is_some() {
            self.changes().foreground = color;
        }
    }
}

#[tool_router(router = window_router, vis = "pub(crate)")]
impl SumiServer {
    #[tool(
        description = "Attached window only. Read its foreground/background, current tool and all tool cells with complete brush settings, current swatch page (null = empty), reference windows and scratch page dimensions. Indices are zero-based."
    )]
    fn window_state(&self) -> ToolResult {
        let Some(w) = &self.window else {
            return tool_error("window state unavailable");
        };
        ok_json(json!({"foreground":w.foreground, "background":w.background,
            "current_tool":w.tools.iter().find(|t| t.current), "tools":w.tools,
            "swatches":w.swatches, "references":w.references,"scratch_size":w.scratch_size}))
    }

    #[tool(
        description = "Attached window only. Set foreground and/or background (#rrggbb). Omitted colors keep their values."
    )]
    fn set_window_colors(&self, Parameters(a): Parameters<ColorArgs>) -> ToolResult {
        let Some(w) = &self.window else {
            return tool_error("window state unavailable");
        };
        let mut d = self.changes();
        d.foreground = a.foreground;
        d.background = a.background;
        ok_json(
            json!({"foreground":a.foreground.unwrap_or(w.foreground),"background":a.background.unwrap_or(w.background)}),
        )
    }

    #[tool(
        description = "Attached window only. Update cells on the current swatch page, in order. Use zero-based index and color (#rrggbb or null to clear). An invalid cell rejects the whole batch. Changes persist with the window palette."
    )]
    fn set_window_swatches(&self, Parameters(a): Parameters<SwatchArgs>) -> ToolResult {
        let Some(w) = &self.window else {
            return tool_error("window state unavailable");
        };
        if let Some(c) = a.cells.iter().find(|c| c.index >= w.swatches.len()) {
            return tool_error(format!(
                "swatch index {} outside page of {} cells",
                c.index,
                w.swatches.len()
            ));
        }
        let count = a.cells.len();
        self.changes().swatches = a.cells;
        ok_json(json!({"updated": count}))
    }
}
