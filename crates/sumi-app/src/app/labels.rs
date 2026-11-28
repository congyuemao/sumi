//! Chinese tool, resampling and undo labels.

use super::*;
use crate::i18n::tr;

/// Tool names as in the Chinese PaintTool SAI.
pub fn tool_name(tool: ToolKind) -> &'static str {
    match tool {
        ToolKind::Pencil => tr("铅笔"),
        ToolKind::Airbrush => tr("喷枪"),
        ToolKind::Brush => tr("笔"),
        ToolKind::Watercolor => tr("水彩笔"),
        ToolKind::Marker => tr("马克笔"),
        ToolKind::Eraser => tr("橡皮擦"),
        ToolKind::Blur => tr("模糊"),
        ToolKind::Smudge => tr("涂抹"),
        ToolKind::Binary => tr("二值笔"),
        ToolKind::PixelPen => tr("像素画"),
        ToolKind::BinaryEraser => tr("二值橡皮擦"),
        ToolKind::Scatter => tr("散布"),
        ToolKind::EffectPen => tr("特效笔"),
    }
}

/// Resampling names (SAI's list).
pub fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Nearest => tr("最近邻"),
        Mode::Bilinear => tr("双线性"),
        Mode::Bicubic => tr("双三次"),
        Mode::Lanczos2 => "Lanczos 2",
        Mode::Lanczos3 => "Lanczos 3",
    }
}

/// The Chinese name of an undo step for the status bar (the core labels are
/// English because MCP clients read them too). Unknown labels pass through.
pub(super) fn zh_label(label: &str) -> &str {
    translated_command_label(label).unwrap_or(label)
}

fn translated_command_label(label: &str) -> Option<&'static str> {
    Some(match label {
        "canvas background" => tr("画布背景"),
        "select ellipse" => tr("椭圆选区"),
        "add shape layer" => tr("新建形状图层"),
        "figure" => tr("绘制图形"),
        "add text" => tr("添加文字"),
        "edit text" => tr("修改文字"),
        "add folder" => tr("新建图层组"),
        "add pen layer" => tr("新建钢笔图层"),
        "add symmetry ruler" => tr("新建对称尺"),
        "edit symmetry ruler" => tr("修改对称尺"),
        "materialize symmetry" => tr("对称实像转换为实体图形"),
        "add perspective ruler" => tr("新建透视尺"),
        "edit perspective ruler" => tr("修改透视尺"),
        "add perspective grid" => tr("新建透视网格"),
        "edit perspective grid" => tr("修改透视网格"),
        "pen line" => tr("钢笔线条"),
        "delete pen lines" => tr("删除钢笔线条"),
        "pen line style" => tr("修改线条"),
        "edit pen path" | "edit pen geometry" => tr("编辑路径"),
        "edit pen pressure" => tr("修改笔压"),
        "move pen lines" => tr("移动线条"),
        "rasterize layer" => tr("栅格化"),
        "add layer" => tr("新建图层"),
        "add mask" => tr("添加图层蒙版"),
        "apply mask" => tr("应用图层蒙版"),
        "brightness/contrast" => tr("亮度/对比度"),
        "bucket fill" => tr("油漆桶"),
        "layer effect color" => tr("特殊效果的显色"),
        "canvas print settings" => tr("更改尺寸与打印设置"),
        "trim canvas" => tr("裁剪"),
        "canvas resolution" => tr("更改图像大小"),
        "canvas size" => tr("更改画布大小"),
        "clear layer" => tr("清除图层"),
        "clear mask" => tr("清除蒙版"),
        "delete layer" => tr("删除图层"),
        "delete mask" => tr("删除图层蒙版"),
        "deselect" => tr("取消选择"),
        "duplicate layer" => tr("复制图层"),
        "copy layer from another canvas" => tr("从其他画布复制图层"),
        "fill mask" => tr("填充蒙版"),
        "fill" => tr("填充"),
        "flatten" => tr("拼合图像"),
        "flip canvas" => tr("翻转画布"),
        "flip layer" => tr("翻转图层"),
        "free deform" => tr("自由变形"),
        "gaussian blur" => tr("高斯模糊"),
        "gradient" => tr("渐变"),
        "grid warp" => tr("网格变形"),
        "group layers" => tr("图层编组"),
        "grow selection" => tr("扩展选区"),
        "feather selection" => tr("羽化选区"),
        "hue/saturation" => tr("色相/饱和度"),
        "invert mask" => tr("反转蒙版"),
        "invert selection" => tr("反选"),
        "layer properties" => tr("图层属性"),
        "paper texture" => tr("纸张质感"),
        "layer effect" => tr("特殊效果"),
        "outline" => tr("描边"),
        "luminance to opacity" => tr("亮度转换到不透明度"),
        "magic wand" => tr("魔棒"),
        "mask on/off" => tr("蒙版开关"),
        "mask stroke" => tr("蒙版绘画"),
        "merge down" => tr("合并图层"),
        "merge clipping group" => tr("合并剪贴蒙版"),
        "merge folder" => tr("合并图层组"),
        "merge visible" => tr("合并可见图层"),
        "move layer" => tr("移动图层"),
        "move" => tr("移动"),
        "paste" => tr("粘贴"),
        "rotate canvas" => tr("旋转画布"),
        "rotate layer" => tr("旋转图层"),
        "select all" => tr("全选"),
        "select by opacity" => tr("按不透明度选择"),
        "select polygon" => tr("套索"),
        "select rectangle" => tr("选择框"),
        "shrink selection" => tr("收缩选区"),
        "stroke" => tr("绘画"),
        "transfer down" => tr("向下转写"),
        "transform" => tr("变换"),
        "ungroup" => tr("解除编组"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_label_has_a_translation() {
        // Command::label is an exhaustive match returning string literals.
        let metadata = include_str!("../../../sumi-core/src/command/metadata.rs");
        let body = metadata
            .split_once("pub fn label(&self)")
            .unwrap()
            .1
            .split_once("\n    }")
            .unwrap()
            .0;
        let mut labels = body.split('"').skip(1).step_by(2).peekable();
        assert!(labels.peek().is_some());
        for label in labels {
            assert!(
                translated_command_label(label).is_some(),
                "missing command label: {label}"
            );
        }
    }
}
