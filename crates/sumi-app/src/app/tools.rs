//! Brush and canvas tool choices and settings.
//! The per-tool restore/undo swap is adapted from GrazySAI's BrushTool
//! (0dece6ff075471c662c1aaf62d67ff750df37fc9, MIT, see THIRD-PARTY-NOTICES.md).

use super::*;
use crate::i18n::tr;
use tools_store::ToolSlot;

impl App {
    pub(super) fn tool_index(tool: ToolKind) -> usize {
        ToolKind::ALL
            .iter()
            .position(|&t| t == tool)
            .unwrap_or_default()
    }

    /// Settings of the current tool (a custom tool's own when one is
    /// picked).
    pub fn brush(&self) -> &BrushParams {
        if let Some(e) = self.tool.selection_pen() {
            if let Some(c) = self.active_source().and_then(|i| self.custom_tools.get(i))
                && matches!(c.role, Some(tools_store::ToolRole::SelectionPen { eraser }) if eraser == e)
            {
                return &c.params;
            }
            return &self.sel_brushes[usize::from(e)];
        }
        if self.pen_active() {
            return self.pen_brush();
        }
        match self
            .active_source()
            .and_then(|i| self.custom_tools.get(i))
            .filter(|c| c.pen.is_none())
        {
            Some(c) => &c.params,
            None => &self.brushes[Self::tool_index(self.tool.brush())],
        }
    }

    /// Linework styles retain their native 1000 px limit.
    pub(super) fn brush_size_limit(&self) -> f32 {
        if self.pen_active() { 1000.0 } else { 5000.0 }
    }

    /// Whose settings [`App::brush`] returns.
    pub fn tool_slot(&self) -> tools_store::ToolSlot {
        use tools_store::ToolRole;
        let source_slot = |i: usize| ToolSlot::Custom(self.custom_tools[i].uid);
        if let Some(e) = self.tool.selection_pen() {
            let custom = self.active_source().filter(|&i| {
                self.custom_tools.get(i).is_some_and(
                    |c| matches!(c.role, Some(ToolRole::SelectionPen { eraser }) if eraser == e),
                )
            });
            return custom.map_or(ToolSlot::SelPen(e), source_slot);
        }
        if self.pen_active() {
            return self
                .pen_custom()
                .map_or(ToolSlot::Pen(self.pen.tool.slot()), source_slot);
        }
        self.active_source()
            .filter(|&i| self.custom_tools.get(i).is_some_and(|c| c.pen.is_none()))
            .map_or(ToolSlot::Brush(self.tool.brush()), source_slot)
    }

    /// What 记录工具的当前设置 kept for the current tool.
    pub fn recorded_settings(&self) -> Option<&BrushParams> {
        match self.tool_slot() {
            ToolSlot::Custom(uid) => self.custom_tools[self.custom_index(uid)?].recorded.as_ref(),
            ToolSlot::SelPen(e) => self.recorded.sel[usize::from(e)].as_ref(),
            ToolSlot::Pen(k) => self.recorded.pen.get(k)?.as_ref(),
            ToolSlot::Brush(kind) => self.recorded.brushes.iter().find(|b| b.tool == kind),
        }
    }

    /// SAI 2 captures the tool before opening the recording confirmation
    /// and leaves any pre-recall backup intact when recording it.
    pub(super) fn record_tool_settings(&mut self, slot: ToolSlot) {
        match slot {
            ToolSlot::Custom(uid) => {
                let Some(i) = self.custom_index(uid) else {
                    return;
                };
                let c = &mut self.custom_tools[i];
                c.recorded = Some(c.params.clone());
            }
            ToolSlot::SelPen(e) => {
                let i = usize::from(e);
                self.recorded.sel[i] = Some(self.sel_brushes[i].clone());
            }
            ToolSlot::Pen(k) => {
                self.recorded.pen[k] = Some(self.pen.brushes[k].clone());
            }
            ToolSlot::Brush(kind) => {
                self.recorded.brushes.retain(|b| b.tool != kind);
                self.recorded
                    .brushes
                    .push(self.brushes[Self::tool_index(kind)].clone());
            }
        }
        self.status = tr("已记录工具的当前设置").into();
    }

    /// 还原 was applied to the current tool and its settings are still the
    /// recorded ones (SAI shows the button red; clicking again undoes it).
    pub fn recall_is_on(&self) -> bool {
        self.recalls
            .get(&self.tool_slot())
            .is_some_and(|r| r.after == *self.brush())
    }

    /// Editing a parameter discards that tool's pre-recall backup, as in SAI 2.
    /// Some controls borrow a brush for a whole frame without editing it, so
    /// check for actual changes, including changes to inactive tools.
    pub(super) fn discard_edited_recalls(&mut self) {
        if self.recalls.is_empty() {
            return;
        }
        let slots = self
            .custom_tools
            .iter()
            .map(|c| (ToolSlot::Custom(c.uid), &c.params))
            .chain(self.brushes.iter().map(|b| (ToolSlot::Brush(b.tool), b)))
            .chain(
                self.sel_brushes
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (ToolSlot::SelPen(i != 0), b)),
            )
            .chain(
                self.pen
                    .brushes
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (ToolSlot::Pen(i), b)),
            );
        for (slot, params) in slots {
            if self.recalls.get(&slot).is_some_and(|r| r.after != *params) {
                self.recalls.remove(&slot);
            }
        }
    }

    /// As in SAI 2, 还原 applies the recorded settings or, without a record,
    /// the defaults for a new tool of this type. Selection pens and pen-layer
    /// tools can only recall recorded settings.
    pub fn recall_target(&self) -> Option<BrushParams> {
        if let Some(recorded) = self.recorded_settings() {
            return Some(recorded.clone());
        }
        match self.tool_slot() {
            ToolSlot::Brush(_) | ToolSlot::Custom(_)
                if self.tool.selection_pen().is_none() && !self.pen_active() =>
            {
                Some(self.brush().tool.basic_preset())
            }
            _ => None,
        }
    }

    /// 还原已记录的工具设置, or take that back when it was just done.
    pub fn recall_tool_settings(&mut self) {
        let slot = self.tool_slot();
        if let Some(r) = self.recalls.remove(&slot)
            && r.after == *self.brush()
        {
            *self.brush_mut() = r.before;
            self.status = tr("已取消还原，恢复为还原前的工具设置").into();
            return;
        }
        let Some(mut after) = self.recall_target() else {
            self.status = tr("此工具尚未记录设置").into();
            return;
        };
        // As in SAI 2, recording and recalling the brush settings preserves the
        // tool's current stabilizer mode (手抖修正方式, tfmode).
        after.details.stabilizer_mode = self.brush().details.stabilizer_mode;
        let before = std::mem::replace(self.brush_mut(), after.clone());
        self.recalls
            .insert(slot, tools_store::Recall { before, after });
        self.status = tr("已还原记录的工具设置（再次单击可取消）").into();
    }

    /// The size set for a brush tool.
    pub fn brush_size_of(&self, tool: ToolKind) -> f32 {
        self.brushes[Self::tool_index(tool)].size
    }

    pub fn brush_mut(&mut self) -> &mut BrushParams {
        // A second edit can arrive before the end-of-frame check.
        if !self.recalls.is_empty() {
            let slot = self.tool_slot();
            if self
                .recalls
                .get(&slot)
                .is_some_and(|r| r.after != *self.brush())
            {
                self.recalls.remove(&slot);
            }
        }
        if let Some(e) = self.tool.selection_pen() {
            if let Some(i) = self.active_source().filter(|&i| self.custom_tools.get(i).is_some_and(|c|
                matches!(c.role, Some(tools_store::ToolRole::SelectionPen { eraser }) if eraser == e)))
            {
                return &mut self.custom_tools[i].params;
            }
            return &mut self.sel_brushes[usize::from(e)];
        }
        if self.pen_active() {
            return self.pen_brush_mut();
        }
        if let Some(i) = self
            .active_source()
            .filter(|i| self.custom_tools.get(*i).is_some_and(|c| c.pen.is_none()))
        {
            return &mut self.custom_tools[i].params;
        }
        self.brush_for_mut(self.tool.brush())
    }

    pub fn brush_for_mut(&mut self, tool: ToolKind) -> &mut BrushParams {
        &mut self.brushes[Self::tool_index(tool)]
    }

    /// What every tool switch does before the new tool takes over.
    pub(super) fn leave_tool(&mut self) {
        self.finish_text(true);
        // A lasso polygon left open would keep catching the next tool's clicks.
        if self.doc.sel_drag.as_ref().is_some_and(|d| d.polygon) {
            self.doc.sel_drag = None;
        }
    }

    /// Pick a brush tool (leaves the move / selection tools).
    pub fn set_brush_tool(&mut self, tool: ToolKind) {
        self.leave_tool();
        self.tool.pick_brush(tool);
    }

    /// Pick a move / selection tool.
    pub fn set_canvas_tool(&mut self, tool: CanvasTool) {
        self.leave_tool();
        self.tool.pick_canvas(tool);
    }

    /// Pick 选区笔 (`eraser` false) or 选区擦 (true), from the tool panel or
    /// a shortcut.
    pub fn select_selection_pen(&mut self, eraser: bool) {
        self.leave_tool();
        self.tool.pick_selection_pen(eraser);
        // SAI's Ver.1 linework cells share the factory raster selection tools.
        if self.pen_layer().is_some()
            && self.pen.tab == 2
            && !self.shape_layer()
            && let Some(i) = self.ver1_selection_tool(eraser)
        {
            let raster_set = self.tool_ui.set;
            self.select_custom(i);
            self.tool_ui.set = raster_set;
        }
    }

    /// The current choice, to come back to later.
    pub(super) fn save_tool(&self) -> SavedTool {
        self.tool.save(self.active_uid())
    }

    /// Bring back a choice from [`App::save_tool`] (its custom tool by uid).
    pub(super) fn restore_tool(&mut self, saved: SavedTool) {
        let custom = saved.custom_uid.and_then(|uid| self.custom_index(uid));
        self.tool.restore(saved, custom);
    }

    /// Stop pointing at a custom tool, keeping the rest of the choice.
    pub(crate) fn forget_custom_tool(&mut self) {
        self.tool.set_custom(None);
    }

    /// Resolve the window's live second scatter color for a stroke or a shared tool.
    pub(super) fn brush_with_background(settings: &BrushParams, background: Color) -> BrushParams {
        let mut brush = settings.clone();
        if brush
            .scatter
            .as_ref()
            .is_some_and(|sc| sc.fg_bg_jitter > 0.0)
        {
            brush.details.background = Some(background);
        }
        brush
    }

    /// The current tool with the ink selected in the window.
    pub(super) fn stroke_brush(&self) -> BrushParams {
        BrushParams {
            color: self.color,
            // the transparent color erases with the current brush's shape
            tool: if self.transparent_paint {
                ToolKind::Eraser
            } else {
                self.brush().tool
            },
            ..Self::brush_with_background(self.brush(), self.bg_color)
        }
    }

    /// What painting changes now: the selection with a selection pen,
    /// otherwise [`App::layer_target`].
    pub fn edit_target(&self) -> Target {
        if self.tool.selection_pen().is_some() {
            return Target::Selection;
        }
        self.layer_target()
    }

    /// The active layer's mask when it has one and the mask was clicked,
    /// otherwise its pixels. 清除图层 and 填充 act on this whatever the
    /// current tool.
    pub fn layer_target(&self) -> Target {
        let has_mask = self
            .doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .is_ok_and(|l| l.mask.is_some());
        if self.doc.edit_mask && has_mask {
            Target::Mask
        } else {
            Target::Pixels
        }
    }

    pub(super) fn clear_foreign_custom_tool(&mut self) {
        if self.tool.custom().is_some() && self.active_source().is_none() {
            match self.grid_category() {
                tools_store::ToolCategory::Raster => self.set_brush_tool(self.tool.brush()),
                category => {
                    if category == tools_store::ToolCategory::Pen {
                        self.pen.tab = 0;
                    }
                    self.select_pen_tool(pen::PenTool::Pen, pen::PenMode::Basic);
                }
            }
        }
    }

    /// Make `id` the active layer, painting on its pixels or its mask.
    pub fn set_active(&mut self, id: LayerId, mask: bool) {
        if self.doc.active_layer != id || self.doc.edit_mask != mask {
            self.finish_text(true);
        }
        if self.doc.active_layer != id {
            self.doc.rename_buf = None;
        }
        self.doc.active_layer = id;
        self.doc.edit_mask = mask;
        self.clear_foreign_custom_tool();
    }
}

/// The basic selection tools share the eraser's 50 px tip and pressure settings.
pub fn default_sel_brushes() -> [BrushParams; 2] {
    let eraser = ToolKind::Eraser.basic_preset();
    let pen = BrushParams {
        tool: ToolKind::Pencil,
        ..eraser.clone()
    };
    [pen, eraser]
}

/// SAI's tool shortcuts.
///
/// From SAI 2's default key list: N pencil, B airbrush, V brush, C water
/// color, E eraser. SAI gives X to both the marker and "swap colors"; sumi
/// keeps X for the colors, so the marker has no key.
pub fn tool_key(tool: ToolKind) -> Option<Key> {
    match tool {
        ToolKind::Pencil => Some(Key::N),
        ToolKind::Airbrush => Some(Key::B),
        ToolKind::Brush => Some(Key::V),
        ToolKind::Watercolor => Some(Key::C),
        ToolKind::Marker | ToolKind::Blur | ToolKind::Smudge => None,
        ToolKind::Eraser => Some(Key::E),
        ToolKind::Binary | ToolKind::PixelPen | ToolKind::BinaryEraser => None,
        ToolKind::Scatter | ToolKind::EffectPen => None,
    }
}
