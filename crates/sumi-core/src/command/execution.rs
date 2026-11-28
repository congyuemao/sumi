//! Call control is separate from history: cancellation only happens between
//! complete commands, and observers never borrow the worker's editor.

use super::RecordedEdit;
use crate::Document;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    #[default]
    User,
    Agent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryScope {
    #[default]
    Batch,
    Step,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct HistoryStep {
    pub label: &'static str,
    pub author: Author,
    pub batch: u64,
    pub batch_label: &'static str,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub completed: usize,
    pub total: usize,
}

type Observer = Box<dyn FnMut(&Document, Progress, Vec<RecordedEdit>) + Send>;

pub struct Execution {
    pub cancel: Arc<AtomicBool>,
    pub progress: Progress,
    pub(super) observer: Observer,
    pub(super) display: Option<Document>,
}

impl Execution {
    pub fn new(
        cancel: Arc<AtomicBool>,
        observer: impl FnMut(&Document, Progress, Vec<RecordedEdit>) + Send + 'static,
    ) -> Self {
        Self {
            cancel,
            progress: Progress {
                completed: 0,
                total: 1,
            },
            observer: Box::new(observer),
            display: None,
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// A trial reports progress but must never publish speculative pixels.
    pub fn display_document(&mut self, doc: Document) {
        self.display = Some(doc);
    }
}
