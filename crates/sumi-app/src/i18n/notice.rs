//! Problems and notes from sumi-core and sumi-format (`sumi_core::Notice`,
//! English when displayed as they are) in the interface language. The
//! keys are the Chinese sentences these places showed before.

use sumi_core::Notice;
use sumi_core::notice::{Lost, Memory};

use super::{tr, trf};

/// `n` in the interface language.
pub fn notice(n: &Notice) -> String {
    match n {
        Notice::OutOfMemory(what) => match what {
            Memory::Processing => tr("内存不足。请缩小处理区域。"),
            Memory::Resample => tr("内存不足。重采样后的图层或蒙版过大。"),
            Memory::Preview => tr("内存不足。预览超过 16777216 像素。"),
            Memory::BitmapDecode => tr("内存不足。位图解码需要完整像素缓冲。"),
            Memory::LayerTiles => tr("内存不足。图层实际展开的瓦片超过了解码像素上限。"),
            Memory::CompositePreview => tr("内存不足。合成预览超过了解码像素上限。"),
        }
        .to_owned(),
        Notice::CanvasTooWide { max } => trf("画布宽度超出上限（{max} 像素）。", &[("max", max)]),
        Notice::CanvasTooTall { max } => trf("画布高度超出上限（{max} 像素）。", &[("max", max)]),
        Notice::CanvasEmpty => tr("画布宽度和高度必须大于零。").to_owned(),
        Notice::TooManyLayers { max } => trf("图层数量将超出上限（{max} 个）。", &[("max", max)]),
        Notice::EdgeShiftTooLarge { max } => trf("每边调整量须在 ±{max} 像素内。", &[("max", max)]),
        Notice::FormatEmpty { format } => trf(
            "{format} 格式的宽度及高度必须大于零。",
            &[("format", format)],
        ),
        Notice::FormatTooLarge { format, max } => trf(
            "{format} 格式的宽度及高度的上限是 {max} 像素。",
            &[("format", format), ("max", max)],
        ),
        Notice::BmpTooLarge => tr("BMP 文件大小超过了 32 位长度字段的上限。").to_owned(),
        Notice::LayerRecordsTooLarge => tr("图层记录总量超过 256 MiB。").to_owned(),
        Notice::PixelsOutsideKept { layer } => {
            trf("“{layer}”有画布外的像素，已保留", &[("layer", layer)])
        }
        Notice::NotExported { layer, lost } => {
            let what: Vec<&str> = lost
                .iter()
                .map(|l| match l {
                    Lost::PaperTexture => tr("纸张质感"),
                    Lost::WatercolorEdge => tr("水彩边界"),
                    Lost::Binarize => tr("颜色二值化"),
                })
                .collect();
            trf(
                "“{layer}”的{what}未导出",
                &[("layer", layer), ("what", &what.join(tr("、")))],
            )
        }
        Notice::ExportedAsPixels { layer } => trf(
            "“{layer}”按像素导出，重新打开后无法再编辑路径或文字",
            &[("layer", layer)],
        ),
        Notice::LayerSkipped { layer } => trf(
            "“{layer}”为尺子或 sumi 无法绘制的图层，未导出",
            &[("layer", layer)],
        ),
        Notice::Sai1FileSkipped { path } => {
            trf("跳过 SAI Ver.1 虚拟文件 {path}", &[("path", path)])
        }
        Notice::Keyed { zh, args, .. } => {
            let args: Vec<(&str, &dyn std::fmt::Display)> = args
                .iter()
                .map(|(k, v)| (*k, v as &dyn std::fmt::Display))
                .collect();
            trf(zh, &args)
        }
        Notice::Text(text) => text.clone(),
    }
}

/// Each of `notices` in the interface language.
pub fn notices(notices: &[Notice]) -> Vec<String> {
    notices.iter().map(notice).collect()
}

/// An error in the interface language: the [`Notice`] anywhere in its chain
/// of causes (also inside an `io::Error`), a malformed SAI Ver.1 file, or
/// else the error as it reads.
pub fn error_text(e: &(dyn std::error::Error + 'static)) -> String {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cause {
        if let Some(n) = err.downcast_ref::<Notice>() {
            return notice(n);
        }
        if let Some(n) = err
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref())
            .and_then(|inner| inner.downcast_ref::<Notice>())
        {
            return notice(n);
        }
        if let Some(sumi_format::Error::MalformedSai1(detail)) =
            err.downcast_ref::<sumi_format::Error>()
        {
            return trf("无效的 SAI Ver.1 工程：{detail}", &[("detail", detail)]);
        }
        if let Some(sumi_core::Error::EmptyHistory(which)) = err.downcast_ref::<sumi_core::Error>()
        {
            return if *which == "redo" {
                tr("没有可重做的步骤")
            } else {
                tr("没有可撤销的步骤")
            }
            .into();
        }
        cause = err.source();
    }
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_in_chinese_read_as_before() {
        assert_eq!(
            notice(&Notice::CanvasTooWide { max: 100_000 }),
            "画布宽度超出上限（100000 像素）。"
        );
        let err = sumi_core::Error::from(Notice::OutOfMemory(Memory::Preview));
        assert_eq!(error_text(&err), "内存不足。预览超过 16777216 像素。");
        let io = std::io::Error::other(Notice::BmpTooLarge);
        assert_eq!(
            error_text(&sumi_format::Error::Io(io)),
            "BMP 文件大小超过了 32 位长度字段的上限。"
        );
        assert_eq!(
            notice(&Notice::NotExported {
                layer: "图层1".into(),
                lost: vec![Lost::PaperTexture, Lost::Binarize],
            }),
            "“图层1”的纸张质感、颜色二值化未导出"
        );
    }
}
