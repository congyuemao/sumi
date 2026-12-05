//! The options of the selection, lasso, wand, move, bucket and picker
//! tools (and of a transform in progress), laid out like SAI 2's tool panel
//! (spec-middle.md §4: group titles ending in “:”, 17-px radio circles 20
//! apart, check boxes, 1-px separators, grey full-width buttons). What SAI
//! offers and sumi cannot do is greyed out; sumi's own extra options sit
//! after a separator at the end.

use eframe::egui::{Id, Rect, Ui, pos2};
use sumi_core::gridwarp::GridKind;
use sumi_core::resample::Mode;

use super::{App, CanvasTool};
use crate::i18n::{tr, trc};
use crate::selecting::WandSettings;
use crate::ui::dialog as dlg;
use crate::ui::paint::{self, px, r};
use crate::ui::theme::{self as t, Metrics};
use crate::ui::widgets::{self, DropItem};
use crate::xform::XformKind;

/// A top-down layout cursor over the panel width.
struct Col {
    x: f32,
    y: f32,
    w: f32,
    m: Metrics,
}

impl Col {
    fn q(&self, v: f32) -> f32 {
        (v * self.m.scale).round()
    }
    fn distance(&mut self, ui: &mut Ui, label: &str, value: &mut u8, id: &str) {
        if let Some(n) = self.number(ui, label, (*value).into(), "px", id) {
            *value = n.clamp(0.0, 100.0) as u8;
        }
    }
    fn group(&mut self, ui: &Ui, text: &str) {
        let h = self.q(16.0);
        paint::text_at(
            ui.painter(),
            self.x + self.q(3.0),
            self.y + h / 2.0,
            text,
            self.m.font,
            t::TEXT,
        );
        self.y += h + self.q(3.0);
    }
    fn radio(
        &mut self,
        ui: &mut Ui,
        label: &str,
        on: bool,
        enabled: bool,
        id: (&str, usize),
    ) -> bool {
        let (c, _) = dlg::radio(
            ui,
            pos2(self.x + self.q(8.0), self.y),
            label,
            on,
            enabled,
            Id::unique(id),
            &self.m,
        );
        self.y += self.q(20.0);
        c && enabled
    }
    fn check(&mut self, ui: &mut Ui, label: &str, on: bool, enabled: bool, id: &str) -> bool {
        let (resp, _) = widgets::check_box(
            ui,
            pos2(self.x + self.q(8.0), self.y),
            label,
            on,
            enabled,
            Id::unique(id),
            &self.m,
        );
        self.y += self.q(19.0);
        resp.clicked() && enabled
    }
    fn sep(&mut self, ui: &Ui) {
        self.y += self.q(3.0);
        px(ui.painter(), self.x, self.y, self.w, 1.0, t::SEPARATOR);
        self.y += self.q(6.0);
    }
    fn button(&mut self, ui: &mut Ui, label: &str, enabled: bool, id: &str) -> bool {
        let b = r(
            self.x + self.q(3.0),
            self.y,
            self.w - self.q(6.0),
            self.q(20.0),
        );
        let c = dlg::text_button(ui, b, label, enabled, Id::unique(id), &self.m);
        self.y += self.q(23.0);
        c
    }
    /// Two buttons side by side (确定 / 中止).
    fn two_buttons(
        &mut self,
        ui: &mut Ui,
        a: &str,
        b: &str,
        enabled: bool,
        id: &str,
    ) -> Option<bool> {
        let half = ((self.w - self.q(9.0)) / 2.0).floor();
        let y = self.y;
        let first = dlg::text_button(
            ui,
            r(self.x + self.q(3.0), y, half, self.q(20.0)),
            a,
            enabled,
            Id::unique((id, 0)),
            &self.m,
        );
        let second = dlg::text_button(
            ui,
            r(self.x + self.q(6.0) + half, y, half, self.q(20.0)),
            b,
            enabled,
            Id::unique((id, 1)),
            &self.m,
        );
        self.y += self.q(23.0);
        if first {
            Some(true)
        } else if second {
            Some(false)
        } else {
            None
        }
    }
    /// A label and a number box with a unit after it; returns a new value.
    fn number(
        &mut self,
        ui: &mut Ui,
        label: &str,
        value: f64,
        unit: &str,
        id: &str,
    ) -> Option<f64> {
        let h = self.q(19.0);
        paint::text_at(
            ui.painter(),
            self.x + self.q(8.0),
            self.y + h / 2.0,
            label,
            self.m.font,
            t::TEXT,
        );
        let bx = self.x + self.q(110.0);
        let out = dlg::number_box(
            ui,
            r(bx, self.y, self.q(54.0), h),
            Id::unique(id),
            value,
            0,
            &self.m,
        );
        paint::text_at(
            ui.painter(),
            bx + self.q(58.0),
            self.y + h / 2.0,
            unit,
            self.m.font,
            t::TEXT,
        );
        self.y += h + self.q(4.0);
        out
    }
    /// A right-aligned label and a combo box (重新取样 rows).
    #[allow(clippy::too_many_arguments)]
    fn combo(
        &mut self,
        ui: &mut Ui,
        label: &str,
        text: &str,
        items: &[DropItem],
        sel: Option<usize>,
        enabled: bool,
        id: &str,
    ) -> Option<usize> {
        let h = self.m.combo_h;
        dlg::label_right(ui, self.x + self.q(60.0), self.y + h / 2.0, label, &self.m);
        let c = widgets::combo(
            ui,
            r(self.x + self.q(64.0), self.y, self.w - self.q(67.0), h),
            Id::unique(id),
            text,
            items,
            sel,
            enabled,
            &self.m,
        );
        self.y += h + self.q(4.0);
        c
    }
}

fn modes() -> Vec<DropItem> {
    Mode::ALL
        .iter()
        .map(|m| DropItem::Text(super::dialogs::mode_label(*m).into()))
        .collect()
}

impl App {
    /// Scroll position used to expose offscreen controls in window input tests.
    pub(crate) fn selftest_tool_scroll(&mut self) -> (&mut f32, f32) {
        (&mut self.tool_ui.col_scroll, self.tool_ui.col_content)
    }

    /// The options for the current canvas tool in `area`; returns the
    /// bottom of what was drawn.
    pub fn tool_options(&mut self, ui: &mut Ui, area: Rect) -> f32 {
        let mut c = Col {
            x: area.min.x,
            y: area.min.y + (4.0 * self.metrics.scale).round(),
            w: area.width(),
            m: self.metrics,
        };
        if self.doc.transform.is_some() {
            self.transform_options(ui, &mut c);
            return c.y;
        }
        if self.pen_active() && self.path_tool() == super::pen::PenTool::Pressure {
            use sumi_core::linework::PressureChannel;
            for (channel, label, id) in [
                (
                    PressureChannel::Width,
                    tr("更改线宽的笔压"),
                    "pen-pressure-width",
                ),
                (
                    PressureChannel::Density,
                    tr("更改浓度的笔压"),
                    "pen-pressure-density",
                ),
            ] {
                let (clicked, _) = dlg::radio(
                    ui,
                    pos2(c.x + c.q(8.0), c.y),
                    label,
                    self.pen.pressure_channel == channel,
                    true,
                    Id::unique(id),
                    &c.m,
                );
                if clicked {
                    self.pen.pressure_channel = channel;
                }
                c.y += c.q(20.0);
            }
            return c.y;
        }
        match self.tool.canvas() {
            Some(CanvasTool::Text) => {
                if self.text_fonts.is_empty() {
                    self.text_fonts = sumi_core::text::system_fonts()
                        .into_iter()
                        .map(DropItem::Text)
                        .collect();
                }
                c.y = super::text::options_ui(
                    ui,
                    area,
                    &mut self.text_defaults,
                    &self.text_fonts,
                    &self.metrics,
                );
                self.text_options_changed();
            }
            Some(CanvasTool::Rect) => {
                let items = [
                    DropItem::Text(tr("矩形").into()),
                    DropItem::Text(tr("椭圆").into()),
                ];
                if let Some(i) = c.combo(
                    ui,
                    tr("形状"),
                    if self.selection_ellipse {
                        tr("椭圆")
                    } else {
                        tr("矩形")
                    },
                    &items,
                    Some(usize::from(self.selection_ellipse)),
                    true,
                    "selection-shape",
                ) {
                    self.selection_ellipse = i == 1;
                }
                c.sep(ui);
                self.transform_options(ui, &mut c);
            }
            Some(CanvasTool::Lasso) => {
                c.group(ui, tr("选择方法:"));
                use super::tools_store::LassoMode::*;
                for (i, (name, mode)) in [
                    (tr("手绘"), Freehand),
                    (tr("多边形"), Polygon),
                    (tr("多边形＋手绘"), Hybrid),
                ]
                .into_iter()
                .enumerate()
                {
                    if c.radio(
                        ui,
                        name,
                        self.tool_gestures.lasso_mode == mode,
                        true,
                        ("lasso", i),
                    ) {
                        self.tool_gestures.lasso_mode = mode;
                    }
                }
                c.sep(ui);
                if c.check(
                    ui,
                    tr("消除锯齿"),
                    self.tool_gestures.lasso_aa,
                    true,
                    "lasso-aa",
                ) {
                    self.tool_gestures.lasso_aa = !self.tool_gestures.lasso_aa;
                }
            }
            Some(CanvasTool::Wand) => {
                let mut w = std::mem::take(&mut self.wand);
                fill_options(ui, &mut c, &mut w, tr("忽略已选择的区域"), "wand");
                self.wand = w;
            }
            Some(CanvasTool::Bucket) => {
                let mut w = std::mem::take(&mut self.bucket);
                fill_options(ui, &mut c, &mut w, tr("忽略已填充的区域"), "bucket");
                self.bucket = w;
            }
            Some(CanvasTool::Move) => self.move_options(ui, &mut c, false),
            Some(CanvasTool::Zoom) => self.zoom_options(ui, &mut c),
            // SAI shows no settings for either view tool.
            Some(CanvasTool::Rotate | CanvasTool::Hand) => {}
            Some(CanvasTool::Shape) => {
                use sumi_core::linework::FigureKind;
                for (i, (label, kind)) in [
                    (tr("矩形"), FigureKind::Rectangle),
                    (tr("椭圆"), FigureKind::Ellipse),
                    (tr("三角形"), FigureKind::Triangle),
                ]
                .into_iter()
                .enumerate()
                {
                    if c.radio(ui, label, self.shape_kind == kind, true, ("shape", i)) {
                        self.shape_kind = kind;
                    }
                }
            }
            Some(CanvasTool::Gradient) => self.gradient_options(ui, &mut c),
            Some(CanvasTool::Picker) => {
                c.group(ui, tr("取样目标:"));
                if c.radio(
                    ui,
                    trc("取样", "拼合图像"),
                    self.pick_merged,
                    true,
                    ("pick", 0),
                ) {
                    self.pick_merged = true;
                }
                if c.radio(ui, tr("当前图层"), !self.pick_merged, true, ("pick", 1)) {
                    self.pick_merged = false;
                }
                if c.check(
                    ui,
                    tr("拖动时也拾色"),
                    self.tool_gestures.picker_drag,
                    true,
                    "pick-drag",
                ) {
                    self.tool_gestures.picker_drag = !self.tool_gestures.picker_drag;
                }
            }
            None => {}
        }
        if let Some(custom) = self
            .active_source()
            .and_then(|i| self.custom_tools.get_mut(i))
        {
            use super::tools_store::ToolRole;
            match (&mut custom.role, self.tool.canvas()) {
                (Some(ToolRole::Bucket(b)), Some(CanvasTool::Bucket)) => {
                    b.tolerance = self.bucket.tolerance;
                    b.gap = self.bucket.gap;
                    b.expand = self.bucket.expand;
                    b.mode = self.bucket.mode;
                    b.merged = self.bucket.merged;
                    b.marked = self.bucket.marked;
                    b.omissions = self.bucket.omissions;
                    b.antialias = self.bucket.antialias;
                    b.ignore_existing = self.bucket.ignore_existing;
                }
                (Some(ToolRole::Gradient(g)), Some(CanvasTool::Gradient)) => *g = self.gradient,
                _ => {}
            }
        }
        c.y
    }

    fn move_options(&mut self, ui: &mut Ui, c: &mut Col, marquee: bool) {
        let g = &mut self.tool_gestures;
        let (pick, cut) = if marquee {
            (&mut g.marquee_pick, &mut g.marquee_cut)
        } else {
            (&mut g.ctrl_pick, &mut g.cut_plain)
        };
        if c.check(ui, tr("Ctrl+左键单击选择图层"), *pick, true, "move-pick") {
            *pick = !*pick;
        }
        if c.check(ui, tr("剪切和移动无需按修饰键"), *cut, true, "move-cut") {
            *cut = !*cut;
        }
        if !marquee
            && c.check(
                ui,
                tr("选择图层无需按修饰键"),
                g.pick_plain,
                true,
                "move-pick-plain",
            )
        {
            g.pick_plain = !g.pick_plain;
        }
        c.group(ui, tr("拖动生效距离:"));
        c.distance(
            ui,
            tr("移动"),
            &mut self.ui_cfg.move_distance,
            "move-distance",
        );
        c.distance(
            ui,
            tr("选择并移动"),
            &mut self.ui_cfg.pick_distance,
            "pick-distance",
        );
    }

    fn zoom_options(&mut self, ui: &mut Ui, c: &mut Col) {
        use super::tools_store::{ClickZoom, DragZoom};
        let g = &mut self.tool_gestures;
        c.group(ui, tr("单击时的操作:"));
        for (i, (name, mode)) in [
            (tr("无"), ClickZoom::None),
            (tr("放大"), ClickZoom::In),
            (tr("缩小"), ClickZoom::Out),
        ]
        .into_iter()
        .enumerate()
        {
            if c.radio(ui, name, g.zoom_click == mode, true, ("zoom-click", i)) {
                g.zoom_click = mode;
            }
        }
        c.group(ui, tr("拖动时的操作:"));
        for (i, (name, mode)) in [
            (tr("无"), DragZoom::None),
            (tr("框选放大"), DragZoom::Box),
            (tr("向左右拖动缩放"), DragZoom::Scrub),
        ]
        .into_iter()
        .enumerate()
        {
            if c.radio(ui, name, g.zoom_drag == mode, true, ("zoom-drag", i)) {
                g.zoom_drag = mode;
            }
        }
        c.distance(
            ui,
            tr("拖动生效距离"),
            &mut self.ui_cfg.zoom_distance,
            "zoom-distance",
        );
        for (label, value, mode, id) in [
            (tr("放大模式时启用"), &mut g.box_in, DragZoom::Box, "box-in"),
            (
                tr("缩小模式时启用"),
                &mut g.box_out,
                DragZoom::Box,
                "box-out",
            ),
            (
                tr("以拖动的开始位置为中心"),
                &mut g.scrub_anchor,
                DragZoom::Scrub,
                "scrub-anchor",
            ),
            (
                tr("改为向上下拖动进行缩放"),
                &mut g.scrub_vertical,
                DragZoom::Scrub,
                "scrub-vertical",
            ),
        ] {
            if c.check(ui, label, *value, g.zoom_drag == mode, id) {
                *value = !*value;
            }
        }
    }

    /// The selection tool's transform controls (also shown while any
    /// transform is in progress).
    fn transform_options(&mut self, ui: &mut Ui, c: &mut Col) {
        let active = self.doc.transform.as_ref().map(|t| t.kind());
        let vector = self.pen_layer().is_some();
        self.move_options(ui, c, true);
        c.sep(ui);
        // SAI 2's four transform controls select modes 1 through 4 in order.
        for (i, (label, kind)) in [
            (trc("变换方式", "自由变换"), XformKind::Free),
            (tr("缩放"), XformKind::Scale),
            (tr("扭曲"), XformKind::Deform),
            (tr("旋转"), XformKind::Rotate),
        ]
        .into_iter()
        .enumerate()
        {
            let enabled = if vector {
                kind.is_affine()
            } else {
                matches!(kind, XformKind::Free | XformKind::Deform)
            };
            if c.radio(ui, label, active == Some(kind), enabled, ("tf-kind", i)) {
                self.set_transform_kind(kind);
            }
        }
        match c.two_buttons(
            ui,
            tr("确定"),
            tr("中止"),
            self.doc.transform.is_some(),
            "tf-ok",
        ) {
            Some(true) => self.finish_transform(true),
            Some(false) => self.finish_transform(false),
            None => {}
        }
        c.sep(ui);
        if let Some(v) = c.number(ui, tr("透视"), f64::from(self.perspective), "", "tf-persp") {
            self.perspective = (v as f32).clamp(0.0, 100.0);
            if let Some(t) = self.doc.transform.as_mut() {
                t.perspective = f64::from(self.perspective / 100.0);
                t.dirty = true;
            }
        }
        c.sep(ui);
        if c.button(ui, tr("水平翻转"), true, "tf-fh") {
            self.flip_layer(true);
        }
        if c.button(ui, tr("垂直翻转"), true, "tf-fv") {
            self.flip_layer(false);
        }
        if c.button(ui, tr("逆时针旋转 90 度"), true, "tf-rl") {
            self.rotate_layer(false);
        }
        if c.button(ui, tr("顺时针旋转 90 度"), true, "tf-rr") {
            self.rotate_layer(true);
        }
        c.sep(ui);
        c.group(ui, tr("重新取样:"));
        let items = modes();
        // SAI 2 offers two sampling methods for dragging and five for preview and commit.
        for (label, id, mode, count) in [
            (
                tr("拖动时"),
                "tf-m0",
                &mut self.tool_gestures.drag_sample,
                2,
            ),
            (
                tr("预览"),
                "tf-m1",
                &mut self.tool_gestures.preview_sample,
                5,
            ),
            (tr("确定时"), "tf-m2", &mut self.resample, 5),
        ] {
            let selected = Mode::ALL.iter().position(|m| m == mode);
            if let Some(i) = c.combo(
                ui,
                label,
                super::dialogs::mode_label(*mode),
                &items[..count],
                selected,
                true,
                id,
            ) {
                *mode = Mode::ALL[i];
                if let Some(t) = self.doc.transform.as_mut() {
                    t.dirty = true;
                }
            }
        }
        c.sep(ui);
        // Toggling line-width preservation updates the global setting and refreshes the live frame.
        if c.check(
            ui,
            tr("保持形状图层的线宽"),
            self.tool_gestures.keep_line_width,
            true,
            "tf-keepw",
        ) {
            self.tool_gestures.keep_line_width = !self.tool_gestures.keep_line_width;
            if let Some(t) = self.doc.transform.as_mut() {
                t.dirty = true;
            }
        }
        // sumi's grid warp (no SAI counterpart in this panel)
        c.sep(ui);
        let on = active == Some(XformKind::Grid);
        if c.radio(ui, tr("网格变形（sumi）"), on, !vector, ("tf-grid", 0)) {
            if self.doc.transform.is_some() {
                self.set_transform_kind(XformKind::Grid);
            } else {
                self.begin_transform(XformKind::Grid);
            }
        }
        if on {
            let (mut cols, mut rows) = self.grid_size;
            if let Some(v) = c.number(ui, tr("列"), cols as f64, "", "tf-gc") {
                cols = (v as usize).clamp(1, 32);
            }
            if let Some(v) = c.number(ui, tr("行"), rows as f64, "", "tf-gr") {
                rows = (v as usize).clamp(1, 32);
            }
            self.grid_size = (cols, rows);
            if c.check(
                ui,
                tr("曲线方式"),
                self.grid_kind == GridKind::Mesh,
                true,
                "tf-gk",
            ) {
                self.grid_kind = if self.grid_kind == GridKind::Mesh {
                    GridKind::Lattice
                } else {
                    GridKind::Mesh
                };
            }
            let (size, kind) = (self.grid_size, self.grid_kind);
            if let Some(t) = self.doc.transform.as_mut()
                && let Some(g) = &t.grid
                && (g.cols, g.rows, g.kind) != (size.0, size.1, kind)
                && t.untouched()
            {
                t.set_grid(size.0, size.1, kind);
            }
        }
    }
}

impl App {
    /// 渐变: shape, colours, 翻转 / S字曲线, 确定 / 中止.
    fn gradient_options(&mut self, ui: &mut Ui, c: &mut Col) {
        c.group(ui, tr("形状:"));
        if c.radio(ui, tr("直线"), !self.gradient.circular, true, ("grad", 0)) {
            self.gradient.circular = false;
        }
        if c.radio(ui, tr("圆形"), self.gradient.circular, true, ("grad", 1)) {
            self.gradient.circular = true;
        }
        c.sep(ui);
        c.group(ui, tr("颜色:"));
        if c.radio(
            ui,
            tr("前景色到背景色"),
            !self.gradient.to_transparent,
            true,
            ("grad", 2),
        ) {
            self.gradient.to_transparent = false;
        }
        if c.radio(
            ui,
            tr("前景色到透明色"),
            self.gradient.to_transparent,
            true,
            ("grad", 3),
        ) {
            self.gradient.to_transparent = true;
        }
        c.sep(ui);
        if c.check(ui, tr("翻转"), self.gradient.reverse, true, "grad-rev") {
            self.gradient.reverse = !self.gradient.reverse;
        }
        if c.check(
            ui,
            tr("S字曲线变化颜色"),
            self.gradient.s_curve,
            true,
            "grad-s",
        ) {
            self.gradient.s_curve = !self.gradient.s_curve;
        }
        c.sep(ui);
        let pending = self.doc.grad.as_ref().is_some_and(|g| !g.dragging);
        if let Some(apply) = c.two_buttons(ui, tr("确定"), tr("中止"), pending, "grad-ok") {
            self.finish_gradient(apply);
        }
    }
}

/// 油漆桶 / 魔棒: SAI's sampling modes, tolerance, overflow guard and
/// source; sumi's 扩展 / 减少遗漏 at the end.
fn fill_options(ui: &mut Ui, c: &mut Col, w: &mut WandSettings, ignore: &str, id: &str) {
    c.group(ui, tr("选区取样模式:"));
    use sumi_core::FillMode;
    for (i, (label, mode)) in [
        (tr("被线条包围的透明区域"), FillMode::Enclosed),
        (tr("色差范围内的区域"), FillMode::Connected),
        (tr("色差范围内的全部像素"), FillMode::AllSimilar),
    ]
    .into_iter()
    .enumerate()
    {
        if c.radio(ui, label, w.mode == mode, true, (id, i)) {
            w.mode = mode;
        }
    }
    if let Some(v) = c.number(
        ui,
        if w.mode == FillMode::Enclosed {
            tr("透明容差范围:")
        } else {
            tr("色差范围:")
        },
        f64::from(w.tolerance),
        "",
        &format!("{id}-tol"),
    ) {
        w.tolerance = v.clamp(0.0, 255.0) as u8;
    }
    if let Some(v) = c.number(
        ui,
        tr("防止溢出范围:"),
        w.gap as f64,
        "px",
        &format!("{id}-gap"),
    ) {
        w.gap = v.clamp(0.0, 20.0) as u32;
    }
    c.sep(ui);
    c.group(ui, tr("取样来源:"));
    if c.radio(ui, tr("当前图层"), !w.merged && !w.marked, true, (id, 10)) {
        (w.merged, w.marked) = (false, false);
    }
    if c.radio(ui, tr("指定为选区样本的图层"), w.marked, true, (id, 11)) {
        (w.merged, w.marked) = (false, true);
    }
    if c.radio(
        ui,
        trc("取样", "拼合图像"),
        w.merged && !w.marked,
        true,
        (id, 12),
    ) {
        (w.merged, w.marked) = (true, false);
    }
    c.sep(ui);
    if c.check(ui, tr("消除锯齿"), w.antialias, true, &format!("{id}-aa")) {
        w.antialias = !w.antialias;
    }
    if c.check(
        ui,
        ignore,
        w.ignore_existing,
        id == "wand" || w.marked,
        &format!("{id}-ignore"),
    ) {
        w.ignore_existing = !w.ignore_existing;
    }
    c.sep(ui);
    if let Some(v) = c.number(ui, tr("扩展"), w.expand as f64, "px", &format!("{id}-exp")) {
        w.expand = v.clamp(0.0, 10.0) as u32;
    }
    if c.check(ui, tr("减少遗漏"), w.omissions, true, &format!("{id}-om")) {
        w.omissions = !w.omissions;
    }
}
