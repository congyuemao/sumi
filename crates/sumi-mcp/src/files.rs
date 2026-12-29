//! File path helpers and shared application asset settings.

use std::path::PathBuf;

pub(super) fn absolute(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    if !p.is_absolute() {
        return Err(format!("path must be absolute, got {path:?}"));
    }
    if names_device(&p) {
        return Err(format!(
            "path must name a file, not a device or pipe: {path:?}"
        ));
    }
    Ok(p)
}

/// `\\.\...`, `\\?\pipe\...` and `\\server\pipe\...` count as absolute paths but
/// open consoles, disks and named pipes. Reading one can wait for ever while
/// the document is held, and a pipe's owner decides what is read. Elsewhere
/// devices and pipes are entries like any other, told apart by their type.
fn names_device(p: &std::path::Path) -> bool {
    use std::path::{Component, Prefix};
    #[cfg(unix)]
    if std::fs::metadata(p).is_ok_and(|m| !m.is_file() && !m.is_dir()) {
        return true;
    }
    let pipe = |share: &std::ffi::OsStr| {
        ["pipe", "mailslot"]
            .iter()
            .any(|s| share.eq_ignore_ascii_case(s))
    };
    match p.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::DeviceNS(_) | Prefix::Verbatim(_) => true,
            Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share) => pipe(share),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => false,
        },
        _ => false,
    }
}

/// Largest picture file read into memory: an uncompressed picture of the
/// most pixels the decoder takes, with room for its header.
const MAX_IMAGE_FILE: u64 = io::MAX_IMAGE_PIXELS as u64 * 4 + (1 << 20);

/// The bytes of a picture file named by a client.
pub(super) fn read_image(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let p = absolute(path)?;
    let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MAX_IMAGE_FILE {
        return Err(format!("the file is larger than {MAX_IMAGE_FILE} bytes"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    // `take`: the file may grow between the two calls
    std::fs::File::open(&p)
        .and_then(|f| f.take(MAX_IMAGE_FILE).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The window's saved settings. `SUMI_UI_CONFIG` (and the self-test) put them
/// elsewhere; everything here that follows the window must read this one file,
/// or names, materials and history rules come from two profiles.
pub(super) fn window_settings() -> Option<serde_json::Value> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let file = var("SUMI_SELFTEST")
        .map(|d| d.join("ui.json"))
        .or_else(|| var("SUMI_UI_CONFIG"))
        .or_else(|| sumi_core::dirs::config().map(|d| d.join("sumi").join("ui.json")))?;
    // bounded: the path may name anything
    let bytes = io::read_small_file(&file).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Use the settings of the sumi window that matter here (saved in
/// `%APPDATA%\sumi\ui.json`): the material folders (menu 其他 → SAI 素材文件夹,
/// `sai_assets`), so brush shapes, textures and paper resolve the same in
/// both programs, and the interface language (`language`), which names new
/// layers. Without them the defaults of `sumi_core::texture::roots` and the
/// system language apply.
pub fn use_app_asset_folders() {
    use sumi_core::names::{Lang, set_lang};
    let v = window_settings();
    // "auto" (or no setting) is the system language
    let language = v
        .as_ref()
        .and_then(|v| v.get("language"))
        .and_then(|l| serde_json::from_value::<Lang>(l.clone()).ok());
    set_lang(language.unwrap_or_else(Lang::system));
    let Some(v) = v else {
        return;
    };
    let roots: Vec<std::path::PathBuf> = v
        .get("sai_assets")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.as_str().map(std::path::PathBuf::from))
                .collect()
        })
        .unwrap_or_default();
    if !roots.is_empty() {
        sumi_core::texture::set_roots(roots);
    }
}

/// `.psd` / `.psb` (any case).
pub(super) fn is_photoshop(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("psd") || e.eq_ignore_ascii_case("psb"))
}

/// Whether `path` ends in one of `exts` (any case).
fn has_extension(path: &std::path::Path, exts: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

use serde_json::json;
use sumi_core::io;

use crate::SumiServer;
use crate::args::{ExportBitmapArgs, ExportJpegArgs, ExportPngArgs, FileArgs, SaveFileArgs};
use crate::response::{ToolResult, ok_json, tool_error};

impl SumiServer {
    pub(super) fn open_file_impl(&self, a: FileArgs) -> ToolResult {
        let path = match absolute(&a.path) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        let loaded = if let Some(format) = sumi_format::BitmapFormat::from_path(&path) {
            format.load(&path)
        } else if is_photoshop(&path) {
            sumi_format::load_psd(&path)
        } else {
            sumi_format::load(&path)
        };
        match loaded {
            Ok(loaded) => {
                let mut ed = self.lock();
                if let Err(e) = self.replace_document(&mut ed, loaded.doc, Some(&path)) {
                    return tool_error(e);
                }
                let mut info = Self::info_json(&ed);
                info["warnings"] = json!(loaded.warnings);
                ok_json(info)
            }
            Err(e) => tool_error(format!("could not open {}: {e}", path.display())),
        }
    }

    pub(super) fn save_file_impl(&self, a: SaveFileArgs) -> ToolResult {
        let path = match absolute(&a.path) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        // Any other name would be written as .sai2 under the wrong
        // extension (say "notes.txt"), silently replacing that file.
        if !has_extension(&path, &["sai2", "psd", "psb"]) {
            return tool_error(format!(
                "save_file writes .sai2, .psd or .psb; got {}",
                path.display()
            ));
        }
        if a.verify && is_photoshop(&path) {
            return tool_error("verify=true requires a .sai2 output path");
        }
        let doc = self.lock();
        let result = if is_photoshop(&path) {
            let big = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("psb"));
            let side = doc.document().width.max(doc.document().height);
            if !big && side > sumi_format::PSD_MAX_SIDE {
                return tool_error("A PSD image can be at most 30000 pixels wide and high.");
            }
            if big && side > 300_000 {
                return tool_error("A PSB image can be at most 300000 pixels wide and high.");
            }
            sumi_format::save_psd(doc.document(), &path, big)
        } else {
            sumi_format::save(doc.document(), &path).map(|()| Vec::new())
        };
        match result {
            Ok(notes) => {
                if let Some(r) = &self.recovery {
                    r.saved(&path);
                }
                let mut reply = json!({ "ok": true, "path": path, "notes": notes });
                if a.verify {
                    reply["verification"] = match sumi_format::load(&path) {
                        Ok(saved) => {
                            let mut report = crate::verify::compare(doc.document(), &saved.doc);
                            report["warnings"] = json!(saved.warnings);
                            report
                        }
                        Err(e) => {
                            json!({"error": format!("Saved file could not be reopened: {e}")})
                        }
                    };
                }
                ok_json(reply)
            }
            Err(e) => tool_error(format!("could not save {}: {e}", path.display())),
        }
    }

    pub(super) fn export_bitmap_impl(
        &self,
        format: sumi_format::BitmapFormat,
        a: ExportBitmapArgs,
    ) -> ToolResult {
        let path = match absolute(&a.path) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        let ext = format.extension();
        if !has_extension(&path, &[ext]) {
            return tool_error(format!(
                "export_{ext} writes .{ext} files; got {}",
                path.display()
            ));
        }
        let doc = self.lock().document().clone();
        match format.export(&doc, &path, a.alpha) {
            Ok(()) => ok_json(json!({"ok": true, "path": path})),
            Err(e) => tool_error(e),
        }
    }

    pub(super) fn export_jpeg_impl(&self, a: ExportJpegArgs) -> ToolResult {
        let path = match absolute(&a.path) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        if !has_extension(&path, &["jpg", "jpeg"]) {
            return tool_error(format!(
                "export_jpeg writes .jpg or .jpeg files; got {}",
                path.display()
            ));
        }
        let sampling = match a.subsampling.as_deref().unwrap_or("4:4:4") {
            "4:4:4" => sumi_format::Subsampling::Yuv444,
            "4:2:0" => sumi_format::Subsampling::Yuv420,
            "4:2:2" => sumi_format::Subsampling::Yuv422,
            "4:4:0" => sumi_format::Subsampling::Yuv440,
            _ => return tool_error("subsampling must be 4:4:4, 4:2:2, 4:4:0 or 4:2:0"),
        };
        let doc = self.lock().document().clone();
        match sumi_format::export_jpeg(&doc, &path, a.quality.unwrap_or(90), sampling) {
            Ok(()) => ok_json(json!({"ok":true,"path":path})),
            Err(e) => tool_error(e),
        }
    }

    pub(super) fn export_png_impl(&self, a: ExportPngArgs) -> ToolResult {
        let path = match absolute(&a.path) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        if !has_extension(&path, &["png"]) {
            return tool_error(format!(
                "export_png writes .png files; got {}",
                path.display()
            ));
        }
        match io::write_png(self.lock().document(), &path) {
            Ok(()) => ok_json(json!({ "ok": true, "path": path })),
            Err(e) => tool_error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_tools_validate_extensions_and_default_to_canvas_depth() {
        use sumi_core::{Document, Editor};
        use sumi_format::BitmapFormat;
        for background in [None, Some(sumi_core::Color::WHITE)] {
            let server =
                SumiServer::with_editor(Editor::new(Document::new(3, 1, background).unwrap()));
            for format in [BitmapFormat::Bmp, BitmapFormat::Tga] {
                let call = |path: &std::path::Path, alpha| {
                    server
                        .export_bitmap_impl(
                            format,
                            ExportBitmapArgs {
                                path: path.to_string_lossy().into_owned(),
                                alpha,
                            },
                        )
                        .unwrap()
                };
                let dest = std::env::temp_dir().join(format!(
                    "sumi-bitmap-tool-{}.{}",
                    std::process::id(),
                    format.extension().to_uppercase()
                ));
                assert_eq!(call(&dest.with_extension("png"), None).is_error, Some(true));
                assert_eq!(
                    call(std::path::Path::new("relative.bmp"), None).is_error,
                    Some(true)
                );
                for alpha in [None, Some(true), Some(false)] {
                    assert_ne!(call(&dest, alpha).is_error, Some(true));
                    let data = std::fs::read(&dest).unwrap();
                    assert_eq!(
                        data[if format == BitmapFormat::Bmp { 28 } else { 16 }],
                        if alpha.unwrap_or(background.is_none()) {
                            32
                        } else {
                            24
                        }
                    );
                }
                let path = dest.to_string_lossy().into_owned();
                let imported = SumiServer::new();
                let reply = imported
                    .open_file_impl(FileArgs { path: path.clone() })
                    .unwrap();
                assert_ne!(reply.is_error, Some(true));
                let place = serde_json::from_value(json!({"path": path})).unwrap();
                assert_ne!(
                    imported.place_image_impl(place).unwrap().is_error,
                    Some(true)
                );
                use base64::Engine;
                let bytes = std::fs::read(&dest).unwrap();
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                let inline = serde_json::from_value(json!({"png_base64": encoded})).unwrap();
                assert_ne!(
                    imported.place_image_impl(inline).unwrap().is_error,
                    Some(true)
                );
                let ed = imported.lock();
                assert_eq!((ed.document().width, ed.document().height), (3, 1));
                assert_eq!(ed.document().layers.len(), 3);
                std::fs::remove_file(dest).unwrap();
            }
        }
    }

    #[test]
    fn jpeg_rejects_bad_paths_quality_and_sampling() {
        let dir = std::env::temp_dir();
        let server = SumiServer::new();
        for (path, quality, subsampling) in [
            ("relative.jpg".into(), None, None),
            (dir.join("sumi-invalid-extension.png"), None, None),
            (dir.join("sumi-invalid-quality.jpg"), Some(0), None),
            (
                dir.join("sumi-invalid-sampling.jpeg"),
                Some(90),
                Some("4:1:1".into()),
            ),
        ] {
            let reply = server
                .export_jpeg_impl(ExportJpegArgs {
                    path: path.to_string_lossy().into_owned(),
                    quality,
                    subsampling,
                })
                .unwrap();
            assert_eq!(reply.is_error, Some(true));
        }
    }
}
