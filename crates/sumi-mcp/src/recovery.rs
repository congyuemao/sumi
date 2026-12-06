//! sumi's standalone disk journal. The window owns recording in attach mode.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use sumi_core::Editor;
use sumi_core::command::{Author, RecordedEdit};
use sumi_format::history::{self, Replay, Session, SessionInfo};

use crate::SumiServer;
use crate::response::{ToolResult, ok_json, tool_error};

#[derive(serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct RecoverArgs {
    /// An id from the list. Omit to inspect available sessions.
    session_id: Option<String>,
}

#[derive(Default)]
struct Journal {
    session: Option<Session>,
    error: Option<String>,
}

pub(crate) struct Recovery {
    root: PathBuf,
    journal: Mutex<Journal>,
    with_file: Duration,
    without_file: Duration,
}

impl Recovery {
    fn new(history_root: &Path) -> Self {
        let config = std::env::var_os("SUMI_SELFTEST")
            .map(|d| PathBuf::from(d).join("ui.json"))
            .or_else(|| std::env::var_os("SUMI_UI_CONFIG").map(PathBuf::from))
            .unwrap_or_else(|| {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir)
                    .join("sumi/ui.json")
            });
        let settings: Value = sumi_core::io::read_small_file(&config)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let days = |key: &str, default: u32| {
            let days = settings[key]
                .as_u64()
                .and_then(|d| u32::try_from(d).ok())
                .unwrap_or(default);
            history::retention(days)
        };
        Self {
            root: history_root.to_owned(),
            with_file: days("history_days", 30),
            without_file: days("unsaved_history_days", 7),
            journal: Mutex::new(Journal::default()),
        }
    }

    fn prune(&self) {
        history::prune_all(&self.root, self.with_file, self.without_file);
    }

    pub(crate) fn candidates(&self) -> Vec<SessionInfo> {
        history::crashed(&history::mcp_root(&self.root))
    }

    pub(crate) fn candidate_count(&self) -> usize {
        history::crashed_count(&history::mcp_root(&self.root))
    }

    pub(crate) fn start(
        self: &Arc<Self>,
        editor: &mut Editor,
        file: Option<&Path>,
    ) -> anyhow::Result<()> {
        let mut session = Session::start(&history::mcp_root(&self.root), editor.document(), file)?;
        // A client can kill the server immediately after the first reply.
        session.wait();
        anyhow::ensure!(
            session.dir().join("base.snap").is_file(),
            "could not write the recovery base snapshot"
        );
        Self::configure_spill(editor, &session);
        self.install(editor, session);
        Ok(())
    }

    fn configure_spill(editor: &mut Editor, session: &Session) {
        if let Ok(store) = session.spill_file() {
            editor.set_spill(Box::new(store), 1 << 30);
        }
    }

    fn install(self: &Arc<Self>, editor: &mut Editor, session: Session) {
        let mut journal = self.journal.lock().unwrap();
        if let Some(old) = journal.session.replace(session) {
            old.close();
        }
        journal.error = None;
        let shared = self.clone();
        editor.set_journal(move |edit| shared.record(edit));
    }

    fn record(&self, edit: RecordedEdit) {
        let mut journal = self.journal.lock().unwrap();
        if journal.error.is_none()
            && let Some(s) = &mut journal.session
            && let Err(e) = s.record(&edit.into())
        {
            journal.error = Some(e.to_string());
        }
    }

    pub(crate) fn saved(&self, path: &Path) {
        let mut journal = self.journal.lock().unwrap();
        if journal.error.is_none()
            && let Some(s) = &mut journal.session
            && let Err(e) = s.saved(path)
        {
            journal.error = Some(e.to_string());
        }
    }

    pub(crate) fn error(&self) -> Option<String> {
        self.journal.lock().unwrap().error.clone()
    }
}

impl SumiServer {
    /// Start the standalone journal under the selected history root.
    pub fn standalone(root: &Path) -> anyhow::Result<Self> {
        let mut server = Self::new();
        let r = Arc::new(Recovery::new(root));
        r.prune();
        r.start(&mut server.lock(), None)?;
        server.recovery = Some(r);
        Ok(server)
    }

    pub fn close_recovery(&self) {
        if let Some(r) = &self.recovery {
            let _ed = self.lock();
            if let Some(s) = r.journal.lock().unwrap().session.take() {
                s.close();
            }
            r.prune();
        }
    }

    /// The editor lock spans an entire tool, including all batch markers.
    pub fn maybe_checkpoint(&self) {
        if let Some(r) = &self.recovery
            && let Ok(ed) = self.editor.try_lock()
        {
            let mut journal = r.journal.lock().unwrap();
            if journal.error.is_none()
                && let Some(s) = &mut journal.session
                && s.checkpoint_due()
            {
                s.checkpoint(ed.document());
            }
        }
    }

    pub(crate) fn recover_impl(&self, args: RecoverArgs) -> ToolResult {
        let Some(r) = &self.recovery else {
            return tool_error("Disk recovery is available in standalone mode");
        };
        let candidates = r.candidates();
        if let Some(id) = args.session_id {
            // Select a discovered directory. Client strings never become paths.
            let Some(info) = candidates
                .iter()
                .find(|s| s.dir.file_name().is_some_and(|n| n == id.as_str()))
            else {
                return tool_error("Unknown or unavailable recovery session");
            };
            let mut current = self.lock();
            if info.damaged.is_some() {
                // Its journal is never continued (the lines after the damage
                // are the only copy): record what can be read anew.
                let recovered = history::replay(&info.dir, Replay::Full)
                    .map_err(anyhow::Error::from)
                    .and_then(|mut ed| r.start(&mut ed, info.file.as_deref()).map(|()| ed));
                return match recovered {
                    Ok(mut ed) => {
                        let _ = history::retire(&info.dir);
                        ed.set_author(Author::Agent);
                        *current = ed;
                        self.saw_canvas();
                        ok_json(Self::info_json(&current))
                    }
                    Err(e) => tool_error(e),
                };
            }
            let recovered = Session::resume_crashed(&info.dir).and_then(|session| {
                history::replay_with(session.dir(), Replay::Full, |ed| {
                    Recovery::configure_spill(ed, &session)
                })
                .map(|ed| (ed, session))
            });
            return match recovered {
                Ok((mut ed, session)) => {
                    ed.set_author(Author::Agent);
                    r.install(&mut ed, session);
                    *current = ed;
                    self.saw_canvas();
                    ok_json(Self::info_json(&current))
                }
                Err(e) => tool_error(e),
            };
        }

        let mut sessions = Vec::new();
        let mut thumbnails = Vec::new();
        for info in candidates {
            let mut item = json!({
                "session_id": info.dir.file_name().and_then(|n| n.to_str()),
                "created_ms": info.created, "updated_ms": info.updated,
                "file": info.file, "steps": info.entries,
            });
            // Only the steps before the damaged line come back.
            if let Some(line) = info.damaged {
                item["journal_damaged_at_line"] = json!(line);
            }
            // Replaying only the checkpoint suffix could miss an undo that
            // crossed it. Use the same state as an actual recovery.
            match history::replay(&info.dir, Replay::Full) {
                Ok(ed) => {
                    let doc = ed.document();
                    item["width"] = json!(doc.width);
                    item["height"] = json!(doc.height);
                    let layers = doc.walk();
                    item["layer_count"] = json!(layers.len());
                    item["layer_names"] = json!(
                        layers
                            .iter()
                            .take(8)
                            .map(|l| &l.props.name)
                            .collect::<Vec<_>>()
                    );
                    if let Ok((png, w, h)) = thumbnail(doc) {
                        item["thumbnail"] =
                            json!({"width": w, "height": h, "content_index": thumbnails.len()+1});
                        thumbnails.push(ContentBlock::image(STANDARD.encode(png), "image/png"));
                    }
                }
                Err(e) => item["error"] = json!(e.to_string()),
            }
            sessions.push(item);
        }
        let mut content = vec![ContentBlock::text(
            json!({"sessions": sessions}).to_string(),
        )];
        content.extend(thumbnails);
        Ok(CallToolResult::success(content))
    }
}

fn thumbnail(doc: &sumi_core::Document) -> sumi_core::Result<(Vec<u8>, u32, u32)> {
    sumi_core::io::preview_png(doc, 96)
}
