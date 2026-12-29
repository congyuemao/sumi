//! The worker owns the real editor. The UI only reads coalesced document
//! snapshots until ownership returns, and journals every completed command.

use super::*;
use crate::i18n::{tr, trf};
use rmcp::{
    ServerHandler,
    model::{CallToolResponse, ContentBlock},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use sumi_core::command::{Author, Execution, Progress, RecordedEdit};
use sumi_mcp::{
    attach::{self, Host, Request},
    window::{Needs, WindowChanges, WindowState},
};

pub(super) enum LastAction {
    Paused,
    Resumed,
    Waiting,
    Disabled,
    Succeeded(String),
    Failed(String),
}

impl LastAction {
    fn text(&self) -> String {
        match self {
            Self::Paused => tr("已暂停，等待当前步骤完成").into(),
            Self::Resumed => tr("已继续").into(),
            Self::Waiting => tr("等待连接").into(),
            Self::Disabled => tr("已关闭").into(),
            Self::Succeeded(name) => trf("上次操作：{name}", &[("name", name)]),
            Self::Failed(name) => trf("操作失败：{name}", &[("name", name)]),
        }
    }
}

pub(super) struct Completed {
    request: Request,
    batches: Vec<u64>,
    result: attach::Reply,
    editor: Editor,
    displaced: Option<Editor>,
    window: WindowChanges,
    swatch_page: usize,
    edits: Vec<RecordedEdit>,
}

#[derive(Default)]
struct Live {
    snapshot: Option<Document>,
    progress: Progress,
    edits: Vec<RecordedEdit>,
    /// Agent batches this call made, credited to its client on completion.
    batches: Vec<u64>,
}

impl Live {
    fn record(&mut self, edits: impl IntoIterator<Item = RecordedEdit>) {
        for edit in edits {
            if let RecordedEdit::Apply {
                author: Author::Agent,
                batch,
                ..
            } = &edit
                && self.batches.last() != Some(batch)
            {
                self.batches.push(*batch);
            }
            self.edits.push(edit);
        }
    }
}

pub(super) struct Job {
    receive: mpsc::Receiver<Completed>,
    cancel: Arc<AtomicBool>,
    live: Arc<Mutex<Live>>,
}

type ClientBatches = std::collections::HashMap<u64, std::collections::HashSet<(u64, u64)>>;

/// The AI connection as the window sees it: the pipe it listens on, the
/// call running now, and what the status bar says about them. `paused`
/// and `last` change together with `job` and `host` (see `stop_mcp`,
/// `set_mcp_enabled`, `complete_mcp`).
#[derive(Default)]
pub(crate) struct McpState {
    /// Listening for clients (the AI connection is on).
    pub(super) host: Option<Host>,
    /// The call running now, with the document lent to it.
    pub(super) job: Option<Job>,
    /// History batches each connected AI client made, as (editor instance, batch).
    pub(super) clients: ClientBatches,
    /// What the status bar reports when no call is running.
    pub(super) last: Option<LastAction>,
    /// The user clicked Stop; calls are refused until Continue.
    pub(crate) paused: bool,
    /// Live views shown while calls ran (the self-test counts them).
    pub(crate) snapshots: usize,
}

pub(super) fn forget_mcp_batches(clients: &mut ClientBatches, instance: u64) {
    for batches in clients.values_mut() {
        let previous = batches.len();
        batches.retain(|&(editor, _)| editor != instance);
        if batches.len() < previous {
            batches.shrink_to_fit();
        }
    }
}

fn connected_owner(client: u64, live: &[u64]) -> Option<u64> {
    live.contains(&client).then_some(client)
}

fn credit_batches(
    clients: &mut ClientBatches,
    owner: Option<u64>,
    instance: u64,
    batches: Vec<u64>,
) {
    if let Some(client) = owner {
        clients
            .entry(client)
            .or_default()
            .extend(batches.into_iter().map(|batch| (instance, batch)));
    }
}

impl App {
    pub(crate) fn mcp_namespace(&self) -> Option<String> {
        std::env::var_os("SUMI_SELFTEST").map(|_| format!("selftest-{}", std::process::id()))
    }

    pub(crate) fn mcp_clients_connected(&self) -> usize {
        self.mcp.host.as_ref().map_or(0, |h| h.clients().len())
    }

    pub(crate) fn mcp_running(&self) -> bool {
        self.mcp.job.is_some()
    }
    #[cfg(windows)]
    pub(crate) fn mcp_input_idle(&self) -> bool {
        self.doc.drag.stroke().is_none() && self.doc.canvas_gesture.is_none()
    }
    pub(crate) fn mcp_progress(&self) -> Progress {
        self.mcp
            .job
            .as_ref()
            .map(|j| j.live.lock().unwrap_or_else(|e| e.into_inner()).progress)
            .unwrap_or_default()
    }
    pub(crate) fn stop_mcp(&mut self) {
        if let Some(job) = &self.mcp.job {
            job.cancel.store(true, Ordering::Release);
            self.mcp.paused = true;
            self.mcp.last = Some(LastAction::Paused);
        }
    }
    pub(crate) fn resume_mcp(&mut self) {
        if !self.mcp_running() {
            self.mcp.paused = false;
            self.mcp.last = Some(LastAction::Resumed);
        }
    }

    pub(crate) fn set_mcp_enabled(&mut self, enabled: bool, ctx: &egui::Context) {
        self.stop_mcp();
        self.mcp.host = None;
        self.ui_cfg.mcp_enabled = false;
        if enabled && cfg!(not(windows)) {
            self.status = trf(
                "⚠ 无法允许 AI 连接：{error}",
                &[("error", &tr("Linux 试用版暂不支持 AI 连接窗口"))],
            );
        } else if enabled {
            let wake = ctx.clone();
            match Host::start(self.mcp_namespace().as_deref(), move || {
                wake.request_repaint()
            }) {
                Ok(host) => {
                    self.mcp.host = Some(host);
                    self.ui_cfg.mcp_enabled = true;
                    if !self.mcp_running() {
                        self.mcp.paused = false;
                    }
                    self.mcp.last = Some(LastAction::Waiting);
                }
                Err(e) => {
                    self.status = trf(
                        "⚠ 无法允许 AI 连接：{error}",
                        &[("error", &crate::i18n::error_text(&e))],
                    );
                }
            }
        } else {
            self.mcp.last = Some(LastAction::Disabled);
            if !self.mcp_running() {
                self.mcp.paused = false;
            }
        }
    }

    pub(crate) fn mcp_status(&self) -> String {
        if self.mcp_running() {
            let p = self.mcp_progress();
            return trf(
                "AI 正在作画：第 {step}/{total} 步",
                &[("step", &p.completed), ("total", &p.total)],
            );
        }
        if self.mcp.paused && self.mcp.host.is_some() {
            return tr("AI 已暂停，可编辑画布").into();
        }
        if let Some(error) = self.mcp.host.as_ref().and_then(Host::problem) {
            return trf("⚠ 无法允许 AI 连接：{error}", &[("error", &error)]);
        }
        let clients = self.mcp_clients_connected();
        let state: String = if clients > 1 {
            trf("{count} 个 AI 已连接", &[("count", &clients)])
        } else if clients == 1 {
            tr("AI 已连接").into()
        } else if self.mcp.host.is_some() {
            tr("AI 等待连接").into()
        } else {
            tr("AI 未连接").into()
        };
        let last = self
            .mcp
            .last
            .as_ref()
            .map(LastAction::text)
            .unwrap_or_default();
        format!("{state} · {last}")
    }

    /// Journal what the running call did.
    fn journal_mcp(&mut self, edits: Vec<RecordedEdit>) {
        for edit in edits {
            self.journal(edit.into());
        }
    }

    /// Each frame: take the running call's progress, follow connected
    /// clients, and start the next call when the window can give the
    /// editor away.
    pub(super) fn poll_mcp(&mut self, ctx: &egui::Context) {
        self.drain_mcp_job();
        self.sync_mcp_clients();
        // Calls from several clients wait their turn instead of failing.
        if self.mcp_running() {
            return;
        }
        let Some(request) = self
            .mcp
            .host
            .as_mut()
            .and_then(|h| h.requests.try_recv().ok())
        else {
            return;
        };
        ctx.request_repaint();
        if request.reply.is_closed() || request.context.ct.is_cancelled() {
            return;
        }
        let needs = sumi_mcp::window::needs(request.params.name.as_ref());
        if let Err(error) = self.mcp_admission(needs) {
            let _ = request.reply.send(attach::error(error));
            return;
        }
        self.cancel_shortcut_holds();
        self.finish_text(true);
        let (editor, cancel, live) = self.lend_editor(ctx);
        let instance = editor.instance();
        self.doc.mcp_tools.attach_editor(editor);
        let mut tools = self.doc.mcp_tools.clone();
        let (window, swatch_page) = self.window_state(&request, needs, instance);
        tools.attach_window(
            window,
            needs
                .scratch_pad
                .then(|| self.scratch_pad.document().clone()),
        );
        self.spawn_mcp_job(ctx, tools, request, swatch_page, cancel, live);
    }

    /// Show the running call's latest document and journal its finished
    /// commands; take the editor back when the call is done.
    fn drain_mcp_job(&mut self) {
        let Some(job) = &self.mcp.job else {
            return;
        };
        let (snapshot, edits) = {
            let mut live = job.live.lock().unwrap_or_else(|e| e.into_inner());
            (live.snapshot.take(), std::mem::take(&mut live.edits))
        };
        if let Some(doc) = snapshot {
            let successors =
                super::doc_edit::successors(self.doc.editor.document(), self.doc.active_layer);
            self.show_ai_document(Editor::new(doc));
            self.doc.fix_active_layer(&successors);
            self.mcp.snapshots += 1;
        }
        self.journal_mcp(edits);
        match self.mcp.job.as_ref().map(|j| j.receive.try_recv()) {
            Some(Ok(done)) => {
                self.mcp.job = None;
                self.complete_mcp(done);
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.mcp.job = None;
                self.mcp_worker_lost();
            }
            _ => {}
        }
    }

    /// The worker ended without handing the editor back. The canvas keeps
    /// the last picture it showed, without undo history; the history up to
    /// here stays in the recovery records, and a new recording starts from
    /// the canvas so the two cannot disagree.
    fn mcp_worker_lost(&mut self) {
        // The editor on the canvas is a display copy: its state numbers
        // start at 0 again and can match the saved one by chance. Whatever
        // it shows exists nowhere else now, so closing has to ask.
        self.doc.saved_state = super::docs::NEVER_SAVED;
        self.start_session(None);
        self.status =
            tr("⚠ AI 调用意外中断，撤销历史无法带回。此前的记录可从“文件 → 恢复文件”找回。").into();
        eprintln!("{}", self.status);
    }

    /// A disconnected client's steps and reference window become free.
    fn sync_mcp_clients(&mut self) {
        let live = self
            .mcp
            .host
            .as_ref()
            .map(Host::clients)
            .unwrap_or_default();
        if self.mcp.clients.len() != live.len()
            || !live.iter().all(|c| self.mcp.clients.contains_key(c))
        {
            self.mcp.clients.retain(|c, _| live.contains(c));
            for c in &live {
                self.mcp.clients.entry(*c).or_default();
            }
            self.orphan_ai_references(&live);
        }
    }

    /// Whether a call may start now; the error goes back to the client.
    fn mcp_admission(&self, needs: Needs) -> Result<(), String> {
        if self.mcp.paused {
            return Err("the user paused the AI; wait for the user's instructions and for them to click Continue (继续)".into()); // i18n: keep
        }
        // Text being typed: taking the document would end the session, and
        // the next letters would run as shortcuts on the picture.
        if self.busy()
            || self.text_edit.is_some()
            || self.scratch_pad.input_active()
            || self.modal_open()
            || self.unsaved.is_some()
            || self.doc.transform.is_some()
            || self.doc.grad.is_some()
        {
            return Err("the user is drawing, another call is running, or a dialog/preview is open; retry after it finishes".into());
        }
        if needs.scratch_pad
            && let Some(error) = &self.scratch_pad.load_error
        {
            return Err(error.clone());
        }
        Ok(())
    }

    /// Hand the real editor to the worker, keeping a read-only copy for
    /// the canvas. The worker reports progress and coalesced snapshots
    /// through the returned `Live`.
    fn lend_editor(&mut self, ctx: &egui::Context) -> (Editor, Arc<AtomicBool>, Arc<Mutex<Live>>) {
        let snapshot = Editor::new(self.doc.editor.document().clone());
        self.flush_shown_changes();
        let mut editor = std::mem::replace(&mut self.doc.editor, snapshot);
        self.forget_shown_state();
        editor.start_recording();
        let cancel = Arc::new(AtomicBool::new(false));
        let live = Arc::new(Mutex::new(Live {
            progress: Progress {
                completed: 0,
                total: 1,
            },
            ..Default::default()
        }));
        let shared = live.clone();
        let wake = ctx.clone();
        let mut last = None::<Instant>;
        editor.set_execution(Some(Execution::new(
            cancel.clone(),
            move |doc, progress, edits| {
                let mut live = shared.lock().unwrap_or_else(|e| e.into_inner());
                live.progress = progress;
                live.record(edits);
                // One latest snapshot, never a queue of obsolete frames.
                if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(34)) {
                    live.snapshot = Some(doc.clone());
                    last = Some(Instant::now());
                    wake.request_repaint();
                }
            },
        )));
        (editor, cancel, live)
    }

    /// The window's state for one call, and the swatch page it saw.
    fn window_state(
        &mut self,
        request: &Request,
        needs: Needs,
        instance: u64,
    ) -> (WindowState, usize) {
        self.ui_cfg.ensure_swatch_sets();
        let swatch_page = self.ui_cfg.active_swatch_set;
        let set = &self.ui_cfg.swatch_sets[swatch_page];
        let selected_reference = needs
            .reference_pixels
            .then(|| {
                let id = request.params.arguments.as_ref()?.get("window")?.as_u64()?;
                let image = self.reference_images.iter().find(|r| r.id() == id)?;
                Some((id, image.shared_pixels()))
            })
            .flatten();
        let window = WindowState {
            foreground: self.color,
            background: self.bg_color,
            tools: if needs.tools {
                let mut tools = self.window_tools();
                // The fixed tools have localized panel labels, but MCP clients
                // receive their original names, identified by the stable kind.
                for tool in tools.iter_mut().filter(|t| t.panel == "fixed") {
                    let kind = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(
                        &tool.kind,
                    );
                    if let Ok(canvas) = <CanvasTool as serde::Deserialize>::deserialize(kind) {
                        tool.name = canvas.name_key().into();
                    }
                }
                tools
            } else {
                Vec::new()
            },
            swatches: (0..set.slot_count())
                .map(|i| set.cells.get(i).copied().flatten().map(Color))
                .collect(),
            references: self
                .reference_images
                .iter()
                .enumerate()
                .map(|(i, r)| r.info(i))
                .collect(),
            scratch_size: self.scratch_pad.size(),
            selected_reference,
            reference_budget: self.ai_reference_budget(request.client),
            foreign_batches: self
                .mcp
                .clients
                .iter()
                .filter(|(c, _)| **c != request.client)
                .flat_map(|(_, b)| b.iter())
                .filter(|(i, _)| *i == instance)
                .map(|(_, b)| *b)
                .collect(),
        };
        (window, swatch_page)
    }

    /// Run the call on its own thread; the result comes back through
    /// `mcp.job` with the editor.
    fn spawn_mcp_job(
        &mut self,
        ctx: &egui::Context,
        tools: sumi_mcp::SumiServer,
        request: Request,
        swatch_page: usize,
        cancel: Arc<AtomicBool>,
        live: Arc<Mutex<Live>>,
    ) {
        let (send, receive) = mpsc::channel();
        self.mcp.job = Some(Job {
            receive,
            cancel: cancel.clone(),
            live: live.clone(),
        });
        let wake = ctx.clone();
        let name = request.params.name.to_string();
        // `thread::spawn` would panic here, on the window's own thread.
        let started = std::thread::Builder::new().name("mcp call".into()).spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("MCP worker runtime");
                rt.block_on(tools.call_tool(request.params.clone(), request.context.clone()))
            }))
            .unwrap_or_else(|_| attach::error("MCP worker failed; completed commands were kept"));
            let mut editor = tools.take_editor();
            editor.set_execution(None);
            editor.set_author(Author::User);
            editor.invalidate();
            let mut result = result;
            let mut state = live.lock().unwrap_or_else(|e| e.into_inner());
            state.record(editor.take_recording());
            if cancel.load(Ordering::Acquire) {
                let p = state.progress;
                let message = format!(
                    "stopped by the user after {} of {} commands; completed commands were kept. The user paused the AI. Wait for the user's instructions.",
                    p.completed, p.total
                );
                if let Ok(CallToolResponse::Complete(r)) = &mut result {
                    r.content.push(ContentBlock::text(message));
                } else {
                    result = attach::error(message);
                }
            }
            // Carry pending journal entries with the editor so completion cannot
            // race the UI's last snapshot/recording drain.
            let edits = std::mem::take(&mut state.edits);
            let batches = std::mem::take(&mut state.batches);
            drop(state);
            let _ = send.send(Completed {
                request,
                batches,
                result,
                editor,
                displaced: tools.take_displaced(),
                window: tools.take_window_changes(),
                swatch_page,
                edits,
            });
            wake.request_repaint();
        });
        if let Err(error) = started {
            // The closure is gone and its request answered as refused, but
            // `doc.mcp_tools` shares the lent editor: take it back, with its
            // undo history.
            eprintln!("sumi: cannot start the AI call: {error}");
            self.mcp.job = None;
            let mut editor = self.doc.mcp_tools.take_editor();
            editor.set_execution(None);
            editor.take_recording();
            editor.set_author(Author::User);
            self.show_ai_document(editor);
            self.mcp.last = Some(LastAction::Failed(name));
            ctx.request_repaint();
        }
    }

    /// Put `editor` on the canvas in place of the shown one, whose document
    /// it is a later state of (the running call's live view, or its result):
    /// only the tiles that changed are composited and uploaded again.
    fn show_ai_document(&mut self, editor: Editor) {
        self.flush_shown_changes();
        let damage = editor.document().display_damage(self.doc.editor.document());
        self.doc.editor = editor;
        match damage {
            Some(keys) => {
                self.forget_shown_state();
                let dirty = Dirty::Tiles(keys);
                self.doc.tiles.invalidate(&dirty);
                self.gpu_display.invalidate(&dirty);
            }
            None => {
                self.doc.editor.invalidate();
                self.gpu_display.reset_view();
            }
        }
    }

    /// Hand what the shown editor changed and the canvas has not taken yet
    /// to the canvas, before that editor is replaced.
    fn flush_shown_changes(&mut self) {
        let dirty = self
            .doc
            .tiles
            .invalidate_document(&mut self.doc.editor, &mut self.doc.stale_tiles);
        self.gpu_display.invalidate(&dirty);
    }

    /// The editor on the canvas was just replaced by one with the same or
    /// known-damaged pixels: keep the display, but work out the selection
    /// outline again and drop composites kept for the old state (a new
    /// editor's state numbers start again).
    fn forget_shown_state(&mut self) {
        self.doc.editor.invalidate();
        self.doc.editor.take_dirty();
        self.doc.tiles.end_stroke();
    }

    fn complete_mcp(&mut self, done: Completed) {
        let Completed {
            request,
            batches,
            mut result,
            window,
            swatch_page,
            mut editor,
            displaced,
            edits,
        } = done;
        let live = self
            .mcp
            .host
            .as_ref()
            .map(Host::clients)
            .unwrap_or_default();
        let owner = connected_owner(request.client, &live);
        self.journal_mcp(edits);
        if let Some(doc) = window.scratch {
            self.scratch_pad.commit_mcp(doc);
        }
        if let Some(color) = window.foreground {
            self.color = color;
            self.transparent_paint = false;
        }
        if let Some(color) = window.background {
            self.bg_color = color;
        }
        let set = &mut self.ui_cfg.swatch_sets[swatch_page];
        for cell in window.swatches {
            match cell.color {
                Some(c) => set.store(cell.index, c.0),
                None => set.clear(cell.index),
            }
        }
        if window.close_reference {
            self.close_ai_reference(request.client);
        }
        if let Some((path, reference)) = window.open_reference {
            self.orphan_ai_references(&live);
            match self.open_ai_reference(owner.unwrap_or(0), &path, reference.image.clone()) {
                Ok(()) => self.doc.mcp_tools.commit_reference(reference),
                Err(e) => result = attach::error(e),
            }
        }
        let name = request.params.name.as_ref();
        let success =
            matches!(&result, Ok(CallToolResponse::Complete(r)) if r.is_error != Some(true));
        let path = request
            .params
            .arguments
            .as_ref()
            .and_then(|a| a.get("path"))
            .and_then(|p| p.as_str())
            .map(std::path::PathBuf::from);
        editor.set_author(Author::User);
        if let Some(mut original) = displaced {
            original.set_execution(None);
            original.take_recording();
            original.set_author(Author::User);
            self.doc.editor = original;
            // The recording is told about the file as in `App::read_path`:
            // only a native file is the document's own.
            let opened = path.filter(|_| name == "open_file");
            let taken = (opened.as_ref()).is_some_and(|p| self.tab_for_path(p).is_some());
            let own = opened
                .clone()
                .filter(|p| !taken && !super::documents::exchange_format(p));
            self.install(editor, own, None);
            if let Some(path) = opened {
                self.doc.opened_by_client(path, taken);
            }
            self.doc.editor.invalidate();
            self.gpu_display.reset_view();
        } else {
            // The call may have deleted the layer the user was on. Its
            // neighbours are only known while the old picture is shown.
            let successors =
                super::doc_edit::successors(self.doc.editor.document(), self.doc.active_layer);
            self.show_ai_document(editor);
            self.doc.fix_active_layer(&successors);
            if name == "save_file"
                && success
                && let Some(path) = path
                && self.doc.saved_by_client(path.clone())
            {
                self.journal_saved(&path);
                self.claim_file(&path);
            }
        }
        credit_batches(
            &mut self.mcp.clients,
            owner,
            self.doc.editor.instance(),
            batches,
        );
        self.doc.fix_active_layer(&[]);
        self.doc.visibility.alone = None;
        if self.mcp.host.is_none() {
            self.mcp.paused = false;
        }
        self.mcp.last = Some(if success {
            LastAction::Succeeded(name.to_owned())
        } else {
            LastAction::Failed(name.to_owned())
        });
        let _ = request.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_an_editor_removes_only_its_batches_for_all_clients() {
        let mut clients =
            ClientBatches::from([(1, [(10, 1), (20, 1)].into()), (2, [(10, 2)].into())]);
        forget_mcp_batches(&mut clients, 10);
        assert_eq!(clients[&1], [(20, 1)].into());
        assert!(clients[&2].is_empty());
    }

    /// What `spawn_mcp_job` relies on when no thread can be made: the call's
    /// copy of the tools is dropped, the editor lent to it is not.
    #[test]
    fn a_call_that_never_ran_leaves_the_editor_with_its_history() {
        let mut editor = Editor::new(Document::new(4, 4, None).unwrap());
        editor
            .apply(Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            })
            .unwrap();
        let mut tools = sumi_mcp::SumiServer::default();
        tools.attach_editor(editor);
        drop(tools.clone());
        let mut back = tools.take_editor();
        assert_eq!(back.document().layers.len(), 2);
        assert!(back.undo().is_ok());
    }

    #[test]
    fn reference_owner_follows_connections_at_completion() {
        assert_eq!(connected_owner(1, &[1, 2]), Some(1));
        assert_eq!(connected_owner(1, &[2]).unwrap_or(0), 0);
    }

    #[test]
    fn first_batch_is_credited_even_before_client_sync() {
        let mut clients = ClientBatches::from([(2, Default::default())]);
        credit_batches(&mut clients, Some(1), 10, vec![3]);
        assert!(clients[&1].contains(&(10, 3)));
        credit_batches(&mut clients, None, 10, vec![4]);
        assert_eq!(clients[&1].len(), 1);
    }
}
