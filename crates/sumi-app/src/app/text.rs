//! Inline canvas text editing, input ownership and placement gestures.
use super::*;
use crate::i18n::{tr, trf};
use crate::ui::{paint, theme::Metrics, widgets};
use egui::{Id, pos2};
use sumi_core::text::{TextLayer, TextRun, caret_positions, normalize_runs};

/// Whether `event` is the key that saves. Text input takes every key, but this
/// one has to get through: a Ctrl+S that silently does nothing costs the
/// user their work later. Only with Ctrl, since a plain letter is text
/// whatever the key table says.
fn is_save_key(keymap: &crate::keymap::Keymap, event: &egui::Event) -> bool {
    let egui::Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return false;
    };
    (modifiers.ctrl || modifiers.command)
        && matches!(
            keymap.lookup(&crate::keymap::Chord::new(*key, *modifiers)),
            Some("File_Save" | "File_SaveAs")
        )
}

#[derive(Clone, PartialEq)]
pub struct TextOptions {
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub vertical: bool,
    /// SAI's TxCtl_Hint "将轮廓对齐到像素边界" (layer-wide, like vertical).
    pub hinted: bool,
}

impl Default for TextOptions {
    fn default() -> Self {
        Self {
            font: "Microsoft YaHei".into(),
            size: 24.0,
            bold: false,
            italic: false,
            vertical: false,
            hinted: false,
        }
    }
}

/// Character offsets are Unicode scalar boundaries, never UTF-8 byte offsets.
pub struct TextEdit {
    runs: Vec<TextRun>,
    pub caret: usize,
    anchor: usize,
    options: TextOptions,
    layer: Option<LayerId>,
    original: Option<std::sync::Arc<TextLayer>>,
    above: LayerId,
    mask: bool,
    origin: [f64; 2],
    color: Color,
    /// The foreground color last seen, to notice the user picking another.
    seen_color: Color,
    key: u64,
    changed: bool,
    blink: Instant,
    preedit: String,
    preedit_cursor: usize,
    preview: Option<TextPreview>,
    /// Caret segments of the content they were laid out for.
    carets: Option<CaretCache>,
}

type CaretCache = (Vec<TextRun>, [bool; 2], std::sync::Arc<Vec<[[f64; 2]; 2]>>);

struct TextPreview {
    doc: Document,
    tiles: TileTextures,
    carets: Vec<[[f64; 2]; 2]>,
}

fn byte_at(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(i, _)| i)
}

impl TextEdit {
    pub(crate) fn plain_text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    fn len(&self) -> usize {
        self.runs.iter().map(|r| r.text.chars().count()).sum()
    }

    fn is_empty(&self) -> bool {
        self.runs.iter().all(|r| r.text.is_empty())
    }

    fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn style_at(&self, index: usize) -> TextRun {
        let mut offset = 0;
        for run in &self.runs {
            offset += run.text.chars().count();
            if index < offset {
                let mut style = run.clone();
                style.text.clear();
                return style;
            }
        }
        TextRun {
            text: String::new(),
            font: self.options.font.clone(),
            size: self.options.size,
            color: self.color,
            bold: self.options.bold,
            italic: self.options.italic,
        }
    }

    /// The tool settings supply the style for newly typed characters, as in SAI 2.
    /// They follow the character before the caret whenever the caret moves
    /// (`App::follow_text_style`), so a change made in the panel without a
    /// selection lasts for what is typed next, until the caret moves.
    fn insertion_style(&self) -> TextRun {
        TextRun {
            text: String::new(),
            font: self.options.font.clone(),
            size: self.options.size,
            color: self.color,
            bold: self.options.bold,
            italic: self.options.italic,
        }
    }

    /// Change the style of a range of characters; whether anything changed.
    fn restyle(&mut self, range: std::ops::Range<usize>, f: impl Fn(&mut TextRun)) -> bool {
        let before = self.runs.clone();
        let mut selected = self.slice(range.clone());
        selected.iter_mut().for_each(f);
        let mut runs = self.slice(0..range.start);
        runs.extend(selected);
        runs.extend(self.slice(range.end..self.len()));
        self.runs = normalize_runs(runs);
        self.runs != before
    }

    /// Caret segments for `layer` (this session's layout), laid out again
    /// only when the content changed: a repaint must not extract every
    /// glyph outline of a long text.
    fn carets(&mut self, layer: &TextLayer) -> std::sync::Arc<Vec<[[f64; 2]; 2]>> {
        let flags = [layer.vertical, layer.hinted()];
        if let Some((runs, cached, carets)) = &self.carets
            && *runs == layer.runs
            && *cached == flags
        {
            return carets.clone();
        }
        let carets = std::sync::Arc::new(caret_positions(layer));
        self.carets = Some((layer.runs.clone(), flags, carets.clone()));
        carets
    }

    fn slice(&self, range: std::ops::Range<usize>) -> Vec<TextRun> {
        let mut offset = 0;
        let mut runs = Vec::new();
        for run in &self.runs {
            let len = run.text.chars().count();
            let start = range.start.saturating_sub(offset).min(len);
            let end = range.end.saturating_sub(offset).min(len);
            if start < end {
                let mut part = run.clone();
                part.text = run.text[byte_at(&run.text, start)..byte_at(&run.text, end)].into();
                runs.push(part);
            }
            offset += len;
        }
        runs
    }

    fn replace_selection(&mut self, value: &str) {
        let range = self.selection();
        if !range.is_empty() || !value.is_empty() {
            let mut inserted = self.insertion_style();
            inserted.text = value.into();
            let mut runs = self.slice(0..range.start);
            runs.push(inserted);
            runs.extend(self.slice(range.end..self.len()));
            self.runs = normalize_runs(runs);
        }
        self.caret = range.start + value.chars().count();
        self.anchor = self.caret;
        self.preedit.clear();
        self.preview = None;
    }

    fn layout(&self) -> TextLayer {
        let mut layer = self
            .original
            .as_deref()
            .cloned()
            .unwrap_or_else(|| TextLayer::new(self.origin, self.insertion_style()));
        layer.runs = if self.is_empty() {
            vec![self.insertion_style()]
        } else {
            self.runs.clone()
        };
        layer.vertical = self.options.vertical;
        layer.set_hinted(self.options.hinted);
        layer
    }

    fn move_caret(&mut self, key: Key, shift: bool, whole: bool) {
        let chars: Vec<_> = self.plain_text().chars().collect();
        let start = chars[..self.caret]
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |i| i + 1);
        let end = chars[self.caret..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(chars.len(), |i| self.caret + i);
        let range = self.selection();
        let (previous, next, up, down) = if self.options.vertical {
            (
                Key::ArrowUp,
                Key::ArrowDown,
                Key::ArrowRight,
                Key::ArrowLeft,
            )
        } else {
            (
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::ArrowUp,
                Key::ArrowDown,
            )
        };
        let target = if key == Key::Home {
            if whole { 0 } else { start }
        } else if key == Key::End {
            if whole { chars.len() } else { end }
        } else if key == previous {
            if !shift && !range.is_empty() {
                range.start
            } else {
                self.caret.saturating_sub(1)
            }
        } else if key == next {
            if !shift && !range.is_empty() {
                range.end
            } else {
                (self.caret + 1).min(chars.len())
            }
        } else if key == up || key == down {
            // Choose the nearest advance in the adjacent logical line, in
            // canvas coordinates, so matrix/vertical layout stay consistent.
            let line = if key == up && start > 0 {
                let end = start - 1;
                let start = chars[..end]
                    .iter()
                    .rposition(|c| *c == '\n')
                    .map_or(0, |i| i + 1);
                Some(start..=end)
            } else if key == down && end < chars.len() {
                let start = end + 1;
                let end = chars[start..]
                    .iter()
                    .position(|c| *c == '\n')
                    .map_or(chars.len(), |i| start + i);
                Some(start..=end)
            } else {
                None
            };
            let carets = caret_positions(&self.layout());
            line.and_then(|line| {
                line.min_by(|&a, &b| {
                    let distance = |i: usize| {
                        let p = carets[i][0];
                        let q = carets[self.caret][0];
                        (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)
                    };
                    distance(a).total_cmp(&distance(b))
                })
            })
            .unwrap_or(self.caret)
        } else {
            self.caret
        };
        self.caret = target;
        if !shift {
            self.anchor = target;
        }
    }
}

pub struct TextDrag {
    layer: LayerId,
    from: Pos2,
    origin: [f64; 2],
    to: Pos2,
    key: u64,
    changed: bool,
}

pub(super) fn options_ui(
    ui: &mut egui::Ui,
    area: Rect,
    options: &mut TextOptions,
    fonts: &[widgets::DropItem],
    m: &Metrics,
) -> f32 {
    let s = m.scale;
    let x = area.left() + 6.0 * s;
    let w = area.width() - 12.0 * s;
    let mut y = area.top() + 4.0 * s;
    let selected = fonts
        .iter()
        .position(|f| matches!(f, widgets::DropItem::Text(name) if *name == options.font));
    if let Some(i) = widgets::combo(
        ui,
        paint::r(x, y, w, m.combo_h),
        ui.scope_id().with("text-font"),
        &options.font,
        fonts,
        selected,
        true,
        m,
    ) && let widgets::DropItem::Text(name) = &fonts[i]
    {
        options.font = name.clone();
    }
    y += m.combo_h + 6.0 * s;
    if let Some(v) = widgets::value_bar(
        ui,
        paint::r(x, y, w, 20.0 * s),
        ui.scope_id().with("text-size"),
        (options.size - 4.0) / 496.0,
        &trf(
            "大小 {size} px",
            &[("size", &format_args!("{:.0}", options.size))],
        ),
        true,
        m,
    ) {
        options.size = (4.0 + v * 496.0).round().clamp(4.0, 500.0);
    }
    y += 26.0 * s;
    for (label, value) in [
        (tr("粗体"), &mut options.bold),
        (tr("斜体"), &mut options.italic),
        (tr("竖排"), &mut options.vertical),
        (tr("将轮廓对齐到像素边界"), &mut options.hinted),
    ] {
        if widgets::check_box(
            ui,
            pos2(x, y),
            label,
            *value,
            true,
            ui.scope_id().with(label),
            m,
        )
        .0
        .clicked()
        {
            *value = !*value;
        }
        y += 22.0 * s;
    }
    y
}

impl App {
    pub fn begin_text(&mut self, c: Pos2, m: Modifiers) {
        if self.mcp_running() {
            return;
        }
        if let Some(mut edit) = self.text_edit.take() {
            let layer = edit.layout();
            if !(m.ctrl || m.command) && text_hit(&layer, c, self.view.zoom) {
                edit.caret = nearest_caret(&layer, c);
                if !m.shift {
                    edit.anchor = edit.caret;
                }
                edit.preedit.clear();
                edit.preview = None;
                edit.blink = Instant::now();
                self.follow_text_style(&mut edit);
                self.text_edit = Some(edit);
                return;
            }
            self.text_edit = Some(edit);
            self.finish_text(true);
            // An outside click commits; a second click starts another block.
            if !(m.ctrl || m.command) {
                return;
            }
        }
        let hit = self
            .doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()
            .and_then(|l| l.text.clone())
            .filter(|t| text_hit(t, c, self.view.zoom));
        // Existing text: the same rules as any other adjustment of the layer
        // (locks; hidden layers unless the preference allows them).
        if hit.is_some()
            && let Some(why) =
                self.adjustment_problem(self.doc.active_layer, m.ctrl || m.command, false)
        {
            self.status = why.into();
            return;
        }
        self.doc.text_seq += 1;
        if m.ctrl || m.command {
            if let Some(t) = hit {
                self.doc.drag = Some(Drag::Text(TextDrag {
                    layer: self.doc.active_layer,
                    from: c,
                    to: c,
                    origin: t.origin,
                    key: 0x5445_0000_0000_0000 | self.doc.text_seq,
                    changed: false,
                }));
            }
            return;
        }
        self.cancel_shortcut_holds();
        let mut options = self.text_defaults.clone();
        if let Some(t) = &hit {
            options.vertical = t.vertical;
            options.hinted = t.hinted();
            if let Some(r) = t.runs.iter().find(|r| !r.text.is_empty()) {
                options.font = r.font.clone();
                options.size = r.size;
                options.bold = r.bold;
                options.italic = r.italic;
            }
        }
        self.text_defaults = options.clone();
        let caret = hit.as_ref().map_or(0, |t| nearest_caret(t, c));
        let mut edit = TextEdit {
            runs: hit.as_ref().map_or_else(Vec::new, |t| t.runs.clone()),
            caret,
            anchor: caret,
            options,
            layer: hit.as_ref().map(|_| self.doc.active_layer),
            origin: hit
                .as_ref()
                .map_or([f64::from(c.x), f64::from(c.y)], |t| t.origin),
            color: self.color,
            seen_color: self.color,
            original: hit,
            above: self.doc.active_layer,
            mask: self.doc.edit_mask,
            key: 0x5449_0000_0000_0000 | self.doc.text_seq,
            changed: false,
            blink: Instant::now(),
            preedit: String::new(),
            preedit_cursor: 0,
            preview: None,
            carets: None,
        };
        self.follow_text_style(&mut edit);
        self.text_edit = Some(edit);
    }

    /// Called with the session temporarily taken, so apply/set_active cannot
    /// accidentally commit it. All mutations share one key, including AddText.
    fn sync_text_edit(&mut self, edit: &mut TextEdit) {
        if self.mcp_running() || (edit.layer.is_none() && edit.is_empty()) {
            return;
        }
        if !edit.changed {
            self.doc.editor.begin_history_batch();
            self.journal(Entry::BeginBatch);
        }
        let o = &edit.options;
        let hinted = o.hinted;
        let cmd = if let Some(layer) = edit.layer {
            Command::SetText {
                layer,
                runs: Some(edit.runs.clone()),
                text: None,
                font: None,
                size: None,
                color: None,
                bold: None,
                italic: None,
                vertical: Some(o.vertical),
                hinted: Some(o.hinted),
                x: None,
                y: None,
            }
        } else {
            Command::AddTextLayer {
                name: None,
                above: Some(edit.above),
                parent: None,
                x: edit.origin[0],
                y: edit.origin[1],
                text: edit.plain_text(),
                font: o.font.clone(),
                size: o.size,
                color: edit.color,
                bold: o.bold,
                italic: o.italic,
                vertical: o.vertical,
            }
        };
        if let Some(outcome) = self.apply_merging(cmd, edit.key) {
            edit.changed = true;
            if let Outcome::LayerAdded { layer } = outcome {
                edit.layer = Some(layer);
                self.set_active(layer, false);
                self.note_color_used();
                // add_text has no hint field; the flag follows in the same
                // merged step, so creating hinted text is still one undo.
                if hinted {
                    self.apply_merging(
                        Command::SetText {
                            layer,
                            runs: None,
                            text: None,
                            font: None,
                            size: None,
                            color: None,
                            bold: None,
                            italic: None,
                            vertical: None,
                            hinted: Some(true),
                            x: None,
                            y: None,
                        },
                        edit.key,
                    );
                }
            }
        } else {
            if !edit.changed {
                self.doc.editor.end_history_batch();
                self.journal(Entry::EndBatch);
            }
            // Locked layers and invalid commands leave the document unchanged.
            // Keep the buffer, attributes and scalar offsets in that same state.
            if let Some(t) = edit
                .layer
                .and_then(|id| self.doc.editor.document().layer(id).ok())
                .and_then(|l| l.text.as_ref())
            {
                edit.runs = t.runs.clone();
                edit.options.vertical = t.vertical;
                edit.options.hinted = t.hinted();
                if let Some(run) = t.runs.first() {
                    edit.options.font = run.font.clone();
                    edit.options.size = run.size;
                    edit.options.bold = run.bold;
                    edit.options.italic = run.italic;
                }
                self.text_defaults = edit.options.clone();
            } else {
                edit.runs.clear();
            }
            let len = edit.len();
            edit.caret = edit.caret.min(len);
            edit.anchor = edit.anchor.min(len);
        }
        self.follow_text_style(edit);
    }

    pub(crate) fn finish_text(&mut self, commit: bool) {
        let Some(mut edit) = self.text_edit.take() else {
            return;
        };
        if commit && !edit.preedit.is_empty() && !self.mcp_running() {
            let preedit = edit.preedit.clone();
            edit.replace_selection(&preedit);
            self.sync_text_edit(&mut edit);
        }
        if edit.changed {
            if !commit || (edit.original.is_none() && edit.is_empty()) {
                // Roll back before ending the batch: even a full history must
                // retain all steps that preceded this cancelled edit.
                match self.doc.editor.undo() {
                    Ok(_) => {
                        self.journal(Entry::Undo);
                        self.doc.editor.clear_redo();
                        self.journal(Entry::ClearRedo);
                        self.set_active(edit.above, edit.mask);
                    }
                    Err(e) => self.status = format!("⚠ {}", crate::i18n::error_text(&e)),
                }
            }
            self.doc.editor.end_history_batch();
            self.journal(Entry::EndBatch);
            self.doc.fix_active_layer(&[]);
        }
    }

    pub(super) fn text_options_changed(&mut self) {
        if self.mcp_running() {
            return;
        }
        if let Some(mut edit) = self.text_edit.take() {
            if edit.options != self.text_defaults {
                // Like SAI: a panel change restyles the selected characters;
                // without a selection the text stays as it is and the new
                // settings apply to what is typed next. Vertical writing
                // belongs to the whole layer. Only the attributes the user
                // changed are applied, so mixed ones survive.
                let (old, new) = (edit.options.clone(), self.text_defaults.clone());
                let range = edit.selection();
                let restyled = !range.is_empty()
                    && edit.restyle(range, |run| {
                        if old.font != new.font {
                            run.font = new.font.clone();
                        }
                        if old.size != new.size {
                            run.size = new.size;
                        }
                        if old.bold != new.bold {
                            run.bold = new.bold;
                        }
                        if old.italic != new.italic {
                            run.italic = new.italic;
                        }
                    });
                edit.options = new;
                edit.preview = None;
                edit.blink = Instant::now();
                if restyled
                    || edit.options.vertical != old.vertical
                    || edit.options.hinted != old.hinted
                {
                    self.sync_text_edit(&mut edit);
                }
            }
            self.text_edit = Some(edit);
        }
    }

    /// When the caret moves, the tool adopts the preceding character's style,
    /// using the first selected character for a selection or the first character
    /// at the start of the text, as in SAI 2. Sumi keeps the text colour in
    /// the session and leaves the foreground colour alone.
    fn follow_text_style(&mut self, edit: &mut TextEdit) {
        if !edit.is_empty() {
            let range = edit.selection();
            let run = edit.style_at(if range.is_empty() {
                edit.caret.saturating_sub(1)
            } else {
                range.start
            });
            edit.options.font = run.font;
            edit.options.size = run.size;
            edit.options.bold = run.bold;
            edit.options.italic = run.italic;
            edit.color = run.color;
        }
        // Update both the display and its baseline, never generating an edit.
        self.text_defaults = edit.options.clone();
    }

    fn copy_text(&mut self, ctx: &egui::Context, text: String) {
        if self.selftest.is_some() {
            self.text_clip_probe = Some(text);
        } else {
            ctx.copy_text(text);
        }
    }

    /// Exercise both focus handoff timings with a real egui TextEdit.
    pub(crate) fn selftest_text_focus(&mut self, during_paint: bool) {
        let ctx = egui::Context::default();
        let id = Id::unique("selftest-other-text-input");
        let mut value = String::new();
        // Let the window's initial sizing pass finish before testing input.
        ctx.run_pass(Default::default(), |ctx| {
            egui::Window::new("text focus selftest").show(ctx, |ui| {
                ui.add(egui::TextEdit::singleline(&mut value).id(id))
                    .request_focus();
            });
        })
        .drop_without_applying_deltas();
        ctx.run_pass(Default::default(), |ctx| {
            egui::Window::new("text focus selftest").show(ctx, |ui| {
                ui.input_mut(|i| i.events.push(egui::Event::Text("other input".into())));
                if !during_paint {
                    crate::selftest::check(
                        "Text input yields events to the focused TextEdit",
                        !self.text_input(ctx),
                        "",
                    );
                }
                ui.add(egui::TextEdit::singleline(&mut value).id(id));
                if during_paint {
                    self.paint_text_edit(ui, self.canvas_area);
                }
                crate::selftest::check(
                    if during_paint {
                        "Text paint commits without stealing TextEdit focus"
                    } else {
                        "Text input commits without stealing TextEdit focus"
                    },
                    self.text_edit.is_none()
                        && ui.memory(|m| m.has_focus(id))
                        && value == "other input",
                    format!(
                        "editing={} focused={:?} expected={id:?} value={value}",
                        self.text_edit.is_some(),
                        ui.memory(|m| m.focused()),
                    ),
                );
            });
        })
        .drop_without_applying_deltas();
    }

    /// Drain keyboard events before menus, tool shortcuts or other widgets.
    pub(super) fn text_input(&mut self, ctx: &egui::Context) -> bool {
        if ctx.memory(|m| m.focused().is_some_and(|id| id != text_id())) {
            self.finish_text(true);
            return false;
        }
        self.text_options_changed();
        let Some(mut edit) = self.text_edit.take() else {
            ctx.memory_mut(|m| {
                if m.has_focus(text_id()) {
                    m.surrender_focus(text_id());
                    m.interrupt_ime();
                }
            });
            return false;
        };
        if self.mcp_running() {
            self.text_edit = Some(edit);
            self.finish_text(true);
            return true;
        }
        if self.color != edit.seen_color {
            // A new foreground color: for the selection, and for typing.
            edit.seen_color = self.color;
            edit.color = self.color;
            let (range, color) = (edit.selection(), self.color);
            if !range.is_empty() && edit.restyle(range, |run| run.color = color) {
                edit.preview = None;
                self.sync_text_edit(&mut edit);
            }
        }
        focus_text(ctx);
        let composing = !edit.preedit.is_empty();
        let mut save = false;
        let events = ctx.input_mut(|i| {
            let mut events = Vec::new();
            i.events.retain(|event| {
                if !composing && is_save_key(&self.keymap, event) {
                    save = true;
                    true
                } else if matches!(
                    event,
                    egui::Event::Text(_)
                        | egui::Event::Ime(_)
                        | egui::Event::Key { .. }
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                ) {
                    events.push(event.clone());
                    false
                } else {
                    true
                }
            });
            events
        });
        let mut finish = None;
        for event in events {
            if finish.is_some() {
                break;
            }
            let before = edit.runs.clone();
            let at = (edit.caret, edit.anchor);
            match event {
                egui::Event::Text(value) if edit.preedit.is_empty() => {
                    edit.replace_selection(&value)
                }
                egui::Event::Paste(value) => {
                    edit.replace_selection(&value.replace("\r\n", "\n").replace('\r', "\n"))
                }
                egui::Event::Copy | egui::Event::Cut => {
                    let range = edit.selection();
                    if !range.is_empty() {
                        self.copy_text(
                            ctx,
                            edit.slice(range).iter().map(|r| r.text.as_str()).collect(),
                        );
                        if matches!(event, egui::Event::Cut) {
                            edit.replace_selection("");
                        }
                    }
                }
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text,
                    active_range_chars,
                }) => {
                    edit.preedit_cursor =
                        active_range_chars.map_or_else(|| text.chars().count(), |r| r.end);
                    edit.preedit = text;
                }
                egui::Event::Ime(egui::ImeEvent::Commit(value)) => {
                    if !value.is_empty() {
                        edit.replace_selection(&value);
                    }
                    edit.preedit.clear();
                }
                egui::Event::Ime(egui::ImeEvent::DeleteSurrounding {
                    before_chars,
                    after_chars,
                }) => {
                    edit.anchor = edit.caret.saturating_sub(before_chars);
                    edit.caret = (edit.caret + after_chars).min(edit.len());
                    edit.replace_selection("");
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let command = modifiers.ctrl || modifiers.command;
                    if key == Key::Escape {
                        finish = Some(false);
                    } else if key == Key::Enter && command {
                        finish = Some(true);
                    } else if !edit.preedit.is_empty() { /* Navigation belongs to the IME. */
                    } else if key == Key::A && command {
                        edit.anchor = 0;
                        edit.caret = edit.len();
                    } else if matches!(
                        key,
                        Key::ArrowLeft
                            | Key::ArrowRight
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::Home
                            | Key::End
                    ) {
                        edit.move_caret(key, modifiers.shift, command);
                    } else if key == Key::Enter {
                        edit.replace_selection("\n");
                    } else if key == Key::Backspace || key == Key::Delete {
                        if edit.selection().is_empty() {
                            if key == Key::Backspace {
                                edit.anchor = edit.caret.saturating_sub(1);
                            } else {
                                edit.anchor = (edit.caret + 1).min(edit.len());
                            }
                        }
                        edit.replace_selection("");
                    }
                }
                _ => {}
            }
            edit.blink = Instant::now();
            edit.preview = None;
            let edited = edit.runs != before;
            if edited {
                self.sync_text_edit(&mut edit);
            }
            // Not on every key event: a modifier or a key release must not
            // throw away settings chosen for the next characters.
            if edited || at != (edit.caret, edit.anchor) {
                self.follow_text_style(&mut edit);
            }
        }
        self.text_edit = Some(edit);
        if save {
            finish = finish.or(Some(true));
        }
        if let Some(commit) = finish {
            self.finish_text(commit);
            ctx.memory_mut(|m| {
                m.surrender_focus(text_id());
                m.interrupt_ime();
            });
        }
        // the key that saves is still among the events, for the shortcuts
        !save
    }

    pub(super) fn paint_text_edit(&mut self, ui: &egui::Ui, area: Rect) {
        let ctx = ui.ctx();
        // Another widget may have taken focus since text_input this frame.
        if ctx.memory(|m| m.focused().is_some_and(|id| id != text_id())) {
            self.finish_text(true);
            return;
        }
        let Some(edit) = &mut self.text_edit else {
            return;
        };
        let painter = ui.painter_at(area);
        // Register a focusable widget each frame, like TextEdit, so egui keeps
        // IME ownership alive even when there is no pointer over the canvas.
        ui.interact(area, text_id(), Sense::focusable_noninteractive());
        focus_text(ctx);
        let layer = edit.layout();
        let carets = edit.carets(&layer);
        let screen = |p: [f64; 2]| self.view.to_screen(area, pos2(p[0] as f32, p[1] as f32));
        let chars: Vec<_> = edit.plain_text().chars().collect();
        for i in edit.selection() {
            let a = carets[i];
            let b = if chars[i] == '\n' {
                // Give the newline a small visible cell without spanning lines.
                let next = text_advance(&layer, f64::from(edit.style_at(i).size) * 0.3);
                a.map(|p| [p[0] + next[0], p[1] + next[1]])
            } else {
                carets[i + 1]
            };
            painter.add(egui::Shape::convex_polygon(
                vec![screen(a[0]), screen(b[0]), screen(b[1]), screen(a[1])],
                Color32::from_rgba_unmultiplied(50, 125, 255, 90),
                Stroke::NONE,
            ));
        }
        let mut caret = carets[edit.caret];
        if !edit.preedit.is_empty() {
            if edit.preview.is_none() {
                let mut preedit = layer.clone();
                preedit.origin = carets[edit.selection().start][0];
                preedit.runs = vec![TextRun {
                    text: edit.preedit.clone(),
                    ..edit.insertion_style()
                }];
                let source = self.doc.editor.document();
                if let Ok(mut doc) = Document::new(source.width, source.height, None) {
                    doc.layers[0].tiles =
                        sumi_core::text::render(&preedit, (source.width, source.height));
                    let keys: Vec<_> = doc.layers[0].tiles.keys().copied().collect();
                    let mut tiles = TileTextures::default();
                    tiles.refresh(ctx, &doc, keys, None);
                    edit.preview = Some(TextPreview {
                        doc,
                        tiles,
                        carets: caret_positions(&preedit),
                    });
                }
            }
            if let Some(preview) = &edit.preview {
                if let (Some(a), Some(b)) = (preview.carets.first(), preview.carets.last()) {
                    painter.add(egui::Shape::convex_polygon(
                        vec![screen(a[0]), screen(b[0]), screen(b[1]), screen(a[1])],
                        Color32::from_white_alpha(204),
                        Stroke::NONE,
                    ));
                }
                preview
                    .tiles
                    .paint_tiles(&painter, area, &self.view, &preview.doc);
                for pair in preview.carets.windows(2) {
                    painter.line_segment(
                        [screen(pair[0][1]), screen(pair[1][1])],
                        Stroke::new(1.0, Color32::BLACK),
                    );
                }
                caret = preview.carets[edit.preedit_cursor.min(preview.carets.len() - 1)];
            }
        }
        let segment = caret.map(screen);
        let pixel = 1.0 / ctx.pixels_per_point();
        if (edit.blink.elapsed().as_millis() / 500).is_multiple_of(2) {
            painter.line_segment(segment, Stroke::new(3.0 * pixel, Color32::WHITE));
            painter.line_segment(segment, Stroke::new(pixel, Color32::BLACK));
        }
        ctx.request_repaint_after(Duration::from_millis(
            500 - (edit.blink.elapsed().as_millis() % 500) as u64,
        ));
        if ctx.memory(|m| m.owns_ime_events(text_id())) {
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect: area,
                    cursor_rect: Rect::from_two_pos(segment[0], segment[1]).expand(0.5),
                    should_interrupt_composition: false,
                })
            });
        }
    }

    pub(super) fn drag_text(&mut self, c: Pos2) -> bool {
        let Some(mut d) = self.doc.drag.take_text_drag() else {
            return false;
        };
        if c != d.to {
            let delta = c - d.from;
            d.changed |= self
                .apply_merging(
                    Command::SetText {
                        layer: d.layer,
                        runs: None,
                        text: None,
                        font: None,
                        size: None,
                        color: None,
                        bold: None,
                        italic: None,
                        vertical: None,
                        hinted: None,
                        x: Some(d.origin[0] + f64::from(delta.x)),
                        y: Some(d.origin[1] + f64::from(delta.y)),
                    },
                    d.key,
                )
                .is_some();
            d.to = c;
        }
        self.doc.drag = Some(Drag::Text(d));
        true
    }

    pub(super) fn cancel_text_drag(&mut self) {
        if let Some(d) = self.doc.drag.take_text_drag()
            && d.changed
        {
            self.undo();
        }
    }
}

fn text_id() -> Id {
    Id::unique("canvas-text-input")
}

fn focus_text(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if !m.has_focus(text_id()) {
            m.request_focus(text_id());
        }
        // These keys belong to the inline editor, not egui focus navigation.
        m.set_focus_lock_filter(
            text_id(),
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                tab: true,
                escape: true,
            },
        );
    });
}

fn text_advance(layer: &TextLayer, size: f64) -> [f64; 2] {
    let [a, b, c, d] = layer.matrix;
    if layer.vertical {
        [c * size, d * size]
    } else {
        [a * size, b * size]
    }
}

fn nearest_caret(layer: &TextLayer, point: Pos2) -> usize {
    caret_positions(layer)
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| caret_distance(a, point).total_cmp(&caret_distance(b, point)))
        .map_or(0, |(i, _)| i)
}

fn caret_distance(caret: &[[f64; 2]; 2], point: Pos2) -> f32 {
    let [a, b] = caret.map(|p| pos2(p[0] as f32, p[1] as f32));
    let delta = b - a;
    let t = ((point - a).dot(delta) / delta.length_sq().max(f32::EPSILON)).clamp(0.0, 1.0);
    point.distance_sq(a + delta * t)
}

fn text_hit(layer: &TextLayer, point: Pos2, zoom: f32) -> bool {
    let carets = caret_positions(layer);
    let mut bounds = Rect::from_points(
        &carets
            .iter()
            .flatten()
            .map(|p| pos2(p[0] as f32, p[1] as f32))
            .collect::<Vec<_>>(),
    );
    if let Some(b) = sumi_core::text::bounds(layer) {
        bounds = bounds.union(Rect::from_min_max(
            pos2(b[0] as f32, b[1] as f32),
            pos2(b[2] as f32, b[3] as f32),
        ));
    }
    bounds.expand(4.0 / zoom).contains(point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_save_keys_get_past_text_input() {
        let keymap = crate::keymap::Keymap::defaults();
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        assert!(is_save_key(&keymap, &key(Key::S, ctrl)));
        assert!(is_save_key(&keymap, &key(Key::S, ctrl | Modifiers::SHIFT)));
        assert!(!is_save_key(&keymap, &key(Key::S, Modifiers::NONE)));
        assert!(!is_save_key(&keymap, &key(Key::A, ctrl)));
        assert!(!is_save_key(&keymap, &egui::Event::Text("s".into())));
    }
}
