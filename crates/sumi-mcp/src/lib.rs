//! The sumi MCP server: exposes a painting session as MCP tools.
//!
//! Every tool that changes the picture goes through
//! [`sumi_core::Editor::apply`], the same path the GUI will use, so changes
//! made by an agent are undoable like any other edit.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rmcp::model::{ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool_handler};
use serde_json::json;
use sumi_core::{Color, Command, Document, Editor, StrokePoint};

mod args;
pub mod attach;
mod brush_lab;
mod brushes;
mod canvas;
mod checkpoint;
mod files;
mod history;
mod instructions;
mod linework;
mod paper_lab;
mod persgrid;
mod persruler;
mod presets;
mod preview;
mod recovery;
mod reference;
mod response;
mod scratch;
mod selection;
mod stroke_notes;
mod symmruler;
mod tools;
mod transform;
mod verify;
mod view;
pub mod window;

pub use args::*;
pub use files::use_app_asset_folders;

use instructions::INSTRUCTIONS;
use response::{ToolResult, ok_json, tool_error};
use selection::selection_json;

/// Canvas the server starts with, so tools work before `new_document`.
pub const DEFAULT_SIZE: (u32, u32) = (1024, 1024);

#[derive(Clone)]
pub struct SumiServer {
    editor: Arc<Mutex<Editor>>,
    recovery: Option<Arc<recovery::Recovery>>,
    attached: bool,
    window: Option<Arc<window::WindowState>>,
    window_changes: Arc<Mutex<window::WindowChanges>>,
    displaced: Arc<Mutex<Option<Editor>>>,
    /// Strokes drawn since the agent last looked with `get_canvas`.
    unseen_strokes: Arc<AtomicU32>,
    /// The scratch pad (调色盘 in the window), made on first use.
    scratch: Arc<Mutex<Option<Editor>>>,
    /// Original page pixels for this attached call (tiles are copy-on-write).
    scratch_before: Option<Arc<sumi_core::selection::Tiles>>,
    /// Named and automatic checkpoints of the picture.
    checkpoints: Arc<Mutex<checkpoint::Checkpoints>>,
    /// The reference picture beside the document (set_reference).
    reference: Arc<Mutex<Option<reference::Reference>>>,
    /// Numbers apply_commands calls (`batch` in its reply).
    batches: Arc<AtomicU64>,
    /// Brushes saved with save_brush_preset.
    user_presets: Arc<Mutex<presets::UserPresets>>,
}

/// After this many strokes without a look, stroke results nudge the agent
/// to call `get_canvas`.
const LOOK_AFTER_STROKES: u32 = 12;

impl SumiServer {
    pub fn new() -> Self {
        let doc = Document::new(DEFAULT_SIZE.0, DEFAULT_SIZE.1, Some(Color::WHITE))
            .expect("default canvas size is valid");
        Self::with_editor(Editor::new(doc))
    }

    pub fn with_editor(mut editor: Editor) -> Self {
        editor.set_author(sumi_core::command::Author::Agent);
        SumiServer {
            attached: false,
            window: None,
            window_changes: Default::default(),
            recovery: None,
            displaced: Arc::new(Mutex::new(None)),
            editor: Arc::new(Mutex::new(editor)),
            unseen_strokes: Arc::new(AtomicU32::new(0)),
            scratch: Arc::new(Mutex::new(None)),
            scratch_before: None,
            checkpoints: Arc::new(Mutex::new(checkpoint::Checkpoints::default())),
            reference: Arc::new(Mutex::new(None)),
            batches: Arc::new(AtomicU64::new(0)),
            user_presets: Arc::new(Mutex::new(presets::UserPresets::default())),
        }
    }

    /// Transfer ownership for a call; the UI displays only document snapshots.
    pub fn attach_editor(&mut self, mut editor: Editor) {
        self.attached = true;
        editor.set_author(sumi_core::command::Author::Agent);
        *self.lock() = editor;
    }

    pub fn take_displaced(&self) -> Option<Editor> {
        self.displaced
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn replace_document(
        &self,
        ed: &mut Editor,
        doc: Document,
        file: Option<&std::path::Path>,
    ) -> anyhow::Result<()> {
        let mut next = Editor::new(doc);
        next.set_author(sumi_core::command::Author::Agent);
        if let Some(r) = &self.recovery {
            r.start(&mut next, file)?;
        }
        let old = std::mem::replace(ed, next);
        if self.attached {
            *self.displaced.lock().unwrap_or_else(|e| e.into_inner()) = Some(old);
        }
        Ok(())
    }

    /// Move the completed editor back to its UI owner after the tool returns.
    pub fn take_editor(&self) -> Editor {
        std::mem::replace(
            &mut *self.lock(),
            Editor::new(Document::new(1, 1, None).unwrap()),
        )
    }

    /// Keep saved brush presets in `file` (read now, written on every
    /// change) instead of only for this session.
    pub fn with_preset_file(self, file: std::path::PathBuf) -> Self {
        *self.user_presets.lock().unwrap_or_else(|e| e.into_inner()) =
            presets::UserPresets::load(file);
        self
    }

    /// Where the sumi-mcp program keeps saved brush presets:
    /// `SUMI_MCP_PRESETS`, else `%APPDATA%\sumi\mcp-brush-presets.json`.
    pub fn default_preset_file() -> Option<std::path::PathBuf> {
        std::env::var_os("SUMI_MCP_PRESETS")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("APPDATA").map(|d| {
                    std::path::PathBuf::from(d)
                        .join("sumi")
                        .join("mcp-brush-presets.json")
                })
            })
    }

    fn lock(&self) -> MutexGuard<'_, Editor> {
        // A panic while holding the lock cannot leave the document half
        // edited (commands validate before mutating), so keep serving.
        self.editor.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self, cmd: Command) -> ToolResult {
        self.run_look(cmd, &Look::default())
    }

    /// Run a command and report the selection afterwards (for commands that
    /// change or move it).
    fn run_with_selection(&self, cmd: Command) -> ToolResult {
        let mut ed = self.lock();
        match ed.apply(cmd) {
            Ok(_) => ok_json(json!({ "ok": true, "selection": selection_json(ed.document()) })),
            Err(e) => tool_error(e),
        }
    }

    /// Count `n` new strokes; once enough pile up unseen, append a reminder
    /// to look at the canvas to a successful result. A result that already
    /// shows the picture (`preview`) counts as a look.
    fn note_strokes(&self, n: u32, result: ToolResult) -> ToolResult {
        let shown = result
            .as_ref()
            .is_ok_and(|r| r.content.iter().any(|c| c.as_image().is_some()));
        if shown {
            return result;
        }
        let unseen = self.unseen_strokes.fetch_add(n, Ordering::Relaxed) + n;
        match result {
            Ok(mut r) if n > 0 && unseen >= LOOK_AFTER_STROKES && r.is_error != Some(true) => {
                r.content.push(ContentBlock::text(format!(
                    "hint: {unseen} strokes since you last looked. Call get_canvas (region = the part you just drew)                      or pass preview \"auto\", and check proportions, angles and placement against your plan before                      drawing more; undo what is off."
                )));
                Ok(r)
            }
            other => other,
        }
    }

    /// The agent just saw the canvas.
    fn saw_canvas(&self) {
        self.unseen_strokes.store(0, Ordering::Relaxed);
    }

    fn info_json(ed: &Editor) -> serde_json::Value {
        let doc = ed.document();
        json!({
            "width": doc.width,
            "height": doc.height,
            "dpi": f64::from(doc.resolution) * 2.54 / 65536.0,
            "unit": sumi_core::command::LengthUnit::ALL.get(usize::from(doc.file_extra.flags[0])),
            "dpi_unit": (["ppi", "ppcm"].get(usize::from(doc.file_extra.flags[1]))),
            "effect_color": doc.effect_color,
            "background": doc.background.map(|c| c.to_string()),
            "layers": doc.guide_layer_infos(),
            "selection": selection_json(doc),
            "can_undo": ed.can_undo(),
            "can_redo": ed.can_redo(),
            "undo_step": ed.undo_step(),
            "redo_step": ed.redo_step(),
        })
    }
}

impl Default for SumiServer {
    fn default() -> Self {
        Self::new()
    }
}

impl SumiServer {
    fn router(attached: bool) -> rmcp::handler::server::router::tool::ToolRouter<Self> {
        let router = Self::tool_router();
        if attached {
            router + Self::window_router()
        } else {
            router
        }
    }
}

#[tool_handler(router = Self::router(self.attached))]
impl ServerHandler for SumiServer {
    async fn call_tool(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        if let Err(e) = self.resolve_window_inputs(&mut request) {
            return attach::error(e);
        }
        let call = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        let mut reply = Self::router(self.attached).call(call).await?;
        if let Some(r) = &self.recovery {
            self.maybe_checkpoint();
            if let Some(error) = r.error()
                && let rmcp::model::CallToolResponse::Complete(result) = &mut reply
            {
                result.content.push(ContentBlock::text(format!(
                    "Crash recovery stopped: {error}. Save the current canvas with save_file."
                )));
            }
        }
        Ok(reply)
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("sumi", env!("CARGO_PKG_VERSION")).with_title("sumi painting"),
            )
            .with_instructions(if self.recovery.is_some() {
                format!("{INSTRUCTIONS}\n{}", instructions::RECOVERY)
            } else {
                INSTRUCTIONS.to_owned()
            })
    }
}

/// Convenience for tests and embedding: a stroke from (x, y) pairs at full pressure.
pub fn points(xy: &[(f32, f32)]) -> Vec<StrokePoint> {
    xy.iter()
        .map(|&(x, y)| StrokePoint {
            x,
            y,
            pressure: 1.0,
            tip_angle: None,
        })
        .collect()
}
