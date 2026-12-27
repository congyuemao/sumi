//! Tool-set tab context menu and properties dialog.

use crate::app::App;
use crate::app::ToolQuestion;
use crate::app::tools_store::ToolsFile;
use crate::i18n::{tr, trf};
use crate::ui::paint::r;
use eframe::egui::{self, Id, vec2};

impl App {
    /// The tool-set tabs' right-click menu. SAI's four sets stay; added
    /// and imported ones can be renamed and deleted (with their tools).
    pub fn tool_tab_menu(&mut self, ctx: &egui::Context) {
        use crate::ui::menu::Entry;
        let Some(i) = self.tool_ui.context_tab else {
            return;
        };
        #[derive(Clone, PartialEq)]
        enum A {
            None,
            New,
            Delete,
            Props,
        }
        let own = i >= 4;
        let entries = vec![
            Entry::item(tr("取消(&X)"), "", true, A::None),
            Entry::Sep,
            Entry::item(
                tr("新建组(&N)"),
                "",
                self.extra_sets.len() < ToolsFile::MAX_SETS,
                A::New,
            ),
            Entry::item(tr("删除组(&D)"), "", own, A::Delete),
            Entry::Sep,
            Entry::item(tr("属性(&R)"), "", own, A::Props),
        ];
        let m = self.metrics;
        let Some(act) = crate::ui::menu::context(ctx, entries, &mut self.tool_ui.tab_context, &m)
        else {
            if !self.tool_ui.tab_context.is_open() {
                self.tool_ui.context_tab = None;
            }
            return;
        };
        self.tool_ui.context_tab = None;
        match act {
            A::None => {}
            A::New => {
                self.extra_sets
                    .push(trf("组{n}", &[("n", &(self.extra_sets.len() + 1))]));
                self.tool_ui.set = 3 + self.extra_sets.len();
            }
            A::Delete => self.tool_question = Some(ToolQuestion::DeleteSet(i)),
            A::Props => {
                if let Some(name) = self.extra_sets.get(i - 4) {
                    self.tool_ui.tab_rename = Some((i, name.clone()));
                }
            }
        }
    }

    /// Delete an added tool set and its tools.
    pub fn delete_tool_set(&mut self, set: usize) {
        if set < 4 || set - 4 >= self.extra_sets.len() {
            return;
        }
        self.extra_sets.remove(set - 4);
        self.shortcut_state.deleted_tool_set(set);
        // Use the cell deletion path so surviving links retain their settings.
        for i in (0..self.custom_tools.len()).rev() {
            if self.custom_tools[i].set == set && self.custom_tools[i].pen.is_none() {
                self.delete_custom(i);
            }
        }
        for c in &mut self.custom_tools {
            if c.set > set && c.pen.is_none() {
                c.set -= 1;
            }
        }
        if self.tool_ui.set >= set {
            self.tool_ui.set = self
                .tool_ui
                .set
                .saturating_sub(1)
                .min(3 + self.extra_sets.len());
        }
    }

    /// The tool set 属性 dialog: its name.
    pub fn tool_tab_dialog(&mut self, ctx: &egui::Context) {
        use crate::ui::dialog::{self as dlg, Answer};
        let Some((set, mut name)) = self.tool_ui.tab_rename.take() else {
            return;
        };
        let m = self.metrics;
        let q = |v: f32| (v * m.scale).round();
        let e = dlg::left_labels(ctx, &[tr("组名：")], 60.0, &m);
        let answer = dlg::show(
            ctx,
            "sumi-toolset-props",
            tr("工具组属性"),
            vec2(320.0 + e, 110.0),
            false,
            &m,
            |ui, c| {
                dlg::label_right(
                    ui,
                    c.min.x + q(60.0 + e),
                    c.min.y + q(20.0),
                    tr("组名："),
                    &m,
                );
                dlg::text_box(
                    ui,
                    r(
                        c.min.x + q(66.0 + e),
                        c.min.y + q(10.0),
                        c.width() - q(80.0 + e),
                        q(21.0),
                    ),
                    Id::unique("sumi-toolset-name"),
                    &mut name,
                    false,
                    &m,
                );
                dlg::ok_cancel(ui, c, &m)
            },
        );
        match answer {
            Some(Answer::Ok) => {
                let name = name.trim().to_string();
                if !name.is_empty()
                    && let Some(n) = self.extra_sets.get_mut(set - 4)
                {
                    *n = name;
                }
            }
            Some(Answer::Cancel) => {}
            None => self.tool_ui.tab_rename = Some((set, name)),
        }
    }
}
