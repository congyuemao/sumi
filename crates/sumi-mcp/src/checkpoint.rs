//! Checkpoints: named states of the picture to come back to, plus automatic
//! ones every few minutes while the picture changes (like a word
//! processor's autosave). A checkpoint keeps a copy of the document (cheap:
//! tiles are shared) and where it was in the undo history; restoring walks
//! the history when it can, so the restore itself can be undone.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sumi_core::{Document, Editor};

use crate::SumiServer;
use crate::args::{CheckpointAction, CheckpointArgs};
use crate::response::{ToolResult, ok_json, tool_error};

/// Automatic checkpoints at most this often, and only after a change.
const AUTO_EVERY: Duration = Duration::from_secs(5 * 60);
/// Automatic checkpoints kept (the oldest go first).
const AUTO_KEEP: usize = 12;
/// Named checkpoints kept at most.
const NAMED_MAX: usize = 50;

struct Checkpoint {
    name: String,
    auto: bool,
    /// The editor and history state it was taken in.
    instance: u64,
    state: u64,
    doc: Document,
    at: Instant,
}

pub(crate) struct Checkpoints {
    list: Vec<Checkpoint>,
    last_auto: Instant,
    autos: u32,
}

impl Default for Checkpoints {
    fn default() -> Self {
        Checkpoints {
            list: Vec::new(),
            last_auto: Instant::now(),
            autos: 0,
        }
    }
}

fn take(ed: &Editor, name: String, auto: bool) -> Checkpoint {
    Checkpoint {
        name,
        auto,
        instance: ed.instance(),
        state: ed.state_id(),
        doc: ed.document().clone(),
        at: Instant::now(),
    }
}

impl Checkpoints {
    /// Take an automatic checkpoint if the last one is old enough and the
    /// picture changed since.
    pub(crate) fn maybe_auto(&mut self, ed: &Editor) {
        if self.last_auto.elapsed() < AUTO_EVERY {
            return;
        }
        let same = self
            .list
            .iter()
            .rev()
            .find(|c| c.auto)
            .is_some_and(|c| c.instance == ed.instance() && c.state == ed.state_id());
        self.last_auto = Instant::now();
        if same {
            return;
        }
        self.autos += 1;
        let cp = take(ed, format!("auto-{}", self.autos), true);
        self.list.push(cp);
        let autos = self.list.iter().filter(|c| c.auto).count();
        if autos > AUTO_KEEP
            && let Some(i) = self.list.iter().position(|c| c.auto)
        {
            self.list.remove(i);
        }
    }

    /// A name for a checkpoint saved without one. Saving replaces the
    /// checkpoint of the same name, which must only happen when the caller
    /// gave that name: after a deletion, counting alone gives one in use.
    fn unused_name(&self) -> String {
        (self.list.len() + 1..)
            .map(|n| format!("checkpoint-{n}"))
            .find(|name| self.list.iter().all(|c| c.name != *name))
            .unwrap_or_default()
    }

    fn describe(&self, ed: &Editor) -> Vec<Value> {
        self.list
            .iter()
            .map(|c| {
                let steps = (c.instance == ed.instance())
                    .then(|| ed.steps_to(c.state))
                    .flatten();
                json!({
                    "name": c.name,
                    "auto": c.auto,
                    "age_s": c.at.elapsed().as_secs(),
                    "size": [c.doc.width, c.doc.height],
                    "current": steps == Some(0),
                    // how a restore would go: through the history (undoable)
                    // or by replacing the document from the copy
                    "restore_by": if steps.is_some() { "history" } else { "copy" },
                })
            })
            .collect()
    }
}

impl SumiServer {
    pub(crate) fn checkpoint_impl(&self, a: CheckpointArgs) -> ToolResult {
        let mut ed = self.lock();
        let mut cps = self.checkpoints.lock().unwrap_or_else(|e| e.into_inner());
        match a.action {
            CheckpointAction::List => ok_json(json!({
                "checkpoints": cps.describe(&ed),
                "auto_every_s": AUTO_EVERY.as_secs(),
            })),
            CheckpointAction::Save => {
                let name = a
                    .name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| cps.unused_name());
                if name.starts_with("auto-") {
                    return tool_error(
                        "names starting with \"auto-\" are kept for automatic checkpoints",
                    );
                }
                cps.list.retain(|c| c.name != name);
                if cps.list.iter().filter(|c| !c.auto).count() >= NAMED_MAX {
                    return tool_error(format!(
                        "at most {NAMED_MAX} named checkpoints: delete some first"
                    ));
                }
                let cp = take(&ed, name.clone(), false);
                cps.list.push(cp);
                ok_json(json!({ "saved": name, "checkpoints": cps.list.len() }))
            }
            CheckpointAction::Delete => {
                let Some(name) = a.name else {
                    return tool_error("give the name to delete");
                };
                let before = cps.list.len();
                cps.list.retain(|c| c.name != name);
                if cps.list.len() == before {
                    return tool_error(format!("no checkpoint named {name:?}"));
                }
                ok_json(json!({ "deleted": name }))
            }
            CheckpointAction::Restore => {
                let Some(name) = a.name else {
                    return tool_error("give the name to restore (list shows them)");
                };
                let Some(cp) = cps.list.iter().find(|c| c.name == name) else {
                    return tool_error(format!("no checkpoint named {name:?}"));
                };
                ed.take_dirty();
                let steps = (cp.instance == ed.instance())
                    .then(|| ed.steps_to(cp.state))
                    .flatten();
                let body = match steps {
                    Some(n) => {
                        let mut history = Vec::new();
                        let mut stopped = None;
                        let guard = self.history_stop();
                        ed.set_total(n.unsigned_abs());
                        for _ in 0..n.unsigned_abs() {
                            if ed.cancelled() {
                                break;
                            }
                            match ed.move_history_guarded(
                                n >= 0,
                                sumi_core::command::HistoryScope::Step,
                                &guard,
                            ) {
                                Ok(steps) => history.extend(steps),
                                Err(e) => {
                                    stopped = Some(e.to_string());
                                    break;
                                }
                            }
                        }
                        json!({
                            "restored": if stopped.is_none() && !ed.cancelled() { Some(&name) } else { None },
                            "by": "history",
                            "steps": (if n < 0 { -1 } else { 1 }) * history.len() as isize,
                            "history": history,
                            "stopped": stopped,
                            "note": if n < 0 {
                                "undone; redo brings the later work back"
                            } else {
                                "redone"
                            },
                        })
                    }
                    None => {
                        if self.attached {
                            return tool_error(
                                "checkpoint is no longer reachable in history; cannot cross or replace user work in attach mode",
                            );
                        }
                        if let Err(e) = self.replace_document(&mut ed, cp.doc.clone(), None) {
                            return tool_error(e);
                        }
                        json!({
                            "restored": name,
                            "by": "copy",
                            "note": "the state was no longer in the undo history: the document was replaced by the checkpoint's copy and the undo history starts afresh",
                        })
                    }
                };
                drop(cps);
                self.reply(&mut ed, body, &a.look, None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::{Color, Command};

    fn change(ed: &mut Editor) {
        let layer = ed.document().layers[0].id;
        ed.apply(Command::Fill {
            layer,
            color: Color([ed.state_id() as u8, 0, 0]),
            opacity: 1.0,
            target: Default::default(),
        })
        .unwrap();
    }

    #[test]
    fn an_unnamed_checkpoint_never_takes_a_name_in_use() {
        let server = SumiServer::new();
        let call = |args: Value| {
            let args = serde_json::from_value(args).unwrap();
            let reply = server.checkpoint_impl(args).unwrap();
            let text = reply.content[0].as_text().unwrap().text.clone();
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let save = || call(json!({"action": "save"}));
        assert_eq!(save()["saved"], "checkpoint-1");
        assert_eq!(save()["saved"], "checkpoint-2");
        call(json!({"action": "delete", "name": "checkpoint-1"}));
        let third = save();
        assert_eq!(third["saved"], "checkpoint-3");
        assert_eq!(third["checkpoints"], 2);
        // Giving a name that is in use still replaces that one.
        let again = call(json!({"action": "save", "name": "checkpoint-3"}));
        assert_eq!(again["checkpoints"], 2);
    }

    #[test]
    fn autosaves_every_five_minutes_only_after_a_change() {
        let mut ed = Editor::new(Document::new(16, 16, Some(Color::WHITE)).unwrap());
        let mut cps = Checkpoints::default();
        cps.maybe_auto(&ed);
        assert!(cps.list.is_empty(), "not before five minutes");
        let long_ago = || Instant::now() - AUTO_EVERY - Duration::from_secs(1);
        change(&mut ed);
        cps.last_auto = long_ago();
        cps.maybe_auto(&ed);
        assert_eq!(cps.list.len(), 1);
        assert_eq!(cps.list[0].name, "auto-1");
        cps.last_auto = long_ago();
        cps.maybe_auto(&ed);
        assert_eq!(cps.list.len(), 1, "nothing changed since");
        for _ in 0..AUTO_KEEP + 3 {
            change(&mut ed);
            cps.last_auto = long_ago();
            cps.maybe_auto(&ed);
        }
        assert_eq!(cps.list.len(), AUTO_KEEP, "the oldest go");
        assert_eq!(cps.list.last().unwrap().state, ed.state_id());
    }
}
