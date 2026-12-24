use crate::{
    SumiServer, UndoArgs,
    response::{ToolResult, tool_error},
};
use serde_json::json;
use sumi_core::command::{Author, HistoryScope, HistoryStep};

impl SumiServer {
    /// Attached agents never cross user steps, nor steps another connected
    /// client made (a disconnected client's steps are free to take).
    pub(crate) fn history_stop(&self) -> impl Fn(&HistoryStep) -> Option<&'static str> + use<> {
        let attached = self.attached;
        let foreign = self
            .window
            .as_ref()
            .map(|w| w.foreign_batches.clone())
            .unwrap_or_default();
        move |step| {
            if !attached {
                None
            } else if step.author == Author::User {
                Some("stopped before a user history step")
            } else if foreign.contains(&step.batch) {
                Some("stopped before a history step another connected AI client made")
            } else {
                None
            }
        }
    }

    pub(crate) fn history_reply(&self, a: UndoArgs, redo: bool) -> ToolResult {
        let mut ed = self.lock();
        ed.take_dirty();
        let count = a.steps.unwrap_or(1).clamp(1, 200);
        let total = ed.history_commands(redo, a.scope, count as usize);
        ed.set_total(total);
        let mut labels = Vec::new();
        let mut history = Vec::new();
        let mut stop = None;
        let guard = self.history_stop();
        for _ in 0..count {
            if ed.cancelled() {
                break;
            }
            match ed.move_history_guarded(redo, a.scope, &guard) {
                Ok(steps) if !steps.is_empty() => {
                    labels.push(if a.scope == HistoryScope::Batch {
                        steps[0].batch_label
                    } else {
                        steps[0].label
                    });
                    history.extend(steps);
                    if let Some(e) = ed.take_history_error() {
                        stop = Some(format!("the rest of this step could not be read back: {e}"));
                        break;
                    }
                }
                Ok(_) => break,
                Err(e) => {
                    stop = Some(e.to_string());
                    break;
                }
            }
        }
        if labels.is_empty() && !ed.cancelled() {
            return tool_error(stop.unwrap_or_default());
        }
        let mut body = json!({
            "steps": labels.len(), "labels": labels, "history": history,
            "can_undo": ed.can_undo(), "can_redo": ed.can_redo(),
        });
        body[if redo { "redone" } else { "undone" }] = json!(labels.first());
        if let Some(s) = stop {
            body["stopped"] = json!(s);
        }
        self.reply(&mut ed, body, &a.look, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::WindowState;
    use sumi_core::{Color, Document, Editor, command::Command};

    fn window(foreign_batches: Vec<u64>) -> WindowState {
        WindowState {
            foreground: Color::BLACK,
            background: Color::WHITE,
            tools: vec![],
            swatches: vec![],
            references: vec![],
            scratch_size: [32, 32],
            selected_reference: None,
            reference_budget: 0,
            foreign_batches,
        }
    }

    fn undo(server: &SumiServer, steps: u32) -> serde_json::Value {
        let args = serde_json::from_value(json!({ "steps": steps })).unwrap();
        let result = server.history_reply(args, false).unwrap();
        let text = result.content[0].as_text().unwrap().text.clone();
        serde_json::from_str(&text).unwrap_or(json!({ "error": text }))
    }

    #[test]
    fn attached_undo_stops_before_another_connected_clients_batch() {
        let mut editor = Editor::new(Document::new(32, 32, None).unwrap());
        let add = || Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        };
        editor.apply(add()).unwrap();
        for batch in [7, 8] {
            editor
                .apply_tagged(add(), None, Author::Agent, batch)
                .unwrap();
        }
        let mut server = SumiServer::new();
        server.attach_editor(editor);
        server.attach_window(window(vec![7]), None);
        let reply = undo(&server, 3);
        assert_eq!(reply["steps"], 1, "{reply}");
        assert_eq!(reply["history"][0]["batch"], 8);
        assert!(
            reply["stopped"]
                .as_str()
                .unwrap()
                .contains("another connected AI client"),
            "{reply}"
        );
        // Once that client is gone, its step is free; the user's step never is.
        server.attach_window(window(vec![]), None);
        let reply = undo(&server, 3);
        assert_eq!(reply["steps"], 1, "{reply}");
        assert!(
            reply["stopped"].as_str().unwrap().contains("user"),
            "{reply}"
        );
    }
}
