//! 其他 → 快捷键设置: the key table of SAI's commands and tools. Click a
//! row, then press the new keys. SAI silently takes a key from its other
//! command; sumi first names that command and takes the key only when the
//! same key is pressed again or 替换 is clicked. 追加按键 adds a key instead
//! of replacing, keys sumi keeps for itself are refused, and conflicting rows
//! are marked (只显示冲突 lists just them). 清除 / 恢复默认 act on the chosen
//! row, 全部恢复默认 on all; OK saves `keys.json`, 取消 throws the changes away.

use std::collections::BTreeMap;

use eframe::egui::{self, Color32, Id, Key, Sense, pos2, vec2};

use super::App;
use crate::i18n::{tr, trf};
use crate::keymap::{Chord, Keymap, actions};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, px, r};
use crate::ui::theme as t;
use crate::ui::widgets;

fn idle_note() -> &'static str {
    tr("按键查看分配，或单击动作后按键更改（Esc 取消）")
}

const CONFLICT_RED: Color32 = Color32::from_rgb(0xc0, 0x20, 0x20);

fn section(id: &str) -> &'static str {
    match id.split_once('_').map(|p| p.0) {
        Some("File") => "文件",               // i18n: key
        Some("View") => "视图",               // i18n: key
        Some("Window") => "窗口",             // i18n: key
        Some("Edit") => "编辑",               // i18n: key
        Some("Brush") => "画笔",              // i18n: key
        Some("Tool") => "工具",               // i18n: key
        Some("ToolGroup") => "工具组",        // i18n: key
        Some("Color") => "颜色",              // i18n: key
        Some("Selection") => "选择",          // i18n: key
        Some("Layer") => "图层",              // i18n: key
        Some("FltColor") => "滤镜",           // i18n: key
        Some("EffColor") => "特殊效果的显色", // i18n: key
        Some("Ruler" | "Pers") => "尺子",     // i18n: key
        _ => "自定义工具",                    // i18n: key
    }
}

pub(crate) enum ReservedKey {
    Space,
    CtrlTab,
}

impl std::fmt::Display for ReservedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Space => tr("空格键固定用于拖动平移、旋转和缩放视图"),
            Self::CtrlTab => tr("带 Ctrl 的 Tab 组合固定用于切换画布"),
        })
    }
}

/// Keys the window handles before the key table, so a binding could never
/// run. Esc is the editor's own cancel key and never reaches this check.
pub(crate) fn reserved(chord: &Chord) -> Option<ReservedKey> {
    match chord.key.as_str() {
        "Space" => Some(ReservedKey::Space),
        "Tab" if chord.ctrl => Some(ReservedKey::CtrlTab),
        _ => None,
    }
}

fn chord_list(chords: &[Chord]) -> String {
    let Some((first, rest)) = chords.split_first() else {
        return String::new();
    };
    let mut list = first.label();
    for chord in rest {
        list.push_str(&trf("，{key}", &[("key", &chord.label())]));
    }
    list
}

/// A key the user pressed for a row while other rows still own it.
struct Pending {
    row: usize,
    chord: Chord,
    owners: Vec<usize>,
    append: bool,
}

/// The dialog's state: a working copy of the table.
pub struct KeysDialog {
    map: Keymap,
    /// The chosen row (index into the dialog rows), waiting for keys.
    chosen: Option<usize>,
    rows: Vec<(String, String)>,
    /// Custom tools only answer inside their own grid category, so two of
    /// different categories may share a key; `None` = a global command.
    groups: Vec<Option<u8>>,
    sections: Vec<(&'static str, Vec<usize>)>,
    collapsed: std::collections::HashSet<&'static str>,
    selected_key: Option<Chord>,
    scroll: f32,
    note: String,
    /// The next key is added to the chosen row instead of replacing its keys.
    append: bool,
    pending: Option<Pending>,
    only_conflicts: bool,
}

impl KeysDialog {
    fn cancel_hidden_choice(&mut self) {
        if let Some(i) = self.chosen
            && (self.collapsed.contains(section(&self.rows[i].0))
                || (self.only_conflicts
                    && !self.conflicts().iter().any(|(_, rows)| rows.contains(&i))))
        {
            self.chosen = None;
            self.pending = None;
            self.append = false;
            self.note = idle_note().into();
        }
    }

    fn reveal_key(&mut self, enabled: bool) {
        self.collapsed.clear();
        if enabled && let Some(key) = &self.selected_key {
            for (name, rows) in &self.sections {
                if !rows
                    .iter()
                    .any(|&i| self.map.get(&self.rows[i].0).contains(key))
                {
                    self.collapsed.insert(*name);
                }
            }
        }
        self.cancel_hidden_choice();
        self.scroll = 0.;
    }
    pub(crate) fn collapsed_sections(&self) -> usize {
        self.collapsed.len()
    }
    /// Self-test view: the working table and whether a move awaits confirmation.
    pub(crate) fn working(&self) -> (&Keymap, bool) {
        (&self.map, self.pending.is_some())
    }

    /// Whether rows `a` and `b` would answer the same key in one context.
    fn clashes(&self, a: usize, b: usize) -> bool {
        a != b
            && match (self.groups[a], self.groups[b]) {
                (Some(x), Some(y)) => x == y,
                _ => true,
            }
    }

    /// The other rows that own `chord` where `row` would also answer it.
    fn owners(&self, row: usize, chord: &Chord) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&j| self.clashes(row, j) && self.map.get(&self.rows[j].0).contains(chord))
            .collect()
    }

    /// Conflicting keys, each with the rows that compete for it.
    pub(crate) fn conflicts(&self) -> Vec<(Chord, Vec<usize>)> {
        let mut by_key: BTreeMap<Chord, Vec<usize>> = BTreeMap::new();
        for (i, (id, _)) in self.rows.iter().enumerate() {
            for chord in self.map.get(id) {
                if chord.egui_key().is_some() {
                    by_key.entry(chord.clone()).or_default().push(i);
                }
            }
        }
        by_key
            .into_iter()
            .filter_map(|(chord, rows)| {
                let clashing: Vec<usize> = rows
                    .iter()
                    .copied()
                    .filter(|&a| rows.iter().any(|&b| self.clashes(a, b)))
                    .collect();
                (!clashing.is_empty()).then_some((chord, clashing))
            })
            .collect()
    }

    fn names(&self, rows: &[usize]) -> String {
        let Some((&first, rest)) = rows.split_first() else {
            return String::new();
        };
        let mut names = trf("“{name}”", &[("name", &self.rows[first].1)]);
        for &row in rest {
            names.push_str(&trf("、“{name}”", &[("name", &self.rows[row].1)]));
        }
        names
    }

    /// Give `chord` to `row`, taking it from `from` (which must be the
    /// clashing owners; owners in other tool categories keep it).
    fn bind(&mut self, row: usize, chord: Chord, append: bool, from: &[usize]) {
        for &j in from {
            let id = self.rows[j].0.clone();
            let rest = self
                .map
                .get(&id)
                .iter()
                .filter(|c| **c != chord)
                .cloned()
                .collect();
            self.map.assign(&id, rest);
        }
        let id = self.rows[row].0.clone();
        let keys = if append {
            let mut keys = self.map.get(&id).to_vec();
            keys.push(chord.clone());
            keys
        } else {
            vec![chord.clone()]
        };
        self.map.assign(&id, keys);
        let label = &self.rows[row].1;
        let binding = format!("{label} = {}", chord_list(self.map.get(&id)));
        self.note = if from.is_empty() {
            binding
        } else {
            trf(
                "{binding}（已从{owners}移至此处）",
                &[("binding", &binding), ("owners", &self.names(from))],
            )
        };
        self.chosen = None;
        self.pending = None;
        self.append = false;
    }

    /// A key pressed while `row` is chosen.
    pub(crate) fn press_for_row(&mut self, row: usize, chord: Chord) {
        if let Some(why) = reserved(&chord) {
            let key = chord.label();
            self.note = match why {
                ReservedKey::Space => trf(
                    "{key} 无法分配：空格键固定用于拖动平移、旋转和缩放视图。请选择其他键（Esc 取消）",
                    &[("key", &key)],
                ),
                ReservedKey::CtrlTab => trf(
                    "{key} 无法分配：带 Ctrl 的 Tab 组合固定用于切换画布。请选择其他键（Esc 取消）",
                    &[("key", &key)],
                ),
            };
            self.pending = None;
            return;
        }
        // The same key again confirms the move (SAI's behaviour, one step later).
        if let Some(p) = self.pending.take()
            && p.row == row
            && p.chord == chord
        {
            let owners = p.owners;
            self.bind(row, chord, p.append, &owners);
            return;
        }
        let append = self.append;
        let owners = self.owners(row, &chord);
        if owners.is_empty() {
            self.bind(row, chord, append, &[]);
            return;
        }
        self.note = trf(
            "{key} 已分配给{owners}。再次按下 {key}、按 Enter 或单击“替换”可移至此处；按其他键可另选，按 Esc 取消",
            &[("key", &chord.label()), ("owners", &self.names(&owners))],
        );
        self.pending = Some(Pending {
            row,
            chord,
            owners,
            append,
        });
    }

    fn toggle_only_conflicts(&mut self) {
        self.only_conflicts = !self.only_conflicts;
        self.collapsed.clear();
        self.cancel_hidden_choice();
        self.scroll = 0.;
    }

    fn confirm_pending(&mut self) {
        if let Some(p) = self.pending.take() {
            self.bind(p.row, p.chord, p.append, &p.owners);
        }
    }
}

impl App {
    pub fn open_keys_dialog(&mut self) {
        use super::tools_store::ToolCategory;
        let groups: Vec<Option<u8>> = std::iter::repeat_n(None, actions().len())
            .chain(self.custom_tools.iter().map(|c| Some(c.category() as u8)))
            .collect();
        let rows: Vec<_> = actions()
            .iter()
            .map(|a| (a.id.to_owned(), a.text.to_string()))
            .chain(self.custom_tools.iter().map(|c| {
                let args: &[(&str, &dyn std::fmt::Display)] = &[
                    ("set", &(c.set + 1)),
                    ("cell", &(c.cell + 1)),
                    ("name", &c.display_name()),
                ];
                let label = match c.category() {
                    ToolCategory::Raster => trf("栅格 · 第{set}组 第{cell}格 · {name}", args),
                    ToolCategory::Pen => trf("线稿 · 第{set}组 第{cell}格 · {name}", args),
                    ToolCategory::Shape => trf("形状 · 第{set}组 第{cell}格 · {name}", args),
                };
                (c.action_id(), label)
            }))
            .collect();
        let mut sections = Vec::<(&str, Vec<usize>)>::new();
        for (i, (id, _)) in rows.iter().enumerate() {
            let name = section(id);
            if let Some((_, list)) = sections.iter_mut().find(|s| s.0 == name) {
                list.push(i);
            } else {
                sections.push((name, vec![i]));
            }
        }
        let scroll = self
            .tool
            .custom()
            .and_then(|i| {
                let target = actions().len() + i;
                sections
                    .iter()
                    .flat_map(|(_, list)| {
                        std::iter::once(None).chain(list.iter().copied().map(Some))
                    })
                    .position(|i| i == Some(target))
            })
            .unwrap_or(0) as f32
            * (20. * self.metrics.scale).round();
        self.keys_dlg = Some(KeysDialog {
            map: self.keymap.clone(),
            chosen: None,
            rows,
            groups,
            sections,
            collapsed: Default::default(),
            selected_key: None,
            scroll,
            note: idle_note().into(),
            append: false,
            pending: None,
            only_conflicts: false,
        });
    }

    pub fn keys_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.keys_dlg.take() else {
            return;
        };
        let answer = d.show(ctx, &self.metrics, &mut self.collapse_unassigned);
        match answer {
            Some(Answer::Ok) => {
                self.keymap = d.map;
                self.status = match self.keymap.save(&Keymap::path()) {
                    Ok(()) => tr("已保存快捷键设置").into(),
                    Err(e) => trf(
                        "⚠ 无法保存快捷键设置：{error}",
                        &[("error", &crate::i18n::error_text(&e))],
                    ),
                };
            }
            Some(Answer::Cancel) => {}
            None => self.keys_dlg = Some(d),
        }
    }
}

fn button_labels() -> [&'static str; 4] {
    [
        tr("追加按键"),
        tr("清除"),
        tr("恢复默认"),
        tr("全部恢复默认"),
    ]
}

impl KeysDialog {
    // Capture the first fresh key before dlg::show can turn Enter or Esc
    // into a dialog answer. With no chosen row those two keys pass through.
    fn capture_key(&mut self, ctx: &egui::Context, collapse: bool) {
        let press = ctx.input(|i| i.events.iter().find_map(dlg::fresh_key_press));
        if let (Some(row), Some((key, mods))) = (self.chosen, press) {
            ctx.input_mut(|i| i.consume_key(mods, key));
            if key == Key::Escape {
                self.chosen = None;
                self.pending = None;
                self.append = false;
                self.note = tr("已取消").into();
            } else if key == Key::Enter && self.pending.is_some() {
                // Enter answers the warning like 替换.
                self.confirm_pending();
            } else {
                self.press_for_row(row, Chord::new(key, mods));
            }
        } else if let Some((key, mods)) = press
            && !matches!(key, Key::Escape | Key::Enter)
        {
            ctx.input_mut(|i| i.consume_key(mods, key));
            let chord = Chord::new(key, mods);
            self.note = trf(
                "已选择 {key}，单击动作可更改绑定",
                &[("key", &chord.label())],
            );
            self.selected_key = Some(chord);
            self.reveal_key(collapse);
        }
    }

    fn status_note(&self, conflicts: usize) -> String {
        if conflicts == 0 {
            self.note.clone()
        } else {
            trf(
                "{note}（{count} 个按键冲突）",
                &[("note", &self.note), ("count", &conflicts)],
            )
        }
    }

    fn show(&mut self, ctx: &egui::Context, m: &t::Metrics, collapse: &mut bool) -> Option<Answer> {
        self.capture_key(ctx, *collapse);
        // Freeze conflict membership before any rows or buttons can change
        // assignments. The footer uses the same count but the latest note.
        let conflicts = self.conflicts();
        let mut in_conflict = vec![false; self.rows.len()];
        for (_, rows) in &conflicts {
            for &i in rows {
                in_conflict[i] = true;
            }
        }
        if self.only_conflicts && conflicts.is_empty() {
            self.only_conflicts = false;
        }
        let note = self.status_note(conflicts.len());
        let width = dialog_width(ctx, m, &note);
        dlg::show(
            ctx,
            "sumi-keys",
            tr("快捷键设置"),
            vec2(width, 520.0),
            true,
            m,
            |ui, c| {
                let list = list_frame(ui, c, m, &note);
                self.key_list(ui, list, m, &in_conflict);
                controls(self, ui, c, list.max.y, m, collapse, conflicts.len());
                dlg::ok_cancel(ui, c, m)
            },
        )
    }

    fn visible_rows(&self, in_conflict: &[bool]) -> Vec<(&'static str, Option<usize>)> {
        let mut visible = Vec::new();
        for (name, rows) in &self.sections {
            let rows: Vec<usize> = rows
                .iter()
                .copied()
                .filter(|&i| !self.only_conflicts || in_conflict[i])
                .collect();
            if rows.is_empty() {
                continue;
            }
            visible.push((*name, None));
            if !self.collapsed.contains(name) {
                visible.extend(rows.into_iter().map(|i| (*name, Some(i))));
            }
        }
        visible
    }

    fn key_list(
        &mut self,
        ui: &mut egui::Ui,
        list: egui::Rect,
        m: &t::Metrics,
        in_conflict: &[bool],
    ) {
        let q = |v: f32| (v * m.scale).round();
        let row_h = q(20.0);
        let sb = r(
            list.max.x - 2.0 - m.scroll_w,
            list.min.y + 2.0,
            m.scroll_w,
            list.height() - 4.0,
        );
        // A collapse updates the draft immediately but cannot shift the
        // remaining hit targets until the next frame.
        let visible = self.visible_rows(in_conflict);
        let total = visible.len() as f32 * row_h;
        let page = list.height() - 4.0;
        let max = (total - page).max(0.0);
        if ui.rect_contains_pointer(list) {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        if let Some(v) = widgets::scroll_bar(
            ui,
            sb,
            Id::unique("sumi-keys-sb"),
            true,
            total,
            page,
            self.scroll,
        ) {
            self.scroll = v;
        }
        self.scroll = self.scroll.clamp(0.0, max);
        let inner = egui::Rect::from_min_max(
            pos2(list.min.x + 2.0, list.min.y + 2.0),
            pos2(sb.min.x - 1.0, list.max.y - 2.0),
        );
        let p = ui.painter().with_clip_rect(inner);
        let key_x = inner.min.x + inner.width() * 0.62;
        let defaults = Keymap::defaults();
        let style = KeyRow {
            painter: &p,
            inner,
            key_x,
            m,
            defaults: &defaults,
        };
        for (slot, (name, index)) in visible.into_iter().enumerate() {
            let y = inner.min.y + slot as f32 * row_h - self.scroll;
            if y + row_h < inner.min.y || y > inner.max.y {
                continue;
            }
            let row = r(inner.min.x, y, inner.width(), row_h);
            if let Some(i) = index {
                self.binding_row(ui, row, i, in_conflict[i], &style);
            } else {
                self.section_row(ui, row, inner, name, &p, m);
            }
        }
        px(
            ui.painter(),
            key_x - q(6.0),
            inner.min.y,
            1.0,
            inner.height(),
            t::SEPARATOR,
        );
    }

    fn section_row(
        &mut self,
        ui: &egui::Ui,
        row: egui::Rect,
        inner: egui::Rect,
        name: &'static str,
        p: &egui::Painter,
        m: &t::Metrics,
    ) {
        let q = |v: f32| (v * m.scale).round();
        let collapsed = self.collapsed.contains(name);
        let marker = if collapsed { "▸" } else { "▾" };
        p.rect_filled(row, 0., Color32::from_gray(226));
        paint::text_at(
            p,
            row.min.x + q(5.),
            row.center().y,
            &format!("{marker} {}", tr(name)),
            m.font,
            t::TEXT,
        );
        if ui
            .interact(
                row.intersect(inner),
                Id::unique(("keys-section", name)),
                Sense::click(),
            )
            .clicked()
        {
            if collapsed {
                self.collapsed.remove(name);
            } else {
                self.collapsed.insert(name);
                self.cancel_hidden_choice();
            }
        }
    }

    fn binding_row(
        &mut self,
        ui: &egui::Ui,
        row: egui::Rect,
        i: usize,
        conflict: bool,
        style: &KeyRow<'_>,
    ) {
        let KeyRow {
            painter: p,
            inner,
            key_x,
            m,
            defaults,
        } = *style;
        let q = |v: f32| (v * m.scale).round();
        let (id, label) = &self.rows[i];
        let resp = ui.interact(
            row.intersect(inner),
            Id::unique(("sumi-keys-row", i)),
            Sense::click(),
        );
        if resp.clicked() {
            self.chosen = Some(i);
            self.pending = None;
            self.append = false;
            self.note = trf("按下“{name}”的新快捷键（Esc 取消）", &[("name", &label)]);
        }
        if self.chosen == Some(i) {
            paint::sai_box(p, row.shrink2(vec2(0.0, 0.5)), &paint::SELECTED);
        } else if i % 2 == 1 {
            p.rect_filled(row, 0.0, Color32::from_gray(0xf4));
        }
        paint::text_at(
            p,
            row.min.x + q(6.0),
            row.center().y,
            label,
            m.font,
            t::TEXT,
        );
        let keys = self.map.get(id);
        let pending = self.pending.as_ref().filter(|p| p.row == i);
        let text = if let Some(p) = pending {
            trf("{key}（冲突）", &[("key", &p.chord.label())])
        } else if self.chosen == Some(i) {
            if self.append {
                tr("（请按要追加的键）").to_string()
            } else {
                tr("（请按键）").to_string()
            }
        } else if conflict {
            format!("⚠ {}", chord_list(keys))
        } else {
            chord_list(keys)
        };
        let changed = self.map.get(id) != defaults.get(id);
        paint::text_at(
            p,
            key_x,
            row.center().y,
            &text,
            m.font,
            if pending.is_some() || (conflict && self.chosen != Some(i)) {
                CONFLICT_RED
            } else if changed {
                Color32::from_rgb(0x40, 0x20, 0xc0)
            } else {
                t::TEXT
            },
        );
    }
}

struct KeyRow<'a> {
    painter: &'a egui::Painter,
    inner: egui::Rect,
    key_x: f32,
    m: &'a t::Metrics,
    defaults: &'a Keymap,
}

fn dialog_width(ctx: &egui::Context, m: &t::Metrics, note: &str) -> f32 {
    // SAI's 560 px, wider when a longer language needs it for the
    // buttons, the two switches with 替换, or the note (with a letter's
    // room to the border); never wider than the screen
    let tw = |t: &str| paint::text_width(ctx, t, m.font) / m.scale;
    let bw = button_labels()
        .iter()
        .map(|t| tw(t) + 14.0)
        .fold(92.0, f32::max);
    let second_x = (10.0 + 16.0 + tw(tr("选择按键时折叠未分配的层级")) + 16.0).max(230.0);
    [
        4.0 * bw + 48.0,
        second_x + 16.0 + tw(tr("只显示冲突")) + 14.0 + bw + 16.0,
        tw(note) + 30.0,
    ]
    .into_iter()
    .fold(560.0, f32::max)
    .min(ctx.content_rect().width() / m.scale - 16.0)
    .ceil()
}

fn list_frame(ui: &egui::Ui, c: egui::Rect, m: &t::Metrics, note: &str) -> egui::Rect {
    let q = |v: f32| (v * m.scale).round();
    // a note too long for a narrow window wraps (see `controls`);
    // the key list gives up the room for its extra lines
    let letter = paint::text_width(ui.ctx(), "n", m.font);
    let one = paint::wrapped_size(ui.ctx(), "Ag", m.font, f32::INFINITY, 1).y;
    let note_h = paint::wrapped_size(
        ui.ctx(),
        note,
        m.font,
        c.width() - q(10.0) - letter,
        paint::WRAP_LINES,
    )
    .y;
    let extra = (note_h - one).max(0.0).ceil();
    let list = r(
        c.min.x + q(8.0),
        c.min.y + q(8.0),
        c.width() - q(16.0),
        c.height() - q(34.0) - q(84.0) - extra,
    );
    paint::sai_box(ui.painter(), list, &paint::SUNKEN);
    list
}

/// The row buttons, the switches and the note under the key list. Kept out
/// of the frame closure: with everything inline, rustc 1.100's LLVM fails
/// release builds with "SmallVector unable to grow".
#[inline(never)]
fn controls(
    d: &mut KeysDialog,
    ui: &mut egui::Ui,
    c: egui::Rect,
    list_bottom: f32,
    m: &crate::ui::theme::Metrics,
    collapse: &mut bool,
    conflicts: usize,
) {
    let q = |v: f32| (v * m.scale).round();
    // the row buttons, the switches and the note
    let by = list_bottom + q(8.0);
    // SAI's 92 px buttons, wider when a longer language needs it (the four
    // still fit the dialog: at most a quarter of it each)
    let bw = paint::label_column(
        ui.ctx(),
        &button_labels(),
        m.font,
        q(92.0),
        q(14.0),
        ((c.width() - q(40.0)) / 4.0).floor(),
    );
    let bh = q(21.0);
    row_buttons(d, ui, m, c.min.x, by, bw, bh);
    let sy = by + bh + q(6.0);
    let (collapse_box, collapse_w) = widgets::check_box(
        ui,
        pos2(c.min.x + q(10.), sy),
        tr("选择按键时折叠未分配的层级"),
        *collapse,
        true,
        Id::unique("keys-collapse-unassigned"),
        m,
    );
    if collapse_box.clicked() {
        *collapse = !*collapse;
        d.reveal_key(*collapse);
    }
    // at 230 px as measured, or after a longer first label
    let second_x = (c.min.x + q(230.)).max(c.min.x + q(10.) + collapse_w + q(16.));
    // a long label stops before 替换 (fitted there) instead of running into it
    let replace_x = c.max.x - q(8.0) - bw;
    let toggled = ui
        .scope(|ui| {
            let room = ui.clip_rect();
            ui.set_clip_rect(egui::Rect::from_min_max(
                room.min,
                pos2(room.max.x.min(replace_x - q(6.0)), room.max.y),
            ));
            widgets::check_box(
                ui,
                pos2(second_x, sy),
                tr("只显示冲突"),
                d.only_conflicts,
                conflicts > 0,
                Id::unique("keys-only-conflicts"),
                m,
            )
            .0
            .clicked()
        })
        .inner;
    if toggled {
        d.toggle_only_conflicts();
    }
    if dlg::text_button(
        ui,
        r(c.max.x - q(8.0) - bw, sy - q(3.0), bw, bh),
        tr("替换"),
        d.pending.is_some(),
        Id::unique("sumi-keys-replace"),
        m,
    ) {
        d.confirm_pending();
    }
    let note = d.status_note(conflicts);
    // a letter's room from the right border when the window is narrow
    let letter = paint::text_width(ui.ctx(), "n", m.font);
    paint::text_wrap(
        ui.painter(),
        c.min.x + q(10.0),
        sy + bh + q(10.0),
        c.width() - q(10.0) - letter,
        &note,
        m.font,
        if d.pending.is_some() {
            CONFLICT_RED
        } else {
            Color32::from_rgb(0x70, 0x90, 0x90)
        },
        paint::WRAP_LINES,
    );
}

fn row_buttons(
    d: &mut KeysDialog,
    ui: &mut egui::Ui,
    m: &t::Metrics,
    left: f32,
    by: f32,
    bw: f32,
    bh: f32,
) {
    let q = |v: f32| (v * m.scale).round();
    let bx = |k: f32| left + q(8.0) + k * (bw + q(8.0));
    let on = d.chosen.is_some();
    if dlg::text_button(
        ui,
        r(bx(0.), by, bw, bh),
        tr("追加按键"),
        on,
        Id::unique("sumi-keys-append"),
        m,
    ) && let Some(i) = d.chosen
    {
        d.append = true;
        d.pending = None;
        d.note = trf(
            "按下要追加给“{name}”的键（Esc 取消）",
            &[("name", &d.rows[i].1)],
        );
    }
    if dlg::text_button(
        ui,
        r(bx(1.), by, bw, bh),
        tr("清除"),
        on,
        Id::unique("sumi-keys-clear"),
        m,
    ) && let Some(i) = d.chosen.take()
    {
        let id = d.rows[i].0.clone();
        d.map.assign(&id, Vec::new());
        d.pending = None;
        d.append = false;
        d.note = trf("“{name}”已无快捷键", &[("name", &d.rows[i].1)]);
    }
    if dlg::text_button(
        ui,
        r(bx(2.), by, bw, bh),
        tr("恢复默认"),
        on,
        Id::unique("sumi-keys-reset"),
        m,
    ) && let Some(i) = d.chosen.take()
    {
        d.map.reset(&d.rows[i].0);
        d.pending = None;
        d.append = false;
        d.note = trf("“{name}”恢复为默认", &[("name", &d.rows[i].1)]);
    }
    if dlg::text_button(
        ui,
        r(bx(3.), by, bw, bh),
        tr("全部恢复默认"),
        true,
        Id::unique("sumi-keys-all"),
        m,
    ) {
        d.map = Keymap::defaults();
        d.chosen = None;
        d.pending = None;
        d.append = false;
        d.note = tr("全部恢复为 SAI 的默认快捷键").into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(map: Keymap, rows: &[(&str, Option<u8>)]) -> KeysDialog {
        KeysDialog {
            map,
            chosen: None,
            rows: rows
                .iter()
                .map(|(id, _)| ((*id).into(), (*id).into()))
                .collect(),
            groups: rows.iter().map(|(_, g)| *g).collect(),
            sections: vec![("all", (0..rows.len()).collect())],
            collapsed: Default::default(),
            selected_key: None,
            scroll: 0.,
            note: String::new(),
            append: false,
            pending: None,
            only_conflicts: false,
        }
    }

    #[test]
    fn conflict_filter_skips_empty_sections_and_keeps_original_indices() {
        let mut d = dialog(Keymap::defaults(), &[("a", None), ("b", None), ("c", None)]);
        d.sections = vec![("first", vec![0]), ("other", vec![1, 2])];
        d.only_conflicts = true;
        assert_eq!(
            d.visible_rows(&[false, false, true]),
            [("other", None), ("other", Some(2))]
        );
        d.collapsed.insert("other");
        assert_eq!(d.visible_rows(&[false, false, true]), [("other", None)]);
    }

    #[test]
    fn selected_chord_expands_only_assigned_sections() {
        let key = Chord::new(Key::Z, egui::Modifiers::COMMAND);
        let mut map = Keymap::defaults();
        map.set("test_bound", vec![key.clone()]);
        let mut dialog = dialog(map, &[("test_bound", None), ("test_empty", None)]);
        dialog.sections = vec![("bound", vec![0]), ("empty", vec![1])];
        dialog.selected_key = Some(key);
        dialog.reveal_key(true);
        assert!(dialog.collapsed.contains("empty"));
        assert!(!dialog.collapsed.contains("bound"));
        dialog.reveal_key(false);
        assert!(dialog.collapsed.is_empty());
    }

    #[test]
    fn repeating_a_taken_key_keeps_the_pending_move() {
        let chord = Chord::new(Key::K, egui::Modifiers::NONE);
        let mut map = Keymap::defaults();
        map.assign("owner", vec![chord.clone()]);
        let mut d = dialog(map, &[("owner", None), ("target", None)]);
        for repeat in [false, true] {
            let event = egui::Event::Key {
                key: Key::K,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers: egui::Modifiers::NONE,
            };
            if let Some((key, mods)) = dlg::fresh_key_press(&event) {
                d.press_for_row(1, Chord::new(key, mods));
            }
        }
        assert!(d.pending.is_some());
        assert_eq!(d.map.get("owner"), [chord]);
        assert!(d.map.get("target").is_empty());
    }

    #[test]
    fn a_taken_key_asks_first_and_moves_on_the_second_press() {
        let k = Chord::new(Key::K, egui::Modifiers::NONE);
        let mut map = Keymap::defaults();
        map.assign("a", vec![k.clone()]);
        let mut d = dialog(map, &[("a", None), ("b", None)]);
        d.press_for_row(1, k.clone());
        assert!(d.pending.is_some(), "first press only warns");
        assert_eq!(d.map.get("a"), std::slice::from_ref(&k));
        assert!(d.map.get("b").is_empty());
        d.press_for_row(1, k.clone());
        assert!(d.pending.is_none());
        assert!(d.map.get("a").is_empty());
        assert_eq!(d.map.get("b"), [k]);
    }

    #[test]
    fn another_key_drops_the_warning_and_replace_button_confirms() {
        let k = Chord::new(Key::K, egui::Modifiers::NONE);
        let j = Chord::new(Key::J, egui::Modifiers::NONE);
        let mut map = Keymap::defaults();
        map.assign("a", vec![k.clone()]);
        let mut d = dialog(map, &[("a", None), ("b", None)]);
        d.press_for_row(1, k.clone());
        d.press_for_row(1, j.clone());
        assert_eq!(
            d.map.get("b"),
            std::slice::from_ref(&j),
            "a free key binds at once"
        );
        assert_eq!(d.map.get("a"), std::slice::from_ref(&k));
        d.append = true;
        d.press_for_row(1, k.clone());
        d.confirm_pending();
        assert_eq!(d.map.get("b"), [j, k]);
        assert!(d.map.get("a").is_empty());
    }

    #[test]
    fn reserved_keys_are_refused() {
        let mut d = dialog(Keymap::defaults(), &[("a", None)]);
        for chord in [
            Chord::new(Key::Space, egui::Modifiers::NONE),
            Chord::new(Key::Tab, egui::Modifiers::COMMAND),
            Chord::new(Key::Tab, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT),
            Chord::new(Key::Tab, egui::Modifiers::CTRL | egui::Modifiers::ALT),
            Chord::new(
                Key::Tab,
                egui::Modifiers::CTRL | egui::Modifiers::ALT | egui::Modifiers::SHIFT,
            ),
        ] {
            d.press_for_row(0, chord);
            assert!(d.map.get("a").is_empty());
        }
        d.press_for_row(0, Chord::new(Key::Tab, egui::Modifiers::NONE));
        assert_eq!(d.map.get("a").len(), 1, "plain Tab stays assignable");
    }

    #[test]
    fn custom_tools_of_other_categories_may_share_a_key() {
        let k = Chord::new(Key::K, egui::Modifiers::NONE);
        let mut map = Keymap::defaults();
        map.assign("raster", vec![k.clone()]);
        map.assign("pen", vec![k.clone()]);
        let mut d = dialog(
            map,
            &[
                ("raster", Some(0)),
                ("pen", Some(1)),
                ("pen2", Some(1)),
                ("global", None),
            ],
        );
        assert!(d.conflicts().is_empty());
        d.press_for_row(2, k.clone());
        assert_eq!(d.pending.as_ref().unwrap().owners, [1]);
        d.confirm_pending();
        assert_eq!(
            d.map.get("raster"),
            std::slice::from_ref(&k),
            "other category keeps it"
        );
        assert!(d.map.get("pen").is_empty());
        d.map.assign("global", vec![k.clone()]);
        let c = d.conflicts();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].1, [0, 2, 3]);
    }

    #[test]
    fn filter_cancels_pending_move_to_a_hidden_row() {
        let key = Chord::new(Key::K, egui::Modifiers::NONE);
        let mut map = Keymap::defaults();
        map.assign("owner_a", vec![key.clone()]);
        map.assign("owner_b", vec![key.clone()]);
        let mut d = dialog(
            map,
            &[("owner_a", None), ("owner_b", None), ("target", None)],
        );
        d.chosen = Some(2);
        d.press_for_row(2, key.clone());
        assert!(d.pending.is_some());
        assert_eq!(d.conflicts()[0].1, [0, 1]);

        d.toggle_only_conflicts();
        d.confirm_pending();
        assert_eq!(d.map.get("owner_a"), std::slice::from_ref(&key));
        assert_eq!(d.map.get("owner_b"), std::slice::from_ref(&key));
        assert!(d.map.get("target").is_empty());
    }
}
