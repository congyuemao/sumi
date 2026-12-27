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
pub mod intake;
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
    /// Held by the call that is running, waited for in order of arrival.
    turn: Arc<tokio::sync::Mutex<()>>,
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
        editor.strict_locks = true;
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
            turn: Default::default(),
            user_presets: Arc::new(Mutex::new(presets::UserPresets::default())),
        }
    }

    /// Transfer ownership for a call; the UI displays only document snapshots.
    pub fn attach_editor(&mut self, mut editor: Editor) {
        self.attached = true;
        editor.set_author(sumi_core::command::Author::Agent);
        editor.strict_locks = true;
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
        next.strict_locks = true;
        if let Some(r) = &self.recovery {
            r.start(&mut next, file)?;
        }
        let old = std::mem::replace(ed, next);
        // the strokes nobody looked at were on the other picture
        self.saw_canvas();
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
                    "hint: {unseen} strokes since you last looked. Call get_canvas (region = the part you just drew) \
                     or pass preview \"auto\", and check proportions, angles and placement against your plan before \
                     drawing more; undo what is off."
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
    /// Routes contain descriptors and functions, never the current
    /// editor. Keep one per mode across worker threads: rmcp's schema
    /// cache is thread-local and a window call starts on a fresh worker.
    fn router(attached: bool) -> &'static rmcp::handler::server::router::tool::ToolRouter<Self> {
        use rmcp::handler::server::router::tool::ToolRouter;
        use std::sync::OnceLock;
        static STANDALONE: OnceLock<ToolRouter<SumiServer>> = OnceLock::new();
        static ATTACHED: OnceLock<ToolRouter<SumiServer>> = OnceLock::new();
        if attached {
            ATTACHED.get_or_init(|| Self::tool_router() + Self::window_router())
        } else {
            STANDALONE.get_or_init(Self::tool_router)
        }
    }
}

#[test]
fn shared_routers_match_fresh_descriptors_across_workers() {
    for attached in [false, true] {
        let fresh = if attached {
            SumiServer::tool_router() + SumiServer::window_router()
        } else {
            SumiServer::tool_router()
        };
        let cached = SumiServer::router(attached);
        assert_eq!(
            serde_json::to_value(fresh.list_all()).unwrap(),
            serde_json::to_value(cached.list_all()).unwrap()
        );
        let other = std::thread::spawn(move || SumiServer::router(attached))
            .join()
            .unwrap();
        assert!(std::ptr::eq(cached, other));
    }
}

impl SumiServer {
    /// Let the running call stop between commands once its client cancelled
    /// it or left. The window gives its editor an [`Execution`] of its own
    /// (the user's Stop button); this adds to it.
    ///
    /// [`Execution`]: sumi_core::command::Execution
    fn stop_with(&self, context: &rmcp::service::RequestContext<rmcp::RoleServer>) {
        let mut ed = self.lock();
        let mut execution = ed.take_execution().unwrap_or_else(|| {
            sumi_core::command::Execution::new(Default::default(), |_, _, _| {})
        });
        let ct = context.ct.clone();
        execution.cancel_when(move || ct.is_cancelled());
        ed.set_execution(Some(execution));
    }

    /// Run one tool call to its end on the current thread.
    async fn dispatch(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> attach::Reply {
        #[cfg(test)]
        if request.name == panic_tests::BROKEN {
            let mut ed = self.lock();
            ed.begin_history_batch();
            panic!("injected");
        }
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
}

#[tool_handler(router = Self::router(self.attached))]
impl ServerHandler for SumiServer {
    /// Tools are plain synchronous code and can take seconds, while rmcp
    /// starts a task for every request as it arrives. Three things follow:
    ///
    /// - Calls take turns in the order they arrive, so "add a layer" and
    ///   "draw on it" may be sent together. The turn is a tokio mutex: it is
    ///   fair, and this task asks for it the first time it is polled. The
    ///   order of those first polls is the order of arrival only on a
    ///   single-threaded runtime, which is why `main` uses one.
    /// - The tool runs on another thread. The runtime stays free to read a
    ///   cancellation, answer a ping or notice that the client has left.
    /// - A panic is caught and answered. rmcp would drop the task, and the
    ///   client would wait for a reply that never comes.
    ///
    /// In a window none of this applies: its worker thread runs one call at
    /// a time from a queue and catches panics itself.
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        if request.name == intake::TOO_LONG {
            return attach::error(intake::MESSAGE);
        }
        if self.attached {
            self.stop_with(&context);
            return self.dispatch(request, context).await;
        }
        let ct = context.ct.clone();
        let turn = tokio::select! {
            biased;
            () = ct.cancelled() => return attach::error("cancelled before it started"),
            turn = self.turn.clone().lock_owned() => turn,
        };
        let server = self.clone();
        let runtime = tokio::runtime::Handle::current();
        let call = tokio::task::spawn_blocking(move || {
            // Released only when the tool has ended, even if the task that
            // waits for it is gone.
            let _turn = turn;
            server.stop_with(&context);
            let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                runtime.block_on(server.dispatch(request, context))
            }));
            let mut ed = server.lock();
            match reply {
                Ok(reply) => {
                    ed.set_execution(None);
                    reply
                }
                Err(_) => {
                    ed.recover_from_panic();
                    attach::error(
                        "sumi failed inside this call (a bug in sumi; its log folder has the details). \
                         Commands completed before it were kept. Look at the canvas before going on.",
                    )
                }
            }
        });
        call.await
            .unwrap_or_else(|e| attach::error(format!("the call did not finish: {e}")))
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

#[cfg(test)]
mod panic_tests {
    use super::*;
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::service::{RoleClient, RunningService};

    /// A tool that panics while it holds the editor inside a batch.
    pub(super) const BROKEN: &str = "panic-for-a-test";

    async fn call(client: &RunningService<RoleClient, ()>, name: &'static str) -> (bool, String) {
        let answer = client.call_tool(CallToolRequestParams::new(name));
        let r = tokio::time::timeout(std::time::Duration::from_secs(20), answer)
            .await
            .expect("answered")
            .unwrap();
        let text = r.content[0].as_text().unwrap().text.clone();
        (r.is_error == Some(true), text)
    }

    /// UC-01: a panic is answered, and neither it nor one that hits the
    /// recovery journal keeps the server from working on.
    #[tokio::test]
    async fn a_panicking_tool_is_answered_and_the_server_goes_on() {
        let root = std::env::temp_dir().join(format!("sumi-mcp-panic-{}", std::process::id()));
        let server = SumiServer::standalone(&root).unwrap();
        let served = server.clone();
        let (server_io, client_io) = tokio::io::duplex(1 << 20);
        tokio::spawn(async move {
            let running = served.serve(server_io).await.unwrap();
            let _ = running.waiting().await;
        });
        let client = ().serve(client_io).await.unwrap();
        let (error, text) = call(&client, BROKEN).await;
        assert!(error && text.contains("bug in sumi"), "{text}");
        assert!(!call(&client, "add_layer").await.0);
        let first = server.lock().undo_step().unwrap().batch;
        assert!(!call(&client, "add_layer").await.0);
        assert_ne!(server.lock().undo_step().unwrap().batch, first);

        let recovery = server.recovery.clone().unwrap();
        std::thread::spawn(move || recovery.poison_for_test())
            .join()
            .unwrap_err();
        let (error, text) = call(&client, "document_info").await;
        assert!(!error, "{text}");
        assert!(!call(&client, "add_layer").await.0);
        server.close_recovery();
        client.cancel().await.unwrap();
        drop(server);
        let _ = std::fs::remove_dir_all(root);
    }
}
