use schemars::JsonSchema;
use serde::Deserialize;

/// Optional picture of the result, returned with a change in the same
/// reply (so drawing and looking take one call instead of two).
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct Look {
    /// After the change, return a picture of the result: "auto" — the area
    /// that changed with some context around it (a whole-canvas change
    /// shows the whole canvas); "full" — the whole canvas; [x0, y0, x1, y1]
    /// — that canvas area; "off" or omitted — no picture. The reply then
    /// also carries `preview` (region, image size, scale) exactly as
    /// get_canvas reports them; the image is what get_canvas would return
    /// for that region. Small areas enlarge by a whole-number factor (2x,
    /// 3x, up to 8x) using nearest neighbour only while the result fits
    /// preview_size; preview.scale reports the factor used.
    #[serde(default)]
    pub preview: Option<Preview>,
    /// Longest side of the preview image in pixels (16..=2048, default 512).
    /// Enlargement uses whole-number factors (2x, 3x, up to 8x) only while
    /// the result fits preview_size, so it may stay smaller than this limit.
    #[serde(default)]
    #[schemars(range(min = 16, max = 2048))]
    pub preview_size: Option<u32>,
    /// Grid lines on the preview every this many canvas pixels, labeled as
    /// in get_canvas (omit for none).
    #[serde(default)]
    pub preview_grid: Option<u32>,
}

/// Which picture [`Look::preview`] asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Preview {
    Mode(PreviewMode),
    /// A canvas area [x0, y0, x1, y1] (x1/y1 exclusive).
    Region([u32; 4]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreviewMode {
    Off,
    Auto,
    Full,
}

/// How `apply_commands` records its commands in the undo history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UndoMode {
    /// The whole call is one undo step: one `undo` takes every command of
    /// the call back, one `redo` brings them all back (default).
    #[default]
    Group,
    /// Every command is its own undo step.
    Each,
}

/// What `apply_commands` does when a command fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    /// Keep the commands before the failing one (default); with undo
    /// "group" they form one undo step.
    #[default]
    Keep,
    /// Undo the commands before the failing one again: the call changes
    /// nothing and leaves nothing in the history. Ids of layers it had added
    /// are not given out again, so the next layer's id may skip some.
    Rollback,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UndoArgs {
    /// Undo/redo entire batches (default), or individual commands.
    #[serde(default)]
    pub scope: sumi_core::command::HistoryScope,
    /// How many steps to undo (redo) at once, 1..=200 (default 1). Stops
    /// early when the history runs out.
    #[serde(default)]
    #[schemars(range(min = 1, max = 200))]
    pub steps: Option<u32>,
    #[serde(flatten)]
    pub look: Look,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointAction {
    /// Remember the current picture under `name` (same name replaces).
    Save,
    /// List the checkpoints, named and automatic.
    List,
    /// Go back (or forward) to the checkpoint `name`.
    Restore,
    /// Forget the checkpoint `name`.
    Delete,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CheckpointArgs {
    pub action: CheckpointAction,
    /// Checkpoint name (save: optional, restore/delete: required).
    #[serde(default)]
    pub name: Option<String>,
    /// Restore only: picture of the result (see `preview`).
    #[serde(flatten)]
    pub look: Look,
}
