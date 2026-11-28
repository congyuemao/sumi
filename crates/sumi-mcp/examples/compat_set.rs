//! Generate an offline, deterministic manual SAI 2 compatibility set.
//! Run: cargo run --offline --release -p sumi-mcp --example compat_set -- out/compat

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sumi_core::{
    Color, Command, Document, Editor, LayerId, Outcome, io, persgrid::PerspectiveGrid,
};

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;
const PAPER: &str = "compat_parameter_only";
const OMITTED: &[&str] = &[
    "02、08：收起状态的文件夹。LayerProps.open 存在，但 AddFolder / SetLayer 没有 open 参数，不能经 Command 设置。所有生成的文件夹保持展开。",
    "05、08：任意角度旋转或缩放的文字。AddTextLayer / SetText 不接受变换矩阵，TransformLayer 拒绝文字；05 里只有一个用“图层旋转 90 度”得到的旋转文字。未用栅格化文字冒充。",
    "06、08：可见的纸张纹理。SetPaper 只保存外部 BMP 的名称、强度、比例、标志，没有内置或嵌入纹理入口；本集只写纸张参数，禁用全部外部素材根目录，不读取用户的 SAI 素材。",
    "04：开放的自由描边。形状图层不接受 PenPath；本集包含 AddFigurePath 支持的闭合自由填充路径。",
];

type Builder = fn(&str) -> Result<Case>;

struct Case {
    stem: &'static str,
    font: String,
    editor: Editor,
    checks: Vec<String>,
}

impl Case {
    fn new(stem: &'static str, title: &str, font: &str) -> Result<Self> {
        // Document construction matches the MCP new-canvas entry point. Every
        // subsequent change, including annotations, goes through Editor::apply.
        let mut case = Self {
            stem,
            font: font.into(),
            editor: Editor::new(Document::new(WIDTH, HEIGHT, Some(Color::WHITE))?),
            checks: Vec::new(),
        };
        let base = case.editor.document().layers[0].id;
        case.command(json!({"op":"set_layer", "layer":base, "name":"说明和白底（像素）"}))?;
        case.command(json!({"op":"fill", "layer":base, "color":"#ffffff"}))?;
        case.label(title, 26.0, 15.0, 27.0)?;
        Ok(case)
    }

    fn command(&mut self, value: Value) -> Result<Outcome> {
        let command: Command = serde_json::from_value(value.clone())
            .with_context(|| format!("invalid command: {value}"))?;
        self.editor
            .apply(command)
            .with_context(|| format!("{}: {value}", self.stem))
    }

    fn add(&mut self, value: Value) -> Result<LayerId> {
        match self.command(value)? {
            Outcome::LayerAdded { layer } => Ok(layer),
            outcome => bail!("expected LayerAdded, got {outcome:?}"),
        }
    }

    fn layer(&mut self, name: &str, parent: Option<LayerId>) -> Result<LayerId> {
        self.add(json!({"op":"add_layer", "name":name, "parent":parent}))
    }

    fn folder(&mut self, name: &str, parent: Option<LayerId>, pass: bool) -> Result<LayerId> {
        self.add(json!({"op":"add_folder", "name":name, "parent":parent, "pass_through":pass}))
    }

    fn label(&mut self, text: &str, x: f64, y: f64, size: f32) -> Result<()> {
        // Flatten only explanatory labels into the first raster layer, so the
        // layer panel remains focused on the actual compatibility specimens.
        let base = self.editor.document().layers[0].id;
        let id = self.add(json!({"op":"add_text_layer", "above":base,
            "name":"临时说明文字", "x":x, "y":y, "text":text,
            "font":self.font, "size":size, "color":"#20324b"}))?;
        self.command(json!({"op":"rasterize_layer", "layer":id}))?;
        self.command(json!({"op":"merge_down", "layer":id}))?;
        Ok(())
    }

    fn region(&mut self, layer: LayerId, rect: [f64; 4], color: &str, ellipse: bool) -> Result<()> {
        let [x0, y0, x1, y1] = rect;
        let op = if ellipse {
            "select_ellipse"
        } else {
            "select_rect"
        };
        self.command(json!({"op":op, "x0":x0, "y0":y0, "x1":x1, "y1":y1}))?;
        self.command(json!({"op":"fill", "layer":layer, "color":color}))?;
        self.command(json!({"op":"deselect"}))?;
        Ok(())
    }

    fn block(
        &mut self,
        name: &str,
        parent: Option<LayerId>,
        rect: [f64; 4],
        color: &str,
    ) -> Result<LayerId> {
        let id = self.layer(name, parent)?;
        self.region(id, rect, color, false)?;
        Ok(id)
    }

    fn half_mask(&mut self, layer: LayerId, hide_left: bool) -> Result<()> {
        self.command(json!({"op":"add_mask", "layer":layer}))?;
        let (x0, x1) = if hide_left { (0, 400) } else { (400, 800) };
        self.command(json!({"op":"select_rect", "x0":x0, "y0":0, "x1":x1, "y1":600}))?;
        self.command(json!({"op":"fill", "layer":layer, "target":"mask", "color":"#000000"}))?;
        self.command(json!({"op":"deselect"}))?;
        Ok(())
    }

    fn pen(
        &mut self,
        name: &str,
        nodes: Value,
        style: Value,
        curve: &str,
        symmetry: Value,
    ) -> Result<LayerId> {
        let id = self.add(json!({"op":"add_pen_layer", "name":name}))?;
        self.command(json!({"op":"pen_path", "layer":id, "nodes":nodes,
            "style":style, "curve":curve, "symmetry":symmetry}))?;
        Ok(id)
    }

    fn figure(&mut self, name: &str, kind: &str, rect: [f64; 4], color: &str) -> Result<LayerId> {
        let id = self.add(json!({"op":"add_shape_layer", "name":name}))?;
        self.command(
            json!({"op":"add_figure", "layer":id, "kind":kind, "rect":rect, "color":color}),
        )?;
        Ok(id)
    }

    fn check(&mut self, text: impl Into<String>) {
        self.checks.push(text.into());
    }
}

fn layers(font: &str) -> Result<Case> {
    let mut c = Case::new("01-图层基础", "01  图层基础 / 不透明度 · 混合 · 锁", font)?;
    for (i, percent) in [100, 50, 25].into_iter().enumerate() {
        let x = 26.0 + i as f64 * 195.0;
        let name = format!("普通 不透明度 {percent}%");
        c.label(&format!("普通 {percent}%"), x, 72.0, 19.0)?;
        let id = c.block(&name, None, [x, 105.0, x + 160.0, 160.0], "#ef3060")?;
        c.command(json!({"op":"set_layer", "layer":id, "opacity":percent as f32 / 100.0}))?;
        c.check(format!("第一行第 {} 块为红色矩形；“{name}”为普通像素图层，不透明度显示 {percent}%，三块从左到右逐渐变淡。", i + 1));
    }
    c.label("隐藏：此处应空白", 611.0, 72.0, 17.0)?;
    let hidden = c.block(
        "隐藏图层 紫色矩形",
        None,
        [611.0, 105.0, 771.0, 160.0],
        "#9638dc",
    )?;
    c.command(json!({"op":"set_layer", "layer":hidden, "visible":false}))?;
    c.check("第一行右侧没有紫色矩形；“隐藏图层 紫色矩形”的可见开关关闭。临时打开可见开关后，该处出现紫色矩形；核对后恢复关闭。");

    let modes = [
        ("multiply", "正片叠底"),
        ("screen", "滤色"),
        ("overlay", "覆盖"),
        ("shine", "发光"),
        ("shade", "阴影"),
        ("shade_shine", "明暗"),
        ("darken", "变暗"),
        ("lighten", "变亮"),
    ];
    for (i, (mode, name)) in modes.into_iter().enumerate() {
        let x = 26.0 + (i % 4) as f64 * 195.0;
        let y = 207.0 + (i / 4) as f64 * 127.0;
        c.label(&format!("{name} 50%"), x, y - 29.0, 18.0)?;
        let base = c.block(
            &format!("{name} 对照底色"),
            None,
            [x, y, x + 160.0, y + 68.0],
            "#528bc4",
        )?;
        c.region(base, [x + 80.0, y, x + 160.0, y + 68.0], "#deac68", false)?;
        let id = c.layer(&format!("{name} 50%"), None)?;
        c.region(
            id,
            [x + 20.0, y + 12.0, x + 140.0, y + 56.0],
            "#da4f91",
            true,
        )?;
        c.command(json!({"op":"set_layer", "layer":id, "blend":mode, "opacity":0.5}))?;
        c.check(format!("混合区第 {} 格：选择“{name} 50%”，模式为{name}（{mode}）、不透明度 50%；中间椭圆覆盖蓝色/橙色双底色，结果与 PNG 中对应格一致。", i + 1));
    }
    for (i, (key, name, color)) in [
        ("alpha", "保护不透明度", "#ed9830"),
        ("paint", "锁定绘画", "#26b68c"),
        ("position", "锁定移动", "#3989df"),
        ("all", "全部锁定", "#ac53d0"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = 26.0 + i as f64 * 195.0;
        c.label(name, x, 454.0, 19.0)?;
        let id = c.block(name, None, [x, 489.0, x + 160.0, 558.0], color)?;
        let mut locks = serde_json::Map::new();
        locks.insert(key.into(), json!(true));
        c.command(json!({"op":"set_layer", "layer":id, "locks":locks}))?;
        c.check(format!("底行第 {} 块“{name}”可见、颜色完整；选择图层后，只有“{name}”对应的保存锁标志开启（以 SAI 的实际中文名称/图标为准）。", i + 1));
    }
    Ok(c)
}

fn folders(font: &str) -> Result<Case> {
    let mut c = Case::new("02-文件夹和蒙版", "02  文件夹 / 剪贴 / 黑白蒙版", font)?;
    for (i, pass) in [false, true].into_iter().enumerate() {
        let x = 30.0 + i as f64 * 250.0;
        let name = if pass {
            "穿透文件夹"
        } else {
            "普通文件夹"
        };
        c.label(name, x, 74.0, 20.0)?;
        let folder = c.folder(name, None, pass)?;
        c.block(
            if pass {
                "穿透内 蓝块"
            } else {
                "普通内 红块"
            },
            Some(folder),
            [x, 110.0, x + 190.0, 185.0],
            if pass { "#318be0" } else { "#ef476f" },
        )?;
        c.check(format!(
            "上方第 {} 块位于“{name}”内，展开后有一个彩色像素子层；文件夹模式为{}。",
            i + 1,
            if pass { "穿透" } else { "普通" }
        ));
    }
    c.label("嵌套两层", 530.0, 74.0, 20.0)?;
    let outer = c.folder("嵌套 第一层文件夹", None, false)?;
    let inner = c.folder("嵌套 第二层文件夹", Some(outer), false)?;
    c.block(
        "嵌套内 绿色块",
        Some(inner),
        [530.0, 110.0, 750.0, 185.0],
        "#28b783",
    )?;
    c.check("右上绿色块位于“嵌套 第一层文件夹 → 嵌套 第二层文件夹 → 嵌套内 绿色块”，两层文件夹及顺序完整。");

    c.label("剪贴：红蓝只能在圆内", 30.0, 225.0, 20.0)?;
    let base = c.layer("底层 圆", None)?;
    c.region(base, [60.0, 270.0, 250.0, 460.0], "#f4c83c", true)?;
    for (name, rect, color) in [
        ("剪贴 红", [20.0, 300.0, 290.0, 352.0], "#ed3558"),
        ("剪贴 蓝", [20.0, 382.0, 290.0, 434.0], "#287bdc"),
    ] {
        let id = c.block(name, None, rect, color)?;
        c.command(json!({"op":"set_layer", "layer":id, "clipping":true}))?;
    }
    c.check("左下“剪贴 红”“剪贴 蓝”在“底层 圆”上方，均有剪贴标记（例如粉色竖条）；红蓝横带仅在黄色圆形范围内可见。");

    c.label("像素蒙版：左黑右白", 326.0, 225.0, 19.0)?;
    let mask = c.block(
        "像素蒙版 左黑右白",
        None,
        [325.0, 280.0, 485.0, 445.0],
        "#ac4de0",
    )?;
    c.half_mask(mask, true)?;
    c.check("中下“像素蒙版 左黑右白”带蒙版缩略图；蒙版覆盖整张画布，左半黑、右半白。原矩形横跨画布中央，画面只剩 x=400 右侧的紫色部分；关闭蒙版可看到完整矩形。");
    c.label("文件夹蒙版：右半隐藏", 516.0, 470.0, 18.0)?;
    let folder = c.folder("蒙版文件夹 左白右黑", None, false)?;
    c.block(
        "蒙版文件夹内 橙色长条",
        Some(folder),
        [320.0, 515.0, 750.0, 565.0],
        "#f39628",
    )?;
    c.half_mask(folder, false)?;
    c.check("底部“蒙版文件夹 左白右黑”本身带蒙版，内有橙色长条；画面只显示 x=320 至 400 的橙色部分。关闭文件夹蒙版后，长条向右延伸至 x=750。");
    Ok(c)
}

fn pens(font: &str) -> Result<Case> {
    let mut c = Case::new("03-钢笔图层", "03  钢笔图层 / 路径 · 笔压 · 对称", font)?;
    c.label("折线", 30.0, 67.0, 20.0)?;
    c.pen(
        "折线 红色 12像素",
        json!([
            {"x":40,"y":160,"sharp":true},{"x":105,"y":112,"sharp":true},
            {"x":170,"y":164,"sharp":true},{"x":235,"y":110,"sharp":true}
        ]),
        json!({"color":"#ed3558","size":12}),
        "normal",
        Value::Null,
    )?;
    c.check("左上红色折线有三个直线段和明显尖角；图层为钢笔类型，路径可被编辑。");
    c.label("平滑曲线", 285.0, 67.0, 20.0)?;
    c.pen(
        "平滑曲线 蓝色 14像素",
        json!([
            {"x":285,"y":155},{"x":345,"y":110},{"x":410,"y":165},{"x":480,"y":120}
        ]),
        json!({"color":"#277fe0","size":14}),
        "normal",
        Value::Null,
    )?;
    c.check("上方中间蓝色曲线平滑起伏，节点之间没有红色折线那样的尖角。");
    c.label("贝塞尔曲线", 540.0, 67.0, 20.0)?;
    c.pen(
        "贝塞尔 绿色 14像素",
        json!([
            {"x":540,"y":155,"handle_out":[600,55]},
            {"x":755,"y":145,"handle_in":[695,240]}
        ]),
        json!({"color":"#19a97c","size":14}),
        "bezier",
        Value::Null,
    )?;
    c.check("右上绿色贝塞尔曲线呈横向 S 形；使用路径编辑时两端有贝塞尔控制柄。");
    c.label("笔压：细 → 粗", 30.0, 220.0, 20.0)?;
    c.pen("笔压变化 橙色 4至32像素", json!([
        {"x":45,"y":295,"pressure":0.125,"sharp":true,"pressure_points":[{"at":0.5,"pressure":0.5}]},
        {"x":335,"y":295,"pressure":1,"sharp":true}
    ]), json!({"color":"#ef9024","size":32}), "normal", Value::Null)?;
    c.check("中间左侧橙色线从左端约 4 像素逐渐增粗到右端约 32 像素，包含节点间笔压点。");
    c.label("颜色与大小：8 / 26 像素", 420.0, 220.0, 20.0)?;
    let id = c.pen(
        "颜色与大小 紫8 青26",
        json!([
            {"x":430,"y":270,"sharp":true},{"x":755,"y":270,"sharp":true}
        ]),
        json!({"color":"#a548d1","size":8}),
        "normal",
        Value::Null,
    )?;
    c.command(json!({"op":"pen_path","layer":id,"nodes":[
        {"x":430,"y":325,"sharp":true},{"x":755,"y":325,"sharp":true}
    ],"style":{"color":"#14b9c5","size":26}}))?;
    c.check("中间右侧同一钢笔图层内有两条独立路径：上方紫色细线 8 像素，下方青色粗线 26 像素；颜色与大小可分别编辑。");
    c.label("镜面对称", 30.0, 385.0, 20.0)?;
    c.pen(
        "对称线 粉色 左右镜像",
        json!([
            {"x":85,"y":520},{"x":110,"y":442},{"x":168,"y":485}
        ]),
        json!({"color":"#de428c","size":15}),
        "normal",
        json!({"kind":"line","center":[200,480],"angle":std::f32::consts::FRAC_PI_2}),
    )?;
    c.check("左下粉色曲线关于 x=200 的竖直轴成左右镜像；保存的是带对称设置的一条路径。");
    c.label("二值钢笔（查看放大边缘）", 420.0, 385.0, 19.0)?;
    c.pen("二值钢笔 黑色 13像素", json!([
        {"x":440,"y":530,"sharp":true},{"x":575,"y":445,"sharp":true},{"x":745,"y":525,"sharp":true}
    ]), json!({"color":"#192338","size":13,"binary":true}), "normal", Value::Null)?;
    c.check("右下黑色折线完整。sumi 的二值线没有半透明边缘；该设置存于 sumi 私有 sbin 属性，源码说明 SAI 可能忽略它并显示抗锯齿，请单独记录 SAI 放大后的边缘表现。");
    Ok(c)
}

fn shapes(font: &str) -> Result<Case> {
    let mut c = Case::new("04-形状图层", "04  形状图层 / 填充与自由路径", font)?;
    for (name, kind, rect, color) in [
        (
            "矩形 红色填充",
            "rectangle",
            [40.0, 120.0, 240.0, 285.0],
            "#ed4260",
        ),
        (
            "椭圆 蓝色填充",
            "ellipse",
            [300.0, 120.0, 500.0, 285.0],
            "#328ae2",
        ),
        (
            "三角形 绿色填充",
            "triangle",
            [560.0, 120.0, 760.0, 285.0],
            "#24b684",
        ),
    ] {
        c.label(name, rect[0], 78.0, 21.0)?;
        c.figure(name, kind, rect, color)?;
        c.check(format!(
            "上方“{name}”是独立的形状图层，轮廓完整、内部填满，使用路径工具可选中轮廓。"
        ));
    }
    c.label("闭合自由路径：橙色不规则圆润图形", 40.0, 338.0, 22.0)?;
    let id = c.add(json!({"op":"add_shape_layer","name":"自由路径 橙色闭合填充"}))?;
    c.command(
        json!({"op":"add_figure_path","layer":id,"color":"#f19a2a","nodes":[
            {"x":60,"y":480},{"x":145,"y":402},{"x":250,"y":442},
            {"x":370,"y":405},{"x":450,"y":515},{"x":265,"y":550},{"x":115,"y":535}
        ]}),
    )?;
    c.check("下方“自由路径 橙色闭合填充”为形状图层，显示橙色不规则圆润封闭图形；七个自由路径节点可编辑。");
    Ok(c)
}

fn texts(font: &str) -> Result<Case> {
    let mut c = Case::new("05-文字", "05  可编辑文字 / 方向 · 字形 · 字号", font)?;
    let samples = [
        (
            "横排 中英文 32像素",
            "横排文字 SAI 2",
            40,
            105,
            32,
            false,
            false,
            false,
            "#287ed1",
        ),
        (
            "粗体 36像素",
            "粗体 Bold",
            40,
            205,
            36,
            true,
            false,
            false,
            "#d84365",
        ),
        (
            "斜体 36像素",
            "斜体 Italic",
            365,
            205,
            36,
            false,
            true,
            false,
            "#9d4acb",
        ),
        (
            "小字 24像素",
            "小字 Small 24",
            40,
            310,
            24,
            false,
            false,
            false,
            "#188b73",
        ),
        (
            "大字 48像素",
            "大字 Big 48",
            340,
            302,
            48,
            false,
            false,
            false,
            "#db8121",
        ),
        (
            "两行 中英文 30像素",
            "第一行 sumi\n第二行 中文 English",
            40,
            420,
            30,
            false,
            false,
            false,
            "#235b9c",
        ),
        (
            "竖排文字 32像素",
            "竖排文字",
            744,
            105,
            32,
            false,
            false,
            true,
            "#b13b86",
        ),
    ];
    for (name, text, x, y, size, bold, italic, vertical, color) in samples {
        c.add(json!({"op":"add_text_layer","name":name,"text":text,
            "font":font,"x":x,"y":y,"size":size,"bold":bold,"italic":italic,"vertical":vertical,"color":color}))?;
    }
    c.label("32 px / 横排", 40.0, 75.0, 18.0)?;
    c.label("36 px / 粗体与斜体", 40.0, 174.0, 18.0)?;
    c.label("24 px 与 48 px", 40.0, 277.0, 18.0)?;
    c.label("30 px / 两行", 40.0, 387.0, 18.0)?;
    c.check(format!("八个样本文字图层均保持文字类型、内容可编辑，字体栏为“{font}”；不应变成普通像素图层或丢字。标题和灰蓝色说明已合并为底部像素层。"));
    c.check("左上蓝色“横排文字 SAI 2”横向排列，中英文与数字完整，字号为 32。");
    c.check("右侧紫红色“竖排文字”沿竖直方向排列，竖排选项开启、字号 32；请特别记录汉字方向是否与 PNG 相同。");
    c.check("第二行左边红色“粗体 Bold”开启粗体，右边紫色“斜体 Italic”开启斜体，均为 36；字形应明显加粗/倾斜。");
    c.check("中间绿色“小字 Small 24”和橙色“大字 Big 48”分别为 24 与 48；大字约为小字的两倍大小。");
    c.check("下方蓝色文字保持两行，第一行“第一行 sumi”，第二行“第二行 中文 English”；换行位置及混排内容正确。");
    // A text layer with a non-identity matrix: rotated a quarter turn in place.
    let rotated = c.add(
        json!({"op":"add_text_layer","name":"旋转 90度 30像素","text":"旋转 90度",
        "font":font,"x":600,"y":400,"size":30,"color":"#3f8f3a"}),
    )?;
    c.command(json!({"op":"rotate_layer_90","layer":rotated,"clockwise":true}))?;
    c.label("旋转 90 度（顺时针）", 560.0, 551.0, 18.0)?;
    c.check("右下绿色“旋转 90度”顺时针转了 90 度（从上往下读，字头朝右），仍是可编辑的文字图层、字号 30；请记录 SAI 里它的方向和位置是否与 PNG 相同。");
    Ok(c)
}

fn effects(font: &str) -> Result<Case> {
    let mut c = Case::new(
        "06-纸张和效果",
        "06  纸张参数 / 水彩边界 / 颜色二值化",
        font,
    )?;
    c.label("纸张：仅保存参数", 35.0, 80.0, 20.0)?;
    let paper = c.block(
        "纸张 仅参数 强度65 比例120",
        None,
        [35.0, 135.0, 235.0, 335.0],
        "#e969a1",
    )?;
    c.command(json!({"op":"set_paper","layer":paper,"paper":{"name":PAPER,"strength":65,"scale":120,"flag":0}}))?;
    c.check(format!("左侧粉色矩形的“纸张 仅参数 强度65 比例120”层写有纸张名称 {PAPER}、强度 65%、比例 120%。未提供外部素材，所以 PNG 没有纸纹；请记录 SAI 是否保留这些参数、是否提示素材缺失。"));
    c.label("水彩边界：8 / 85", 295.0, 80.0, 20.0)?;
    let fringe = c.layer("水彩边界 宽8 强度85", None)?;
    c.command(json!({"op":"stroke","layer":fringe,"brush":{"size":110,"color":"#309ec9","density":0.65,"hardness":0.75},
        "points":[{"x":335,"y":195},{"x":435,"y":285}]}))?;
    c.command(json!({"op":"set_layer_effect","layer":fringe,"fringe":{"kind":"watr","width":8,"strength":85}}))?;
    c.check("中间蓝色斜向粗笔触的图层效果为“水彩边界”，宽度 8、强度 85；轮廓处有比内部更深的边界，与 PNG 对照。");
    c.label("颜色二值化：阈值50", 550.0, 80.0, 19.0)?;
    let binary = c.layer("颜色二值化 阈值50", None)?;
    c.command(json!({"op":"select_rect","x0":550,"y0":135,"x1":765,"y1":335}))?;
    c.command(json!({"op":"gradient","layer":binary,"from":[550,135],"to":[765,135],"start":"#1933cc","end":"#e6cc33"}))?;
    c.command(json!({"op":"deselect"}))?;
    c.command(json!({"op":"set_layer_effect","layer":binary,"binary":{"threshold":50,"extra":0}}))?;
    c.check("右侧矩形的图层效果为“颜色二值化”，阈值 50；蓝到黄的渐变变为边界分明的纯色块，分界位置与 PNG 一致。");
    c.label("纸纹不嵌入；此集不依赖本机 SAI 素材。", 35.0, 408.0, 23.0)?;
    c.label("检查效果参数，并对照上方三块图形。", 35.0, 458.0, 23.0)?;
    Ok(c)
}

fn grids(font: &str) -> Result<Case> {
    let mut c = Case::new("07-透视网格", "07  透视网格 / 辅助线不导出到 PNG", font)?;
    c.label("二点：默认 4 / 4 / 4", 35.0, 82.0, 22.0)?;
    c.label("三点：6 / 3 / 2，吸附交点", 400.0, 82.0, 22.0)?;
    let reference = c.block(
        "参照像素 彩色方块",
        None,
        [70.0, 185.0, 230.0, 335.0],
        "#ec526f",
    )?;
    c.region(reference, [320.0, 240.0, 480.0, 390.0], "#3296d7", false)?;
    c.region(reference, [570.0, 315.0, 730.0, 465.0], "#2abc91", false)?;
    c.add(json!({"op":"add_grid_layer","name":"二点透视 默认设置","points":2}))?;
    let id =
        c.add(json!({"op":"add_grid_layer","name":"三点透视 分割6-3-2 吸附交点","points":3}))?;
    let mut grid = PerspectiveGrid::new(3, WIDTH, HEIGHT);
    grid.divisions = [6, 3, 2];
    grid.snap = [2, 0];
    // Editing a command payload is permitted; the document is never mutated.
    c.editor.apply(Command::SetGrid { layer: id, grid })?;
    c.label(
        "逐个选中网格图层检查；对照 PNG 时关闭辅助线显示。",
        35.0,
        530.0,
        22.0,
    )?;
    c.check("“参照像素 彩色方块”位于两个网格图层下面，包含从左上到右下排列的红、蓝、绿三块。");
    c.check("“二点透视 默认设置”为二点透视网格图层：一个边长 400 像素、位于画布中央的正方形网格（两组边平行，和 SAI 新建网格时的形状相同），分割数 4/4/4、吸附为“无”。它不是活动网格：在 SAI 里它的行上“眼睛”位置的开关应是关的，画面上不显示；点一下那个开关后应显示出来，同时三点网格消失。");
    c.check("“三点透视 分割6-3-2 吸附交点”为三点透视网格图层，是文件里的活动网格：打开文件后画面上直接显示的就是它（透视的四边形加对面），分割数为 6/3/2，吸附选项为“交点”，可以编辑。");
    c.check("同一时间只有一个网格显示并起作用（SAI 的规则）。PNG 只有参照色块和说明文字，没有网格线；缺少 PNG 网格线不是丢失图层。");
    Ok(c)
}

fn combined(font: &str) -> Result<Case> {
    let mut c = Case::new("08-综合", "08  综合 / 多种图层同时保存", font)?;
    c.label("不透明度与锁", 30.0, 73.0, 19.0)?;
    let id = c.block(
        "普通 红色 50% 保护不透明度",
        None,
        [30.0, 110.0, 210.0, 175.0],
        "#ed3558",
    )?;
    c.command(json!({"op":"set_layer","layer":id,"opacity":0.5,"locks":{"alpha":true}}))?;
    let hidden = c.block(
        "隐藏 紫色小块",
        None,
        [30.0, 183.0, 210.0, 210.0],
        "#9e40c8",
    )?;
    c.command(json!({"op":"set_layer","layer":hidden,"visible":false}))?;
    c.check("左上红块不透明度为 50%、保护不透明度开启；其下方紫块所属图层隐藏，画面看不到紫块。");
    c.label("正片叠底 50%", 280.0, 73.0, 19.0)?;
    c.block(
        "混合底层 蓝色",
        None,
        [280.0, 110.0, 475.0, 195.0],
        "#62a2d5",
    )?;
    let blend = c.block(
        "正片叠底 50% 橙色",
        None,
        [315.0, 125.0, 445.0, 180.0],
        "#e99638",
    )?;
    c.command(json!({"op":"set_layer","layer":blend,"opacity":0.5,"blend":"multiply"}))?;
    c.check("上方中间蓝色底块覆盖橙色块，“正片叠底 50% 橙色”模式和不透明度正确。");
    c.label("文件夹与剪贴", 550.0, 73.0, 19.0)?;
    let folder = c.folder("穿透文件夹 综合剪贴", None, true)?;
    let base = c.layer("综合 底层圆", Some(folder))?;
    c.region(base, [575.0, 110.0, 730.0, 235.0], "#eec03c", true)?;
    let clip = c.block(
        "综合 剪贴蓝",
        Some(folder),
        [550.0, 150.0, 755.0, 190.0],
        "#2f82d8",
    )?;
    c.command(json!({"op":"set_layer","layer":clip,"clipping":true}))?;
    c.check("右上黄色椭圆和蓝带在穿透文件夹内，蓝层带剪贴标记，只在椭圆内显示。");
    c.label("蒙版：仅右半可见", 280.0, 235.0, 19.0)?;
    let mask = c.block(
        "综合 像素蒙版 左黑右白",
        None,
        [330.0, 270.0, 470.0, 335.0],
        "#ac4cd2",
    )?;
    c.half_mask(mask, true)?;
    c.check("中间紫色矩形的蒙版左黑右白，画面仅保留 x=400 右侧部分。");
    c.label("钢笔：笔压曲线", 30.0, 235.0, 19.0)?;
    c.pen("综合 钢笔 绿色笔压曲线", json!([
        {"x":40,"y":330,"pressure":0.2},{"x":115,"y":280,"pressure":0.6},{"x":210,"y":325,"pressure":1}
    ]), json!({"color":"#1aaa78","size":25}), "normal", Value::Null)?;
    c.check("左侧中间为独立钢笔图层，绿色曲线从左细到右粗。");
    c.label("形状：三角形", 550.0, 255.0, 19.0)?;
    c.figure(
        "综合 形状 橙色三角形",
        "triangle",
        [570.0, 295.0, 740.0, 405.0],
        "#f09524",
    )?;
    c.check("右侧中间橙色三角形为可编辑的形状图层。");
    c.add(
        json!({"op":"add_text_layer","name":"综合 文字 粗体混排","text":"文字 sumi 2",
        "font":font,"x":30,"y":430,"size":32,"bold":true,"color":"#315baf"}),
    )?;
    c.check(format!(
        "左下蓝色“文字 sumi 2”为可编辑粗体文字，字号 32、字体 {font}。"
    ));
    let paper = c.block(
        "综合 纸张仅参数",
        None,
        [30.0, 505.0, 215.0, 560.0],
        "#da71ad",
    )?;
    c.command(json!({"op":"set_paper","layer":paper,"paper":{"name":PAPER,"strength":65,"scale":120,"flag":0}}))?;
    c.label("纸张仅参数", 30.0, 568.0, 15.0)?;
    let fringe = c.layer("综合 水彩边界 宽6 强度80", None)?;
    c.command(json!({"op":"stroke","layer":fringe,"brush":{"size":65,"color":"#328fd1","density":0.65,"hardness":0.75},
        "points":[{"x":310,"y":475},{"x":420,"y":535}]}))?;
    c.command(json!({"op":"set_layer_effect","layer":fringe,"fringe":{"kind":"watr","width":6,"strength":80}}))?;
    c.label("水彩边界", 280.0, 568.0, 15.0)?;
    c.check(
        "底部粉色条只含纸张参数（强度65%、比例120%），中下蓝色斜笔触有水彩边界（宽6、强度80）。",
    );
    c.add(json!({"op":"add_grid_layer","name":"综合 二点透视 默认设置","points":2}))?;
    c.label("含二点网格辅助层", 545.0, 465.0, 20.0)?;
    c.label("网格不进入 PNG", 545.0, 505.0, 20.0)?;
    c.check("存在独立二点透视网格图层，分割 4/4/4、吸附无；辅助网格不在 PNG 内，比较画面时关闭辅助线显示。");
    Ok(c)
}

fn rulers(font: &str) -> Result<Case> {
    let mut c = Case::new(
        "09-尺规和改过笔压的钢笔",
        "09  透视尺 / 对称尺 / 改过笔压的钢笔 / 编号不连续",
        font,
    )?;
    // Pressure edits address nodes by id (the first node is 1), not index.
    // A deleted layer leaves a gap in the layer numbering, as after real editing.
    let gone = c.layer("将被删除", None)?;
    c.command(json!({"op":"delete_layer", "layer":gone}))?;
    c.label("透视尺：二点 / 三点（不进 PNG）", 35.0, 72.0, 20.0)?;
    c.add(json!({"op":"add_perspective_ruler_layer","name":"透视尺 二点 默认","points":2}))?;
    c.add(json!({"op":"add_perspective_ruler_layer","name":"透视尺 三点 默认","points":3}))?;
    c.check("有两个透视尺图层：“透视尺 二点 默认”（二点）和“透视尺 三点 默认”（三点），类型和点数正确，选中后可以拖动控制点编辑。PNG 里没有尺规线。");
    c.label(
        "对称尺：6 分割轴对称 / 3 分割（不进 PNG）",
        35.0,
        112.0,
        20.0,
    )?;
    c.add(json!({"op":"add_symmetry_ruler_layer","name":"对称尺 6分割 轴对称",
        "ruler":{"center":[200.5,330.5],"angle":0.0,"divisions":6,"mirror":true,"pixel_boundary":false}}))?;
    c.add(json!({"op":"add_symmetry_ruler_layer","name":"对称尺 3分割 无轴对称 当前",
        "ruler":{"center":[600.5,330.5],"angle":0.5,"divisions":3,"mirror":false,"pixel_boundary":true}}))?;
    c.check("“对称尺 6分割 轴对称”：中心约在 (200, 330)，分割数 6，轴对称开。它不是当前对称尺（同一时间只有一个起作用）。");
    c.check("“对称尺 3分割 无轴对称 当前”：中心约在 (600, 330)，分割数 3，轴对称关，旋转约 29°，“对齐像素边界”开；它是当前起作用的对称尺。");
    c.label("钢笔：右段一个笔压点，线在那里收细", 35.0, 430.0, 20.0)?;
    let pen = c.add(json!({"op":"add_pen_layer","name":"钢笔 右段笔压点 宽30% 浓度25%"}))?;
    let Outcome::PathAdded { path, .. } =
        c.command(json!({"op":"pen_path","layer":pen,"curve":"bezier",
        "nodes":[{"x":60,"y":530},{"x":380,"y":480},{"x":740,"y":540}],
        "style":{"color":"#2d6fcf","size":28}}))?
    else {
        bail!("pen_path did not add a path");
    };
    c.command(json!({"op":"edit_pen_pressure","layer":pen,"changes":[
        {"path":path,"node":2,"edit":{"op":"insert","at":0.5}},
        {"path":path,"node":2,"edit":{"op":"set","point":1,"channel":"density","value":0.25}},
        {"path":path,"node":2,"edit":{"op":"set","point":1,"channel":"width","value":0.3}}]}))?;
    c.check("底部蓝色钢笔线在右半段中间（约 x=560）收细到约三分之一粗，然后恢复。用编辑路径的笔压模式能看到那里有一个笔压点，宽度约 30%、浓度约 25%（这支笔的浓度不随笔压变，所以画面上不变淡）。");
    c.check("图层面板里没有“将被删除”这个图层（它在存盘前删掉了，文件里的图层编号因此不连续）；其余图层都正常。");
    Ok(c)
}

const BIG: u32 = sumi_core::document::MAX_SIDE;

/// 100000 x 100000 with marks at the corners and the centre. Pixels are compared
/// only around the marks: the whole canvas would be 40 GB as RGBA8.
fn big_canvas(
    output: &Path,
    font: &str,
    report: &mut String,
    checklist: &mut String,
) -> Result<bool> {
    let stem = "11-最大画布100000";
    let mut c = Case {
        stem,
        font: font.into(),
        editor: Editor::new(Document::new(BIG, BIG, Some(Color::WHITE))?),
        checks: Vec::new(),
    };
    let base = c.editor.document().layers[0].id;
    c.command(json!({"op":"set_layer", "layer":base, "name":"标记（像素）"}))?;
    let far = f64::from(BIG);
    let marks = [
        ("左上", 40.0, 40.0, "#e0284f"),
        ("右上", far - 640.0, 40.0, "#2a8de0"),
        ("中央", far / 2.0 - 300.0, far / 2.0 - 100.0, "#23a86b"),
        ("左下", 40.0, far - 240.0, "#d98a1c"),
        ("右下", far - 640.0, far - 240.0, "#8a3fd1"),
    ];
    let mut regions = Vec::new();
    for (name, x, y, color) in marks {
        c.region(base, [x, y, x + 600.0, y + 200.0], color, false)?;
        let font = c.font.clone();
        let id = c.add(json!({"op":"add_text_layer", "above":base, "name":"临时", "x":x + 20.0,
            "y":y + 60.0, "text":format!("{name} sumi"), "font":font, "size":60.0, "color":"#ffffff"}))?;
        c.command(json!({"op":"rasterize_layer", "layer":id}))?;
        c.command(json!({"op":"merge_down", "layer":id}))?;
        regions.push([x as u32 - 20, y as u32 - 20, x as u32 + 620, y as u32 + 220]);
    }
    let sai = output.join(format!("{stem}.sai2"));
    regular_output(&sai)?;
    let doc = c.editor.document();
    sumi_format::save(doc, &sai).with_context(|| format!("save {stem}"))?;
    let loaded = sumi_format::load(&sai).with_context(|| format!("read back {stem}"))?;
    let mut errors = Vec::new();
    if (loaded.doc.width, loaded.doc.height) != (BIG, BIG) {
        errors.push(format!("size {}x{}", loaded.doc.width, loaded.doc.height));
    }
    if layer_state(doc)? != layer_state(&loaded.doc)? {
        errors.push("layer state changed".into());
    }
    for (i, rect) in regions.iter().enumerate() {
        let (a, b) = (
            doc.render_region_rgba8(*rect),
            loaded.doc.render_region_rgba8(*rect),
        );
        let bad = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| a.abs_diff(**b) > 1)
            .count();
        if a.len() != b.len() || bad != 0 {
            errors.push(format!("mark {i}: {bad} channel values differ"));
        }
    }
    let size = std::fs::metadata(&sai)?.len();
    let status = if errors.is_empty() { "PASS" } else { "FAIL" };
    let line =
        format!("{stem}: {status}; {BIG}x{BIG}; file {size} bytes; 5 marked regions compared");
    println!("{line}");
    writeln!(report, "{line}")?;
    for warning in &loaded.warnings {
        writeln!(report, "  读入提示：{warning}")?;
    }
    for error in &errors {
        eprintln!("  {stem}: {error}");
        writeln!(report, "  {error}")?;
    }
    writeln!(checklist, "{stem}.sai2（没有 PNG：整张图太大）")?;
    writeln!(
        checklist,
        "自动读回核对：{status}；文件约 {:.1} MB。",
        size as f64 / 1e6
    )?;
    let checks = [
        "SAI 能打开，不报错，画布尺寸显示 100000×100000。（打开可能要一些时间、占不少内存，记一下大概多久。）",
        "四个角和正中央各有一个彩色矩形，上面有白字：左上红色“左上 sumi”、右上蓝色“右上 sumi”、中央绿色“中央 sumi”、左下橙色“左下 sumi”、右下紫色“右下 sumi”。其余全是白色。",
        "在 SAI 里随便画一笔、另存为新文件，不报错。",
    ];
    for (i, check) in checks.iter().enumerate() {
        writeln!(checklist, "11-{}  □ {check}", i + 1)?;
    }
    checklist.push('\n');
    Ok(errors.is_empty())
}

/// PSD copies of 01 and 02 for SAI's PSD reader. Pixels are compared after a
/// sumi read-back; layer types and ids are not, since PSD has no such fields.
fn psd_copies(
    output: &Path,
    font: &str,
    report: &mut String,
    checklist: &mut String,
) -> Result<bool> {
    let mut ok = true;
    writeln!(
        checklist,
        "10-PSD（01、02 两份的 PSD 版，和 01、02 的 PNG 对照）"
    )?;
    let builders: [(Builder, &str, &str); 2] = [
        (layers, "10a-图层基础", "01"),
        (folders, "10b-文件夹和蒙版", "02"),
    ];
    let mut n = 0;
    for (build, stem, what) in builders {
        let c = build(font)?;
        let psd = output.join(format!("{stem}.psd"));
        regular_output(&psd)?;
        let doc = c.editor.document();
        let notes =
            sumi_format::save_psd(doc, &psd, false).with_context(|| format!("save {stem}"))?;
        let loaded = sumi_format::load_psd(&psd).with_context(|| format!("read back {stem}"))?;
        let (a, b) = (doc.render_rgba8(), loaded.doc.render_rgba8());
        let bad = a
            .chunks(4)
            .zip(b.chunks(4))
            .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 1))
            .count();
        let pass = a.len() == b.len() && bad == 0;
        ok &= pass;
        let status = if pass { "PASS" } else { "FAIL" };
        let line = format!("{stem}.psd: {status}; {bad} pixels differ after sumi read-back");
        println!("{line}");
        writeln!(report, "{line}")?;
        for note in notes {
            writeln!(report, "  写出提示：{note}")?;
        }
        writeln!(checklist, "{stem}.psd：自动读回核对 {status}")?;
        n += 1;
        writeln!(
            checklist,
            "10-{n}  □ SAI 能打开 {stem}.psd，画面和 {what} 的 PNG 一样。"
        )?;
        n += 1;
        writeln!(
            checklist,
            "10-{n}  □ 图层面板和 {what} 的 .sai2 一样：图层名、顺序、文件夹层级、不透明度、混合模式、隐藏、剪贴、锁、蒙版都在。"
        )?;
    }
    checklist.push('\n');
    Ok(ok)
}

fn font_family() -> Result<String> {
    let installed = sumi_core::text::system_fonts();
    // Prefer YaHei, then use the renderer's existing fallback-family order.
    for preferred in [
        "Microsoft YaHei",
        "微软雅黑",
        "Segoe UI",
        "Arial",
        "SimSun",
        "Noto Sans CJK SC",
        "DejaVu Sans",
    ] {
        if let Some(name) = installed
            .iter()
            .find(|name| name.eq_ignore_ascii_case(preferred))
        {
            return Ok(name.clone());
        }
    }
    installed
        .into_iter()
        .next()
        .context("no installed outline font; cannot generate readable labels")
}

fn layer_state(doc: &Document) -> Result<Vec<Value>> {
    doc.layer_infos()
        .into_iter()
        .map(|info| {
            let layer = doc.layer(info.id)?;
            let mut value = serde_json::to_value(&info)?;
            // Sparse tile allocation is an implementation detail, not file
            // content. Compare layer and parent IDs as well as tree order.
            let object = value
                .as_object_mut()
                .context("LayerInfo is not an object")?;
            object.remove("tiles");
            value["properties"] = serde_json::to_value(&layer.props)?;
            if let Some(text) = &layer.text {
                value["text_content"] = json!({"origin":text.origin,"vertical":text.vertical,
                "matrix":text.matrix,"runs":text.runs});
            }
            if let Some(grid) = &layer.grid {
                value["grid_content"] = serde_json::to_value(grid.as_ref())?;
            }
            if let Some(pers) = &layer.pers {
                value["perspective_ruler"] = serde_json::to_value(pers.as_ref())?;
            }
            if let Some(symm) = &layer.symm {
                value["symmetry_ruler"] = serde_json::to_value(symm.as_ref())?;
            }
            Ok(value)
        })
        .collect()
}

fn differences(before: &Document, after: &Document) -> Result<Vec<String>> {
    let mut errors = Vec::new();
    if (before.width, before.height, before.background)
        != (after.width, after.height, after.background)
    {
        errors.push("canvas dimensions/background changed".into());
    }
    let (a, b) = (layer_state(before)?, layer_state(after)?);
    if a.len() != b.len() {
        errors.push(format!("layer count: {} -> {}", a.len(), b.len()));
    }
    for (i, (a, b)) in a.iter().zip(&b).enumerate() {
        if a != b {
            errors.push(format!("layer {i}: before={a}; after={b}"));
        }
    }
    let (a, b) = (before.render_rgba8(), after.render_rgba8());
    if a.len() != b.len() {
        errors.push(format!("RGBA byte count: {} -> {}", a.len(), b.len()));
    }
    let mut changed = 0;
    let mut samples = Vec::new();
    for (i, (a, b)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
    {
        // The file stores 15-bit channels; a blended 8-bit result may round
        // one step differently after loading.
        if a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1) {
            changed += 1;
            if samples.len() < 12 {
                samples.push(format!(
                    "({},{}): {a:?} -> {b:?}",
                    i % WIDTH as usize,
                    i / WIDTH as usize
                ));
            }
        }
    }
    if changed != 0 {
        errors.push(format!(
            "RGBA pixels changed: {changed}/{}; first differences: {}",
            WIDTH * HEIGHT,
            samples.join("; ")
        ));
    }
    Ok(errors)
}

fn write_text(path: &Path, text: &str) -> Result<()> {
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend(text.replace('\r', "").replace('\n', "\r\n").bytes());
    std::fs::write(path, bytes)?;
    Ok(())
}

fn regular_output(path: &Path) -> Result<()> {
    // Do not follow pre-existing output links to destinations outside the set.
    match std::fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            meta.file_type().is_file(),
            "output must be a regular file: {}",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn run(output: &Path) -> Result<()> {
    std::fs::create_dir_all(output).with_context(|| format!("create {}", output.display()))?;
    // No environment-configured or user SAI material directories are consulted.
    sumi_core::texture::set_roots(Vec::new());
    let font = font_family()?;
    println!("Font: {font}; canvas: {WIDTH}x{HEIGHT}; external assets: disabled");
    let mut checklist = String::from(
        "这是 sumi 生成的 SAI 2（2024-08-14）兼容性人工核对样本，除 11 号外画布均为 800×600。\n在 SAI 2 中逐个打开 .sai2，与旁边同名 .png 对照，按下面每条打勾；核对的是画面和可编辑图层属性。\n看到不一致请记下文件名和条目编号，并描述实际表现。\n\n",
    );
    writeln!(
        checklist,
        "使用字体：{font}（系统已安装字体；缺字回退沿用 sumi 的现有渲染器）。"
    )?;
    checklist.push_str("本工具未运行 SAI；sumi 读回通过不代表 SAI 兼容性已通过。\n编号前的方框供人工打勾；检查隐藏层/蒙版时，完成后恢复原状态再比图。\n\n");
    let mut report = format!(
        "字体：{font}\n画布：800×600；外部素材禁用。\n检查：图层数量、ID、树结构/顺序、名称、像素/文件夹/钢笔/形状/文字/网格类型、混合、不透明度、可见性、剪贴、蒙版有无/启用、锁、纸张/效果参数、文字内容/属性/矩阵、网格完整参数，以及每个合成 RGBA8 像素。\n\n"
    );
    let mut failures = 0;
    let builders: [fn(&str) -> Result<Case>; 9] = [
        layers, folders, pens, shapes, texts, effects, grids, combined, rulers,
    ];
    for build in builders {
        let c = build(&font)?;
        let sai = output.join(format!("{}.sai2", c.stem));
        let png = output.join(format!("{}.png", c.stem));
        for path in [&sai, &png, &sai.with_extension("sai2.tmp")] {
            regular_output(path)?;
        }
        let doc = c.editor.document();
        sumi_format::save(doc, &sai).with_context(|| format!("save {}", c.stem))?;
        // Load the actual on-disk file immediately, not the in-memory encoder output.
        let loaded = sumi_format::load(&sai).with_context(|| format!("read back {}", c.stem))?;
        io::write_png(doc, &png).with_context(|| format!("export {}", c.stem))?;
        let errors = differences(doc, &loaded.doc)?;
        let status = if errors.is_empty() { "PASS" } else { "FAIL" };
        let line = format!(
            "{}: {status}; layers={}; RGBA pixels={}",
            c.stem,
            doc.layer_infos().len(),
            WIDTH * HEIGHT
        );
        println!("{line}");
        writeln!(report, "{line}")?;
        for warning in &loaded.warnings {
            println!("  reader warning: {warning}");
            writeln!(report, "  读入提示：{warning}")?;
        }
        if !errors.is_empty() {
            failures += 1;
            for error in &errors {
                eprintln!("  {}: {error}", c.stem);
                writeln!(report, "  {error}")?;
            }
        }
        writeln!(checklist, "{}.sai2", c.stem)?;
        writeln!(
            checklist,
            "自动读回核对：{status}；含 {} 个图层（包括说明底层）。详情见“生成核对.txt”。",
            doc.layer_infos().len()
        )?;
        let number = &c.stem[..2];
        let mut checks = c.checks;
        checks.push("画面和同名 PNG 看起来一样（细微的边缘差别不算）".into());
        checks.push("在 SAI 里另存为一个新文件不报错".into());
        for (i, check) in checks.iter().enumerate() {
            writeln!(checklist, "{number}-{}  □ {check}", i + 1)?;
        }
        checklist.push('\n');
    }
    if !psd_copies(output, &font, &mut report, &mut checklist)? {
        failures += 1;
    }
    if !big_canvas(output, &font, &mut report, &mut checklist)? {
        failures += 1;
    }
    checklist.push_str("未包含\n");
    for (i, reason) in OMITTED.iter().enumerate() {
        writeln!(checklist, "未包含-{}  {reason}", i + 1)?;
    }
    checklist.push_str("\n尚待 SAI 实测\n二值钢笔的 sbin 是 sumi 私有属性，SAI 可能按抗锯齿显示；竖排文字字形方向、字体合成粗斜体和网格几何需实测。\n网格辅助线不参与普通图像合成；纸张样本只有参数。以上均不能用 PNG 单独证明其在 SAI 中的编辑行为。\n");
    writeln!(
        report,
        "\n结果：{} / 11 组读回通过。未运行 SAI。",
        11 - failures
    )?;
    for (name, text) in [("对照清单.txt", &checklist), ("生成核对.txt", &report)] {
        let path = output.join(name);
        regular_output(&path)?;
        write_text(&path, text)?;
    }
    // Keep all eight specimens and their diagnostics when a round trip fails,
    // then return a nonzero exit code rather than silently accepting differences.
    ensure!(
        failures == 0,
        "{failures}/11 groups failed round-trip validation; see 生成核对.txt"
    );
    println!("PASS: 11/11 groups; wrote 10 SAI2 + 9 PNG + 2 PSD + 2 reports");
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = args
        .next()
        .context("usage: compat_set <output-directory>")?;
    ensure!(
        args.next().is_none(),
        "usage: compat_set <output-directory>"
    );
    run(Path::new(&output))
}
