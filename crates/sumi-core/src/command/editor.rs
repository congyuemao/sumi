//! Editor history, undo/redo, dirty tracking, and spill budgeting.

use super::{Author, Execution, HistoryScope, HistoryStep};
use super::{Command, Outcome, Revert, SpillStore, damage, spill};
use crate::document::Document;
use crate::error::{Error, Result};
use crate::tile::TileKey;
use std::collections::HashSet;

pub(super) struct HistoryEntry {
    label: &'static str,
    /// Identifies the document state this entry leads to (see
    /// [`Editor::state_id`]).
    id: u64,
    pub(super) revert: Revert,
    /// Consecutive changes with the same key collapse into one undo step.
    merge_key: Option<u64>,
    /// Estimated resident size before this record moves to disk.
    weight: usize,
    step: HistoryStep,
}

/// Which part of the picture changed since it was last asked for.
///
/// This is about pixels only; whether the selection changed (for the
/// "marching ants") is reported by [`Editor::take_selection_dirty`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Dirty {
    #[default]
    Nothing,
    Tiles(HashSet<TileKey>),
    /// Layer order, visibility, opacity, canvas size… — everything must be
    /// redrawn.
    All,
}

impl Dirty {
    fn add_tiles(&mut self, keys: impl Iterator<Item = TileKey>) {
        match self {
            Dirty::All => {}
            Dirty::Tiles(set) => set.extend(keys),
            Dirty::Nothing => *self = Dirty::Tiles(keys.collect()),
        }
    }
}

/// What [`Editor::apply_group`] did.
#[derive(Debug)]
pub struct GroupResult {
    /// Outcomes of the commands that were applied and kept (empty after a
    /// rollback).
    pub outcomes: Vec<Outcome>,
    /// Whether each retained stroke changed any on-canvas layer pixels.
    pub painted: Vec<bool>,
    /// The failing command's index and error, if one failed.
    pub failed: Option<(usize, Error)>,
    /// The commands before the failing one were undone again.
    pub rolled_back: bool,
    /// Undoing one of them again failed: the commands still in `outcomes`
    /// stay applied. `failed` keeps the error that started the rollback.
    pub rollback_error: Option<Error>,
    pub cancelled: bool,
    pub timings: Vec<std::time::Duration>,
}

/// Accepted edits for the recovery journal.
#[derive(Clone)]
pub enum RecordedEdit {
    Apply {
        cmd: Box<Command>,
        merge: Option<u64>,
        author: Author,
        batch: u64,
    },
    Undo,
    Redo,
    ClearRedo,
    /// A rolled-back batch gave back the redo history it had set aside.
    RestoreRedo,
    BeginBatch,
    EndBatch,
}

/// The tiles a layer holds itself.
fn layer_tiles(doc: &Document, layer: crate::layer::LayerId) -> Vec<TileKey> {
    (doc.layer(layer)).map_or_else(|_| Vec::new(), |l| l.tiles.keys().copied().collect())
}

/// How many bytes of undo records may wait for the disk before editing
/// waits for them: a quarter of the budget, at least 64 MiB.
fn spill_backlog(budget: usize) -> usize {
    (budget / 4).max(64 << 20)
}

/// A document plus its undo/redo history.
pub struct Editor {
    // Drop the writer before the stacks so shutdown drains live records.
    spill: Option<spill::Queue>,
    pub(super) doc: Document,
    pub(super) undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    dirty: Dirty,
    selection_dirty: bool,
    /// Oldest batches are dropped beyond this limit; a user stroke is one batch.
    pub history_limit: usize,
    /// Refuse what [`super::check_strict_locks`] refuses. Off for a new
    /// editor, so that replaying an older recording gives what it gave then;
    /// whoever hands the editor to a client that makes new edits turns it on.
    pub strict_locks: bool,
    last_id: u64,
    /// Where undo records go when the history holds more than
    /// `memory_budget` bytes.
    memory_budget: usize,
    spill_start_error: Option<String>,
    spill_warned: bool,
    /// See [`Self::take_history_error`].
    history_error: Option<String>,
    last_batch: u64,
    batch: Option<(u64, &'static str)>,
    in_group: bool,
    /// The redo history at the first change of the current history batch,
    /// so a rollback can give it back ([`Self::restore_redo`]).
    stashed_redo: Option<Vec<HistoryEntry>>,
    author: Author,
    execution: Option<Execution>,
    base_state: u64,
    /// Tells editors apart (see [`Editor::instance`]).
    instance: u64,
    recording: Option<Vec<RecordedEdit>>,
    journal: Option<Box<dyn FnMut(RecordedEdit) + Send + Sync>>,
}

/// Source of [`Editor::instance`] numbers.
static INSTANCES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Editor {
    pub fn new(mut doc: Document) -> Self {
        doc.sync_next_id();
        Editor {
            doc,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: Dirty::All,
            selection_dirty: true,
            history_limit: 200,
            strict_locks: false,
            last_id: 0,
            spill: None,
            memory_budget: usize::MAX,
            spill_start_error: None,
            spill_warned: false,
            history_error: None,
            last_batch: 0,
            batch: None,
            in_group: false,
            stashed_redo: None,
            author: Author::User,
            execution: None,
            base_state: 0,
            instance: INSTANCES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            recording: None,
            journal: None,
        }
    }

    /// Keep at most about `budget` bytes of undo history in memory; older
    /// steps go to `store` and are read back when undone (SAI 2's "move the
    /// history to local disk to save memory"). The newest step always stays
    /// in memory.
    pub fn set_spill(&mut self, store: Box<dyn SpillStore>, budget: usize) {
        // Drain the old writer first. Stored handles keep their own store;
        // failed writes still own their original and can use the new budget.
        drop(self.spill.take());
        for entry in self.undo.iter_mut().chain(&mut self.redo) {
            if let Revert::Spilled { record } = &entry.revert
                && let Some(value) = record.take_resident()
            {
                entry.revert = value;
            }
        }
        self.spill_start_error = None;
        self.spill_warned = false;
        self.spill = match spill::Queue::new(store) {
            Ok(queue) => Some(queue),
            Err(e) => {
                self.spill_start_error = Some(e.to_string());
                None
            }
        };
        self.memory_budget = budget;
        self.enforce_budget();
    }

    /// Set the step limit and immediately discard oldest undo/redo entries.
    pub fn set_history_limit(&mut self, limit: usize) {
        self.history_limit = limit.max(1);
        self.trim_history();
    }

    /// Bytes of undo history held in memory (estimate).
    pub fn history_memory(&self) -> usize {
        self.undo
            .iter()
            .chain(&self.redo)
            .filter(|e| !matches!(&e.revert, Revert::Spilled { record } if !record.is_resident()))
            .map(|e| e.weight)
            .sum()
    }

    /// Undo and redo steps assigned to the spill store, including pending writes.
    pub fn spilled_steps(&self) -> usize {
        self.undo
            .iter()
            .chain(&self.redo)
            .filter(|e| matches!(e.revert, Revert::Spilled { .. }))
            .count()
    }

    /// Why spilling stopped working, if it did (history then stays in
    /// memory).
    pub fn spill_error(&self) -> Option<&str> {
        self.spill_start_error
            .as_deref()
            .or_else(|| self.spill.as_ref()?.error.get().map(String::as_str))
    }

    /// Report a write failure once, retaining the diagnostic and every step.
    pub fn take_spill_warning(&mut self) -> Option<String> {
        if self.spill_warned {
            return None;
        }
        let warning = self.spill_error()?.to_owned();
        self.spill_warned = true;
        Some(warning)
    }

    pub fn spill_busy(&self) -> bool {
        self.spill.as_ref().is_some_and(spill::Queue::busy)
    }

    pub fn wait_for_spill(&self) {
        if let Some(queue) = &self.spill {
            queue.wait();
        }
    }

    /// Move the oldest undo (then redo) records out of memory while the
    /// history is over budget.
    fn enforce_budget(&mut self) {
        let Some(queue) = &self.spill else { return };
        if queue.error.get().is_some() {
            return;
        }
        let mut total: usize = self
            .undo
            .iter()
            .chain(&self.redo)
            .filter(|e| !matches!(e.revert, Revert::Spilled { .. }))
            .map(|e| e.weight)
            .sum();
        if total <= self.memory_budget {
            return;
        }
        let eligible = self.undo.len().saturating_sub(1);
        for entry in self.undo[..eligible].iter_mut().chain(&mut self.redo) {
            if total <= self.memory_budget {
                break;
            }
            if entry.weight == 0 || matches!(entry.revert, Revert::Spilled { .. }) {
                continue;
            }
            let value = std::mem::replace(&mut entry.revert, Revert::Group(Vec::new()));
            entry.revert = Revert::Spilled {
                record: queue.enqueue(value, entry.weight),
            };
            total -= entry.weight;
        }
        // Queued records stay in memory until written. When the disk falls
        // this far behind, wait for it rather than let memory keep growing.
        if queue.pending_bytes() > spill_backlog(self.memory_budget) {
            queue.wait();
        }
    }

    /// Load before popping, so a read error leaves the history intact.
    fn load_top(&mut self, undo: bool) -> Result<()> {
        let stack = if undo { &mut self.undo } else { &mut self.redo };
        if let Some(entry) = stack.last_mut()
            && let Revert::Spilled { record } = &entry.revert
        {
            entry.revert = record.load()?;
        }
        Ok(())
    }

    /// Identifies the current document state in the history: it changes
    /// with every edit and comes back with undo/redo to an earlier state.
    /// Remember it when saving; the document is unsaved while it differs.
    pub fn state_id(&self) -> u64 {
        self.undo.last().map_or(self.base_state, |e| e.id)
    }

    /// A number unique to this editor in the process: [`Self::state_id`]s
    /// of different editors (a new or opened document) must not be mixed.
    pub fn instance(&self) -> u64 {
        self.instance
    }

    pub fn start_recording(&mut self) {
        self.recording = Some(Vec::new());
    }

    pub fn take_recording(&mut self) -> Vec<RecordedEdit> {
        self.recording.take().unwrap_or_default()
    }

    /// Persist each edit, including batch markers, independently of progress reporting.
    pub fn set_journal(&mut self, write: impl FnMut(RecordedEdit) + Send + Sync + 'static) {
        self.journal = Some(Box::new(write));
    }

    fn record(&mut self, edit: RecordedEdit) {
        if let Some(write) = &mut self.journal {
            if let Some(log) = &mut self.recording {
                log.push(edit.clone());
            }
            write(edit);
        } else if let Some(log) = &mut self.recording {
            log.push(edit);
        }
    }

    /// How to get from the current state back or forward to the state
    /// `id` (a [`Self::state_id`] seen before) through the history:
    /// `Some(-n)` = undo n times, `Some(n)` = redo n times, `Some(0)` = here.
    /// `None` when that state is no longer in the history (dropped beyond
    /// the history limit, or replaced by a change after an undo).
    pub fn steps_to(&self, id: u64) -> Option<isize> {
        if self.state_id() == id {
            return Some(0);
        }
        // undoing k steps leads to the state of the entry below the top k
        let n = self.undo.len();
        for k in 1..=n {
            let after = if k == n {
                self.base_state
            } else {
                self.undo[n - 1 - k].id
            };
            // a state 0 below a trimmed history is not the empty start
            if after == id {
                return Some(-(k as isize));
            }
        }
        // redo k steps leads to the k-th entry from the top of `redo`
        let m = self.redo.len();
        for k in 1..=m {
            if self.redo[m - k].id == id {
                return Some(k as isize);
            }
        }
        None
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Label of the change `undo` would revert.
    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.last().map(|e| e.label)
    }

    /// Label of the change `redo` would re-apply.
    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(|e| e.label)
    }

    /// Which pixels changed since the previous call (a new editor reports
    /// `All`).
    pub fn take_dirty(&mut self) -> Dirty {
        std::mem::take(&mut self.dirty)
    }

    /// Whether the selection changed since the previous call (a new editor
    /// reports `true`). The GUI redraws the selection outline when it did.
    pub fn take_selection_dirty(&mut self) -> bool {
        std::mem::take(&mut self.selection_dirty)
    }

    fn note(&mut self, revert: &Revert) {
        match revert {
            Revert::Tiles { layer, tiles } => {
                let keys = self
                    .doc
                    .composite_damage(*layer, tiles.iter().map(|(k, _)| *k));
                self.dirty.add_tiles(keys.into_iter());
            }
            Revert::MaskTiles { tiles, .. } => {
                self.dirty.add_tiles(tiles.iter().map(|(k, _)| *k));
            }
            Revert::Selection { .. } => self.selection_dirty = true,
            // Rasterizing keeps the pixels and the look (paper and effects
            // apply to every kind of layer). Redrawn all the same, so that a
            // rule that tells the kinds apart later cannot leave old pixels.
            Revert::Linework { layer, linework }
                if (self.doc.layer(*layer))
                    .is_ok_and(|l| l.linework.is_some() != linework.is_some()) =>
            {
                self.dirty
                    .add_tiles(layer_tiles(&self.doc, *layer).into_iter());
            }
            Revert::Text { layer, text }
                if (self.doc.layer(*layer)).is_ok_and(|l| l.text.is_some() != text.is_some()) =>
            {
                self.dirty
                    .add_tiles(layer_tiles(&self.doc, *layer).into_iter());
            }
            // pixels only: the tiles that changed come in the same group
            Revert::Linework { .. } | Revert::Text { .. } | Revert::Grid { .. } => {}
            // Each layer added, removed or moved needs the document right after
            // it, but `self.doc` is already past the whole group.
            Revert::Group(parts) if parts.iter().any(damage::is_structural) => {
                self.dirty = Dirty::All;
                // Pasting merges "deselect" and "new layer" into such a
                // group: the outline has to follow as well.
                self.selection_dirty = true;
            }
            Revert::Group(parts) => parts.iter().for_each(|r| self.note(r)),
            Revert::Canvas { .. } => {
                self.dirty = Dirty::All;
                self.selection_dirty = true;
            }
            // Layer properties (opacity, visibility, blend mode,
            // paper, effect…) show only where the layer (or a layer in the
            // folder) has pixels: clipped layers show inside their base's
            // pixels, effects change the layer's own pixels. So a slider
            // drag redraws those tiles, not the whole canvas.
            Revert::Props { layer, props } => match self.doc.layer(*layer) {
                Ok(l) => {
                    // A clipping change can regroup either side of an empty
                    // layer, and switching a folder's pass-through binds or
                    // frees the clipping layers above it (`takes_clips`). All
                    // old and new group members are siblings.
                    let roots = if l.props.clipping != props.clipping
                        || l.props.pass_through != props.pass_through
                    {
                        self.doc
                            .location(*layer)
                            .and_then(|at| self.doc.siblings(at.parent))
                            .expect("layer found in document")
                    } else {
                        std::slice::from_ref(l)
                    };
                    let keys = roots.iter().flat_map(|l| l.walk()).flat_map(|x| {
                        x.tiles
                            .keys()
                            .chain(x.mask.iter().flat_map(|m| m.hide.tiles.keys()))
                            .copied()
                    });
                    self.dirty.add_tiles(keys);
                }
                Err(_) => self.dirty = Dirty::All,
            },
            other => match damage::layer_change(&self.doc, other) {
                Some(keys) => self.dirty.add_tiles(keys.into_iter()),
                None => self.dirty = Dirty::All,
            },
        }
    }

    /// Apply a command. On error the document is unchanged.
    pub fn apply(&mut self, cmd: Command) -> Result<Outcome> {
        self.apply_inner(cmd, None, None, None)
    }

    /// Also report whether a raster or pen stroke changed on-canvas pixels.
    pub fn apply_with_paint(&mut self, cmd: Command) -> Result<(Outcome, bool)> {
        let mut painted = false;
        let track = matches!(
            cmd,
            Command::Stroke {
                target: crate::Target::Pixels,
                ..
            } | Command::PenStroke { .. }
                | Command::PenPath { .. }
        );
        let outcome = self.apply_inner(cmd, None, None, track.then_some(&mut painted))?;
        Ok((outcome, painted))
    }

    /// Apply a command, folding it into the previous undo step when that
    /// step was made with the same `merge_key` and nothing was undone in
    /// between. Used for slider drags, so one drag is one undo step.
    pub fn apply_merging(&mut self, cmd: Command, merge_key: u64) -> Result<Outcome> {
        self.apply_inner(cmd, Some(merge_key), None, None)
    }

    /// Apply the original serializable command, reusing a preview only when
    /// its command, editor and document state still match.
    pub fn apply_prepared(
        &mut self,
        cmd: Command,
        preview: impl Into<super::Prepared>,
    ) -> Result<Outcome> {
        self.apply_inner(cmd, None, Some(preview.into()), None)
    }

    fn apply_inner(
        &mut self,
        cmd: Command,
        merge_key: Option<u64>,
        preview: Option<super::Prepared>,
        painted: Option<&mut bool>,
    ) -> Result<Outcome> {
        let recorded = (self.recording.is_some() || self.journal.is_some()).then(|| cmd.clone());
        let label = cmd.label();
        let merges = merge_key.is_some()
            && self.redo.is_empty()
            && self
                .undo
                .last()
                .is_some_and(|e| e.merge_key == merge_key && e.step.author == self.author);
        if merges {
            // Undo followed by clear_redo can expose a spilled merge target.
            self.load_top(true)?;
        }
        let (outcome, revert) = match preview.filter(|p| p.matches(self, &cmd)) {
            Some(p) => (Outcome::Done, p.commit(&mut self.doc)?),
            None => self.execute(cmd)?,
        };
        if let Some(painted) = painted {
            *painted = revert.changed_layer_pixels(&self.doc);
        }
        let batch = self.batch.map_or_else(
            || {
                self.last_batch += 1;
                self.last_batch
            },
            |b| b.0,
        );
        let batch = if merges {
            self.undo.last().unwrap().step.batch
        } else {
            batch
        };
        let step = HistoryStep {
            label,
            author: self.author,
            batch,
            batch_label: self.batch.map_or(label, |b| b.1),
        };
        if let Some(mut cmd) = recorded {
            if let Outcome::LayerAdded { layer } = outcome
                && let Ok(added) = self.doc.layer(layer)
            {
                cmd.resolve_name(&added.props.name);
            }
            self.record(RecordedEdit::Apply {
                cmd: Box::new(cmd),
                merge: merge_key,
                author: self.author,
                batch,
            });
        }
        self.note(&revert);
        let id = self.new_id();
        if merges {
            // the merged step now leads to a new state; undoing it undoes
            // this change, then the earlier ones (a change may touch tiles
            // the first one did not, e.g. dragging a pen line)
            if let Some(e) = self.undo.last_mut() {
                e.id = id;
                // The first figure and the layer made for it are one step.
                // Name it after what the user drew.
                if e.label == "add shape layer" {
                    if e.step.batch_label == e.label {
                        e.step.batch_label = label;
                    }
                    e.label = label;
                    e.step.label = label;
                }
                let earlier = std::mem::replace(&mut e.revert, Revert::Group(Vec::new()));
                // Keeps only the oldest state of each thing changed, so a long
                // drag costs no more memory than a short one.
                e.revert = super::coalesce::merge(earlier, revert);
                e.weight = spill::weight(&e.revert);
            }
        } else {
            let weight = spill::weight(&revert);
            self.undo.push(HistoryEntry {
                label,
                id,
                revert,
                merge_key,
                weight,
                step,
            });
        }
        if self.in_group && self.stashed_redo.is_none() {
            // The batch may still be rolled back: keep what it replaces.
            self.stashed_redo = Some(std::mem::take(&mut self.redo));
        } else {
            self.redo.clear();
        }
        if !self.in_group {
            self.trim_history();
        }
        self.enforce_budget();
        self.publish(true);
        Ok(outcome)
    }

    /// Each command is a step; the shared batch tag preserves intermediate
    /// states while allowing callers to undo the entire group at once.
    pub fn apply_group(
        &mut self,
        cmds: impl IntoIterator<Item = Command>,
        label: &'static str,
        rollback: bool,
    ) -> GroupResult {
        self.apply_batch(cmds.into_iter().collect(), label, rollback, true)
    }

    pub fn apply_batch(
        &mut self,
        cmds: Vec<Command>,
        label: &'static str,
        rollback: bool,
        grouped: bool,
    ) -> GroupResult {
        self.apply_batch_with(cmds, label, rollback, grouped, |_, _| {})
    }

    /// Resolve command defaults against the current document just before each step.
    pub fn apply_batch_with(
        &mut self,
        cmds: Vec<Command>,
        label: &'static str,
        rollback: bool,
        grouped: bool,
        mut prepare: impl FnMut(&Document, &mut Command),
    ) -> GroupResult {
        self.set_total(cmds.len());
        self.last_batch += 1;
        if grouped {
            self.batch = Some((self.last_batch, label));
        }
        // Failed groups must not evict older history before rolling back.
        self.begin_history_batch();
        let mut outcomes = Vec::new();
        let mut painted = Vec::new();
        let mut failed = None;
        let mut timings = Vec::new();
        for (i, mut cmd) in cmds.into_iter().enumerate() {
            if self.cancelled() {
                break;
            }
            let started = std::time::Instant::now();
            prepare(self.document(), &mut cmd);
            match self.apply_with_paint(cmd) {
                Ok((o, changed)) => {
                    outcomes.push(o);
                    painted.push(changed);
                    timings.push(started.elapsed());
                }
                Err(e) => {
                    failed = Some((i, e));
                    break;
                }
            }
        }
        let mut rolled_back = false;
        let mut rollback_error = None;
        // Stopping a batch keeps the commands it completed. A batch that
        // failed is another matter: the caller was promised that nothing
        // remains, so it is rolled back even when the stop arrived while the
        // failing command ran, and the rollback itself runs to the end.
        if failed.is_some() && rollback && !outcomes.is_empty() {
            while !outcomes.is_empty() {
                if let Err(error) = self.undo() {
                    rollback_error = Some(error);
                    break;
                }
                outcomes.pop();
                painted.pop();
            }
            rolled_back = outcomes.is_empty();
            if rolled_back {
                self.restore_redo();
            } else {
                self.clear_redo();
            }
        }
        self.batch = None;
        self.end_history_batch();
        if self.cancelled() {
            if let Some(execution) = &mut self.execution {
                execution.progress.completed = outcomes.len();
            }
            self.publish(false);
        }
        GroupResult {
            outcomes,
            painted,
            failed,
            rolled_back,
            rollback_error,
            cancelled: self.cancelled(),
            timings,
        }
    }

    /// Recovery must defer eviction too: a rolled-back call must not evict
    /// the history that preceded it while replaying its intermediate steps.
    pub fn begin_history_batch(&mut self) {
        self.in_group = true;
        self.record(RecordedEdit::BeginBatch);
    }

    pub fn end_history_batch(&mut self) {
        self.in_group = false;
        self.stashed_redo = None;
        self.trim_history();
        self.record(RecordedEdit::EndBatch);
    }

    /// Make the editor usable again after a panic was caught while it ran a
    /// command or a batch. Without this the batch would stay open: every
    /// later edit would join its undo step and nothing would be trimmed. The
    /// document is as the last complete command left it, provided the panic
    /// came before the command changed it, which is where commands compute.
    pub fn recover_from_panic(&mut self) {
        self.batch = None;
        if self.in_group {
            self.end_history_batch();
        }
        self.execution = None;
        self.invalidate();
    }

    fn trim_history(&mut self) {
        fn excess(stack: &[HistoryEntry], limit: usize) -> usize {
            let mut batches = 0;
            let mut last = None;
            for (i, e) in stack.iter().enumerate().rev() {
                if last != Some(e.step.batch) {
                    batches += 1;
                    last = Some(e.step.batch);
                }
                if batches > limit {
                    return i + 1;
                }
            }
            0
        }
        let n = excess(&self.undo, self.history_limit);
        if n > 0 {
            self.base_state = self.undo[n - 1].id;
            self.undo.drain(..n);
        }
        let n = excess(&self.redo, self.history_limit);
        self.redo.drain(..n);
    }

    pub fn set_author(&mut self, author: Author) {
        self.author = author;
    }

    /// Journal replay must retain ids rather than allocating new batches.
    pub fn apply_tagged(
        &mut self,
        cmd: Command,
        merge: Option<u64>,
        author: Author,
        batch: u64,
    ) -> Result<Outcome> {
        self.last_batch = self.last_batch.max(batch);
        let previous = self.author;
        self.author = author;
        // The journal does not keep labels. Only calls with several commands
        // are bracketed by batch markers; a single edit is named after itself.
        let label = if self.in_group {
            "apply_commands"
        } else {
            cmd.label()
        };
        self.batch = Some((batch, label));
        let result = self.apply_inner(cmd, merge, None, None);
        self.author = previous;
        self.batch = None;
        result
    }

    pub fn undo_step(&self) -> Option<HistoryStep> {
        self.undo.last().map(|e| e.step)
    }
    pub fn redo_step(&self) -> Option<HistoryStep> {
        self.redo.last().map(|e| e.step)
    }

    /// Check authors at every step, including partially undone batches.
    pub fn move_history(
        &mut self,
        redo: bool,
        scope: HistoryScope,
        agent_only: bool,
    ) -> Result<Vec<HistoryStep>> {
        self.move_history_guarded(redo, scope, |step| {
            (agent_only && step.author == Author::User)
                .then_some("stopped before a user history step")
        })
    }

    /// Why the last [`Self::move_history`] ended inside a batch although
    /// nothing else stopped it (a step could not be read back from disk).
    pub fn take_history_error(&mut self) -> Option<String> {
        self.history_error.take()
    }

    /// Like [`Editor::move_history`]; `stop` names why a step is off limits.
    ///
    /// `Ok` lists the steps that were taken. They can be fewer than the
    /// batch has: see [`Self::take_history_error`].
    pub fn move_history_guarded(
        &mut self,
        redo: bool,
        scope: HistoryScope,
        stop: impl Fn(&HistoryStep) -> Option<&'static str>,
    ) -> Result<Vec<HistoryStep>> {
        let top = |ed: &Self| if redo { ed.redo_step() } else { ed.undo_step() };
        let first = top(self).ok_or(Error::EmptyHistory(if redo { "redo" } else { "undo" }))?;
        if let Some(reason) = stop(&first) {
            return Err(Error::Invalid(reason.into()));
        }
        self.history_error = None;
        let mut done = Vec::new();
        while let Some(step) = top(self) {
            if step.batch != first.batch || stop(&step).is_some() || self.cancelled() {
                break;
            }
            let moved = if redo { self.redo() } else { self.undo() };
            if let Err(e) = moved {
                // A record that was moved to disk could not be read back.
                // The steps before it are already taken: an error alone
                // would tell the caller that nothing happened.
                if done.is_empty() {
                    return Err(e);
                }
                self.history_error = Some(e.to_string());
                break;
            }
            done.push(step);
            if scope == HistoryScope::Step {
                break;
            }
        }
        Ok(done)
    }

    /// Number of individual commands a scoped traversal can reach.
    pub fn history_commands(&self, redo: bool, scope: HistoryScope, count: usize) -> usize {
        let stack = if redo { &self.redo } else { &self.undo };
        let mut batches = 0;
        let mut last = None;
        let mut commands = 0;
        for entry in stack.iter().rev() {
            if scope == HistoryScope::Step || last != Some(entry.step.batch) {
                batches += 1;
                last = Some(entry.step.batch);
            }
            if batches > count {
                break;
            }
            commands += 1;
        }
        commands
    }

    pub fn set_execution(&mut self, execution: Option<Execution>) {
        self.execution = execution;
    }
    pub fn take_execution(&mut self) -> Option<Execution> {
        self.execution.take()
    }
    pub fn cancelled(&self) -> bool {
        self.execution.as_ref().is_some_and(Execution::cancelled)
    }
    pub fn set_total(&mut self, total: usize) {
        if let Some(e) = &mut self.execution {
            e.progress.total = total;
            e.progress.completed = 0;
        }
    }
    fn publish(&mut self, advance: bool) {
        if let Some(e) = &mut self.execution {
            if advance {
                e.progress.completed += 1;
            }
            let edits = self
                .recording
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default();
            (e.observer)(e.display.as_ref().unwrap_or(&self.doc), e.progress, edits);
        }
    }

    /// MCP previews consume dirty flags, so handing ownership back must
    /// refresh both display caches regardless of the last preview.
    pub fn invalidate(&mut self) {
        self.dirty = Dirty::All;
        self.selection_dirty = true;
    }

    /// Forget everything that could be redone (after undoing steps that
    /// should leave no trace, e.g. a rolled-back batch).
    pub fn clear_redo(&mut self) {
        self.record(RecordedEdit::ClearRedo);
        self.redo.clear();
        self.stashed_redo = None;
    }

    /// After a whole batch was undone again: drop the redo steps that
    /// undoing it made and bring back the redo history from before it.
    pub fn restore_redo(&mut self) {
        self.record(RecordedEdit::RestoreRedo);
        self.redo = self.stashed_redo.take().unwrap_or_default();
    }

    /// Undo the last change; returns its label.
    pub fn undo(&mut self) -> Result<&'static str> {
        self.load_top(true)?;
        let entry = self.undo.pop().ok_or(Error::EmptyHistory("undo"))?;
        let inverse = self.revert(entry.revert)?;
        self.record(RecordedEdit::Undo);
        self.note(&inverse);
        self.redo.push(HistoryEntry {
            label: entry.label,
            id: entry.id,
            weight: spill::weight(&inverse),
            revert: inverse,
            merge_key: None,
            step: entry.step,
        });
        self.enforce_budget();
        self.publish(!self.in_group);
        Ok(entry.label)
    }

    /// Redo the last undone change; returns its label.
    pub fn redo(&mut self) -> Result<&'static str> {
        self.load_top(false)?;
        let entry = self.redo.pop().ok_or(Error::EmptyHistory("redo"))?;
        let inverse = self.revert(entry.revert)?;
        self.record(RecordedEdit::Redo);
        self.note(&inverse);
        self.undo.push(HistoryEntry {
            label: entry.label,
            id: entry.id,
            weight: spill::weight(&inverse),
            revert: inverse,
            merge_key: None,
            step: entry.step,
        });
        self.enforce_budget();
        self.publish(!self.in_group);
        Ok(entry.label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blend::BlendMode;
    use crate::brush::{BrushParams, StrokePoint};
    use crate::color::Color;
    use crate::layer::{LayerId, Target};

    fn editor() -> Editor {
        Editor::new(Document::new(64, 64, Some(Color::WHITE)).unwrap())
    }

    #[test]
    fn authors_batches_and_user_boundaries_survive_step_and_batch_traversal() {
        let mut ed = editor();
        let layer = ed.document().layers[0].id;
        ed.apply(stroke(layer)).unwrap();
        let user = ed.undo_step().unwrap();
        assert_eq!(user.author, Author::User);
        ed.set_author(Author::Agent);
        ed.apply_group(strokes(layer, 3), "batch", false);
        let agent = ed.undo_step().unwrap();
        assert_eq!(agent.author, Author::Agent);
        assert_ne!(agent.batch, user.batch);
        assert_eq!(
            ed.move_history(false, HistoryScope::Step, true)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(ed.undo_step().unwrap().batch, agent.batch);
        assert_eq!(
            ed.move_history(false, HistoryScope::Batch, true)
                .unwrap()
                .len(),
            2
        );
        assert!(
            ed.move_history(false, HistoryScope::Step, true)
                .unwrap_err()
                .to_string()
                .contains("user")
        );
        assert_eq!(
            ed.move_history(true, HistoryScope::Step, true)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            ed.move_history(true, HistoryScope::Batch, true)
                .unwrap()
                .len(),
            2
        );
        ed.move_history(false, HistoryScope::Batch, false).unwrap();
        ed.undo().unwrap();
        assert!(ed.move_history(true, HistoryScope::Batch, true).is_err());
        ed.redo().unwrap();
        assert_eq!(ed.undo_step().unwrap().author, Author::User);
    }

    #[test]
    fn large_batch_counts_once_and_failed_batch_does_not_evict() {
        let mut ed = editor();
        ed.set_history_limit(2);
        let layer = ed.document().layers[0].id;
        ed.apply(stroke(layer)).unwrap();
        let user = ed.state_id();
        ed.set_author(Author::Agent);
        ed.apply_group(vec![stroke(layer); 300], "batch", false);
        assert_eq!(ed.undo.len(), 301);
        ed.move_history(false, HistoryScope::Batch, true).unwrap();
        assert_eq!(ed.state_id(), user);
        ed.move_history(true, HistoryScope::Batch, true).unwrap();
        let before = ed.state_id();
        let r = ed.apply_group(
            [stroke(layer), Command::DeleteLayer { layer: 999 }],
            "failure",
            true,
        );
        assert!(r.rolled_back);
        assert_eq!(ed.state_id(), before);
        assert!(ed.steps_to(user).is_some());
        ed.apply(stroke(layer)).unwrap();
        assert_eq!(ed.undo.len(), 301, "only the oldest batch is evicted");
    }

    #[test]
    fn cancellation_keeps_only_complete_commands_even_with_rollback() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let mut ed = editor();
        let layer = ed.document().layers[0].id;
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        ed.set_author(Author::Agent);
        ed.set_execution(Some(Execution::new(cancel, move |_, progress, _| {
            if progress.completed == 3 {
                signal.store(true, Ordering::Release);
            }
        })));
        let r = ed.apply_group(strokes(layer, 20), "batch", true);
        assert!(r.cancelled && !r.rolled_back);
        assert_eq!(r.outcomes.len(), 3);
        assert_eq!(ed.undo.len(), 3);
        assert!(ed.undo.iter().all(|e| e.step.author == Author::Agent));
        let mut expected = editor();
        expected.apply_group(strokes(layer, 3), "batch", false);
        assert_eq!(pixels(&ed, layer), pixels(&expected, layer));
        ed.set_execution(None);
        ed.move_history(false, HistoryScope::Batch, false).unwrap();
        assert!(ed.document().layers[0].tiles.is_empty());
    }

    fn stroke(layer: LayerId) -> Command {
        Command::Stroke {
            symmetry: None,
            layer,
            brush: BrushParams {
                size: 6.0,
                ..Default::default()
            },
            points: vec![
                StrokePoint {
                    x: 5.0,
                    y: 5.0,
                    pressure: 1.0,
                    tip_angle: None,
                },
                StrokePoint {
                    x: 60.0,
                    y: 40.0,
                    pressure: 0.5,
                    tip_angle: None,
                },
            ],
            target: Target::Pixels,
        }
    }

    /// `n` short strokes at different heights.
    fn strokes(layer: LayerId, n: usize) -> Vec<Command> {
        (0..n)
            .map(|i| Command::Stroke {
                symmetry: None,
                layer,
                brush: BrushParams {
                    size: 3.0,
                    ..Default::default()
                },
                points: [2.0, 60.0]
                    .iter()
                    .map(|&x| StrokePoint {
                        x,
                        y: 2.0 + i as f32 * 2.0,
                        pressure: 1.0,
                        tip_angle: None,
                    })
                    .collect(),
                target: Target::Pixels,
            })
            .collect()
    }

    fn pixels(ed: &Editor, layer: LayerId) -> Vec<[f32; 4]> {
        let l = ed.document().layer(layer).unwrap();
        (0..64 * 64).map(|i| l.pixel(i % 64, i / 64)).collect()
    }

    #[test]
    fn steps_to_finds_earlier_and_undone_states() {
        let mut ed = editor();
        let layer = ed.document().layers[0].id;
        let start = ed.state_id();
        let mut ids = Vec::new();
        for c in strokes(layer, 3) {
            ed.apply(c).unwrap();
            ids.push(ed.state_id());
        }
        assert_eq!(ed.steps_to(ids[2]), Some(0));
        assert_eq!(ed.steps_to(ids[0]), Some(-2));
        assert_eq!(ed.steps_to(start), Some(-3));
        ed.undo().unwrap();
        ed.undo().unwrap();
        assert_eq!(ed.steps_to(ids[2]), Some(2), "undone states are ahead");
        assert_eq!(ed.steps_to(ids[1]), Some(1));
        // a new change after undoing forgets the undone states
        ed.apply(stroke(layer)).unwrap();
        assert_eq!(ed.steps_to(ids[2]), None);
        assert_eq!(ed.steps_to(ids[0]), Some(-1));
        // another editor's states are told apart by `instance`
        assert_ne!(editor().instance(), ed.instance());
    }

    #[test]
    fn a_group_is_one_undo_and_one_redo() {
        let mut ed = editor();
        let layer = ed.document().layers[0].id;
        ed.apply(stroke(layer)).unwrap();
        let before = pixels(&ed, layer);
        let r = ed.apply_group(strokes(layer, 28), "batch", false);
        assert!(r.failed.is_none() && !r.rolled_back);
        assert_eq!(r.outcomes.len(), 28);
        let after = pixels(&ed, layer);
        assert_ne!(after, before);
        assert_eq!(ed.undo_step().unwrap().batch_label, "batch");
        ed.move_history(false, HistoryScope::Batch, false).unwrap();
        assert_eq!(pixels(&ed, layer), before, "one undo takes all 28 back");
        assert_eq!(ed.undo_label(), Some("stroke"), "the stroke before stays");
        ed.move_history(true, HistoryScope::Batch, false).unwrap();
        assert_eq!(pixels(&ed, layer), after, "one redo brings all 28 back");
        // the next group is a step of its own
        ed.apply_group(strokes(layer, 2), "batch", false);
        ed.move_history(false, HistoryScope::Batch, false).unwrap();
        assert_eq!(pixels(&ed, layer), after);
    }

    #[test]
    fn a_failing_group_rolls_back_or_keeps_what_was_done() {
        let bad = Command::DeleteLayer { layer: 999 };
        for rollback in [true, false] {
            let mut ed = editor();
            let layer = ed.document().layers[0].id;
            ed.apply(stroke(layer)).unwrap();
            let before = pixels(&ed, layer);
            let mut cmds = strokes(layer, 3);
            cmds.push(bad.clone());
            cmds.extend(strokes(layer, 2));
            let r = ed.apply_group(cmds, "batch", rollback);
            assert_eq!(r.failed.as_ref().map(|f| f.0), Some(3));
            assert_eq!(r.rolled_back, rollback);
            if rollback {
                assert!(r.outcomes.is_empty());
                assert_eq!(pixels(&ed, layer), before);
                assert!(!ed.can_redo(), "a rollback leaves nothing to redo");
                assert_eq!(ed.undo_label(), Some("stroke"));
            } else {
                assert_eq!(r.outcomes.len(), 3);
                assert_ne!(pixels(&ed, layer), before);
                ed.move_history(false, HistoryScope::Batch, false).unwrap();
                assert_eq!(pixels(&ed, layer), before, "the 3 done form one step");
            }
        }
    }

    #[test]
    fn stroke_undo_redo_restores_pixels() {
        let mut ed = editor();
        let id = ed.document().layers[0].id;
        let before = ed.document().render_rgba8();
        ed.apply(stroke(id)).unwrap();
        let after = ed.document().render_rgba8();
        assert_ne!(before, after);
        ed.undo().unwrap();
        assert_eq!(ed.document().render_rgba8(), before);
        assert!(ed.document().layers[0].tiles.is_empty());
        ed.redo().unwrap();
        assert_eq!(ed.document().render_rgba8(), after);
    }

    #[test]
    fn add_layer_ids_survive_undo_redo() {
        let mut ed = editor();
        let Outcome::LayerAdded { layer } = ed
            .apply(Command::AddLayer {
                name: Some("ink".into()),
                above: None,
                parent: None,
            })
            .unwrap()
        else {
            panic!()
        };
        ed.apply(stroke(layer)).unwrap();
        ed.undo().unwrap();
        ed.undo().unwrap();
        assert_eq!(ed.document().layers.len(), 1);
        ed.redo().unwrap();
        ed.redo().unwrap(); // the stroke refers to the same layer id again
        assert_eq!(ed.document().layer(layer).unwrap().props.name, "ink");
        assert!(!ed.document().layer(layer).unwrap().tiles.is_empty());
    }

    #[test]
    fn delete_move_and_props_are_reversible() {
        let mut ed = editor();
        let first = ed.document().layers[0].id;
        let Outcome::LayerAdded { layer: second } = ed
            .apply(Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            })
            .unwrap()
        else {
            panic!()
        };
        ed.apply(Command::MoveLayer {
            layer: second,
            index: 0,
            parent: None,
        })
        .unwrap();
        assert_eq!(ed.document().layers[0].id, second);
        ed.apply(Command::SetLayer {
            layer: first,
            name: None,
            opacity: Some(0.25),
            visible: Some(false),
            blend: Some(BlendMode::Multiply),
            clipping: None,
            pass_through: None,
            locks: None,
            selection_source: None,
        })
        .unwrap();
        ed.apply(Command::DeleteLayer { layer: first }).unwrap();
        assert_eq!(ed.document().layers.len(), 1);
        ed.undo().unwrap();
        assert_eq!(ed.document().layer(first).unwrap().props.opacity, 0.25);
        ed.undo().unwrap();
        assert_eq!(ed.document().layer(first).unwrap().props.opacity, 1.0);
        ed.undo().unwrap();
        assert_eq!(ed.document().layers[0].id, first);
    }

    #[test]
    fn failed_commands_change_nothing_and_keep_redo() {
        let mut ed = editor();
        let id = ed.document().layers[0].id;
        ed.apply(stroke(id)).unwrap();
        ed.undo().unwrap();
        assert!(ed.apply(Command::DeleteLayer { layer: id }).is_err());
        assert!(ed.apply(stroke(999)).is_err());
        assert!(ed.can_redo());
    }

    #[test]
    fn dirty_tracking_reports_touched_tiles() {
        let mut ed = Editor::new(Document::new(600, 300, None).unwrap());
        assert_eq!(
            ed.take_dirty(),
            Dirty::All,
            "a new editor needs a full draw"
        );
        assert_eq!(ed.take_dirty(), Dirty::Nothing);
        let id = ed.document().layers[0].id;
        ed.apply(Command::Stroke {
            symmetry: None,
            layer: id,
            brush: BrushParams::default(),
            points: vec![StrokePoint {
                x: 10.0,
                y: 10.0,
                pressure: 1.0,
                tip_angle: None,
            }],
            target: Target::Pixels,
        })
        .unwrap();
        assert_eq!(ed.take_dirty(), Dirty::Tiles(HashSet::from([(0, 0)])));
        ed.undo().unwrap();
        assert_eq!(ed.take_dirty(), Dirty::Tiles(HashSet::from([(0, 0)])));
        ed.redo().unwrap();
        ed.take_dirty();
        // a layer property shows only where the layer has pixels
        ed.apply(Command::SetLayer {
            layer: id,
            name: None,
            opacity: Some(0.5),
            visible: None,
            blend: None,
            clipping: None,
            pass_through: None,
            locks: None,
            selection_source: None,
        })
        .unwrap();
        assert_eq!(ed.take_dirty(), Dirty::Tiles(HashSet::from([(0, 0)])));
    }

    struct TestStore {
        memory: super::super::MemorySpill,
        writes: usize,
        fail_at: Option<usize>,
        gate: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
    }

    impl SpillStore for TestStore {
        fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
            if let Some((started, resume)) = self.gate.take() {
                started.send(()).unwrap();
                resume
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .map_err(std::io::Error::other)?;
            }
            self.writes += 1;
            if Some(self.writes) == self.fail_at {
                return Err(std::io::Error::other("simulated disk full"));
            }
            self.memory.put(bytes)
        }

        fn get(&mut self, id: u64) -> std::io::Result<Vec<u8>> {
            self.memory.get(id)
        }
    }

    fn gated_editor() -> (
        Editor,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (started, writing) = std::sync::mpsc::channel();
        let (resume, gate) = std::sync::mpsc::channel();
        let mut ed = editor();
        ed.set_spill(
            Box::new(TestStore {
                memory: Default::default(),
                writes: 0,
                fail_at: None,
                gate: Some((started, gate)),
            }),
            0,
        );
        (ed, writing, resume)
    }

    fn fill_color(ed: &mut Editor, value: u8) {
        ed.apply(Command::Fill {
            layer: ed.document().layers[0].id,
            color: Color([value, 50, 70]),
            opacity: 1.0,
            target: Target::Pixels,
        })
        .unwrap();
    }

    #[test]
    fn undo_and_redo_during_spill_do_not_wait_for_the_writer() {
        let (mut ed, writing, resume) = gated_editor();
        fill_color(&mut ed, 10);
        let first = ed.document().layers[0].tiles.clone();
        fill_color(&mut ed, 30);
        let second = ed.document().layers[0].tiles.clone();
        fill_color(&mut ed, 50);
        writing
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        ed.undo().unwrap();
        ed.undo().unwrap();
        assert_eq!(ed.document().layers[0].tiles, first);
        ed.redo().unwrap();
        assert_eq!(ed.document().layers[0].tiles, second);
        resume.send(()).unwrap();
        ed.wait_for_spill();
        assert!(ed.spill_error().is_none());
    }

    #[test]
    fn queued_spills_can_all_be_undone_before_the_first_write_finishes() {
        let (mut ed, writing, resume) = gated_editor();
        let mut states = vec![ed.document().layers[0].tiles.clone()];
        for n in 1..=12 {
            fill_color(&mut ed, n * 10);
            states.push(ed.document().layers[0].tiles.clone());
        }
        writing
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        for before in states.iter().rev().skip(1) {
            ed.undo().unwrap();
            assert_eq!(&ed.document().layers[0].tiles, before);
        }
        resume.send(()).unwrap();
        ed.wait_for_spill();
        for after in &states[1..] {
            ed.redo().unwrap();
            assert_eq!(&ed.document().layers[0].tiles, after);
        }
    }

    #[test]
    fn a_stored_step_read_back_is_discarded_from_the_store() {
        use std::sync::{Arc, Mutex};
        struct Counting {
            memory: super::super::MemorySpill,
            discarded: Arc<Mutex<Vec<u64>>>,
        }
        impl SpillStore for Counting {
            fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
                self.memory.put(bytes)
            }
            fn get(&mut self, id: u64) -> std::io::Result<Vec<u8>> {
                self.memory.get(id)
            }
            fn discard(&mut self, id: u64) {
                self.discarded.lock().unwrap().push(id);
            }
        }
        let discarded = Arc::new(Mutex::new(Vec::new()));
        let mut ed = editor();
        let store = Counting {
            memory: Default::default(),
            discarded: discarded.clone(),
        };
        ed.set_spill(Box::new(store), 0);
        for n in 1..=4 {
            fill_color(&mut ed, n * 10);
        }
        ed.wait_for_spill();
        assert!(discarded.lock().unwrap().is_empty());
        // The newest step stays in memory; the next one comes from the store.
        ed.undo().unwrap();
        ed.undo().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while discarded.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "nothing discarded");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn write_failure_keeps_resident_and_previously_stored_steps() {
        let mut ed = editor();
        ed.set_spill(
            Box::new(TestStore {
                memory: Default::default(),
                writes: 0,
                fail_at: Some(2),
                gate: None,
            }),
            0,
        );
        let mut states = vec![ed.document().layers[0].tiles.clone()];
        for n in 1..=6 {
            fill_color(&mut ed, n * 10);
            states.push(ed.document().layers[0].tiles.clone());
        }
        ed.wait_for_spill();
        assert!(ed.history_memory() > 0);
        assert_eq!(
            ed.take_spill_warning().as_deref(),
            Some("simulated disk full")
        );
        assert!(ed.take_spill_warning().is_none());
        for before in states.iter().rev().skip(1) {
            ed.undo().unwrap();
            assert_eq!(&ed.document().layers[0].tiles, before);
        }
        for after in &states[1..] {
            ed.redo().unwrap();
            assert_eq!(&ed.document().layers[0].tiles, after);
        }
    }

    #[test]
    fn prepared_effects_follow_the_command_and_its_source_state() {
        let mut ed = editor();
        let layer = ed.document().layers[0].id;
        let fill = |color| Command::Fill {
            layer,
            color,
            opacity: 1.0,
            target: Target::Pixels,
        };
        let hue = |angle| Command::AdjustHueSaturation {
            layer,
            hue: angle,
            saturation: 0.0,
            lightness: 0.0,
            colorize: false,
        };
        ed.apply(fill(Color([255, 0, 0]))).unwrap();
        let source = ed.effect_source(&hue(90.0)).unwrap();
        for (angle, change_source) in [(90.0, false), (180.0, false), (90.0, true)] {
            let prepared = source.compute(hue(90.0)).unwrap();
            if change_source {
                ed.apply(fill(Color([0, 0, 255]))).unwrap();
            }
            let before = ed.document().layers[0].tiles.clone();
            let expected = super::super::preview_tiles(ed.document(), &hue(angle)).unwrap();
            ed.apply_prepared(hue(angle), prepared).unwrap();
            assert_eq!(ed.document().layers[0].tiles, expected);
            ed.undo().unwrap();
            assert_eq!(ed.document().layers[0].tiles, before);
        }
        let mut other = editor();
        other.apply(fill(Color([0, 255, 0]))).unwrap();
        let cmd = hue(90.0);
        let expected = super::super::preview_tiles(other.document(), &cmd).unwrap();
        other
            .apply_prepared(cmd.clone(), source.compute(cmd).unwrap())
            .unwrap();
        assert_eq!(other.document().layers[0].tiles, expected);
    }

    #[test]
    fn merging_collapses_a_slider_drag_into_one_step() {
        let mut ed = editor();
        let id = ed.document().layers[0].id;
        for o in [0.9, 0.7, 0.5, 0.3] {
            ed.apply_merging(
                Command::SetLayer {
                    layer: id,
                    name: None,
                    opacity: Some(o),
                    visible: None,
                    blend: None,
                    clipping: None,
                    pass_through: None,
                    locks: None,
                    selection_source: None,
                },
                42,
            )
            .unwrap();
        }
        assert_eq!(ed.document().layers[0].props.opacity, 0.3);
        ed.undo().unwrap();
        assert_eq!(ed.document().layers[0].props.opacity, 1.0);
        assert!(!ed.can_undo());
    }

    #[test]
    fn fill_and_clear() {
        let mut ed = editor();
        let id = ed.document().layers[0].id;
        ed.apply(Command::Fill {
            layer: id,
            color: Color([255, 0, 0]),
            opacity: 1.0,
            target: Target::Pixels,
        })
        .unwrap();
        assert_eq!(&ed.document().render_rgba8()[0..4], &[255, 0, 0, 255]);
        ed.apply(Command::Clear {
            layer: id,
            target: Target::Pixels,
        })
        .unwrap();
        assert_eq!(&ed.document().render_rgba8()[0..4], &[255, 255, 255, 255]);
        ed.undo().unwrap();
        assert_eq!(&ed.document().render_rgba8()[0..4], &[255, 0, 0, 255]);
    }
}
