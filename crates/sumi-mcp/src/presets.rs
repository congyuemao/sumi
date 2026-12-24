//! Versioned, asset-free starting brushes. All settings are pinned here so
//! changes to the engine's new-tool defaults cannot change a preset silently.

use serde_json::{Value, json};
use sumi_core::brush::{BrushSpec, ToolKind};
use sumi_core::{BlendMode, BrushParams, Color};

pub(super) struct Preset {
    pub name: &'static str,
    pub usage: &'static str,
    pub brush: BrushParams,
}

/// BrushSpec omits absent assets; spell them out for a complete pasteable brush.
pub(super) fn complete_brush(brush: &BrushParams) -> Value {
    let mut value = serde_json::to_value(BrushSpec::from(brush.clone()))
        .expect("validated brush settings serialize");
    for field in ["shape", "texture", "scatter"] {
        value
            .as_object_mut()
            .unwrap()
            .entry(field)
            .or_insert(Value::Null);
    }
    value
}

pub(super) fn all() -> Vec<Preset> {
    let base = BrushParams {
        details: Box::default(),
        tool: ToolKind::Pencil,
        size: 40.0,
        color: Color([0x86, 0x35, 0x50]),
        density: 1.0,
        hardness: 1.0,
        min_size: 0.0,
        min_density: 0.0,
        size_by_pressure: true,
        density_by_pressure: false,
        spacing: 0.0,
        sharpness: 0.0,
        ver1_density: false,
        amplify: 0.0,
        blending: 0.0,
        dilution: 0.0,
        persistence: 0.0,
        blend_by_pressure: false,
        blur_pressure: 0.0,
        shape: None,
        texture: None,
        scatter: None,
        blend: BlendMode::Normal,
    };
    vec![
        Preset {
            name: "铺色",
            usage: "用于以边缘清楚、宽度稳定的实色笔触铺出大色块。",
            brush: BrushParams {
                size: 48.0,
                size_by_pressure: false,
                ..base.clone()
            },
        },
        Preset {
            name: "厚涂",
            usage: "用于用不透明的新颜色覆盖底色，并以压力控制笔触粗细。",
            brush: BrushParams {
                tool: ToolKind::Brush,
                size: 56.0,
                min_size: 0.15,
                ..base.clone()
            },
        },
        Preset {
            name: "柔和混色",
            usage: "用于在同一图层的已有色块之间柔化交界并向前拖色，空白处不落色。",
            brush: BrushParams {
                tool: ToolKind::Watercolor,
                size: 56.0,
                density: 0.8,
                hardness: 0.5,
                min_size: 0.4,
                density_by_pressure: true,
                blending: 1.0,
                dilution: 1.0,
                persistence: 0.75,
                ..base.clone()
            },
        },
        Preset {
            name: "点彩",
            usage: "用于沿路径落下一串分开的圆点（点彩、碎光、抠细节），底色从点间露出；它不是干刷，断续的干刷笔触需要鬃毛或纹理素材。",
            brush: BrushParams {
                size: 24.0,
                density: 0.65,
                hardness: 0.9,
                min_size: 0.2,
                density_by_pressure: true,
                spacing: 1.1,
                ..base.clone()
            },
        },
        Preset {
            name: "细线",
            usage: "用于描绘干净的细轮廓和随压力收尖的细节线条。",
            brush: BrushParams {
                size: 3.0,
                sharpness: 0.5,
                color: Color([0x29, 0x25, 0x31]),
                ..base.clone()
            },
        },
        Preset {
            name: "薄罩染",
            usage: "用于透明地叠加色调，保留底色并通过重复笔触逐步加深。",
            brush: BrushParams {
                size: 48.0,
                density: 0.22,
                hardness: 0.75,
                min_size: 0.5,
                density_by_pressure: true,
                ..base
            },
        },
    ]
}

pub(super) fn list() -> Value {
    json!({ "presets": all().into_iter().map(|p| json!({
        "name": p.name, "use": p.usage, "version": 1, "brush": complete_brush(&p.brush),
    })).collect::<Vec<_>>() })
}

/// Brushes the agent saved itself (save_brush_preset), kept in a JSON file
/// when the server has one so they outlive the session.
#[derive(Default)]
pub(crate) struct UserPresets {
    pub file: Option<std::path::PathBuf>,
    pub list: Vec<(String, String, BrushParams)>,
}

impl UserPresets {
    /// Read the presets file; a missing file is an empty list.
    pub(crate) fn load(file: std::path::PathBuf) -> Self {
        let list = sumi_core::io::read_small_file(&file)
            .ok()
            .and_then(|s| serde_json::from_slice::<Value>(&s).ok())
            .and_then(|v| v.get("presets").cloned())
            .and_then(|v| v.as_array().cloned())
            .filter(|v| v.len() <= 4096)
            .map(Self::read)
            .unwrap_or_default();
        UserPresets {
            file: Some(file),
            list,
        }
    }

    pub(crate) fn json(&self) -> Vec<Value> {
        self.list
            .iter()
            .map(|(name, usage, brush)| record(name, usage, brush))
            .collect()
    }

    /// Add or replace the brush `name` (`Some`), or forget it (`None`), here
    /// and in the file.
    ///
    /// Several programs share the file (one server per AI client), so each
    /// change is made to what the file holds *now*, under a lock, and never
    /// writes this server's older list over it. Records this version cannot
    /// read are carried along untouched. On an error neither the file nor
    /// this list has changed.
    pub(crate) fn change(
        &mut self,
        name: &str,
        brush: Option<(String, BrushParams)>,
    ) -> Result<(), String> {
        let missing = || format!("no saved preset {name:?}");
        let Some(file) = self.file.clone() else {
            let before = self.list.len();
            self.list.retain(|p| p.0 != name);
            match brush {
                Some((usage, brush)) => self.list.push((name.to_owned(), usage, brush)),
                None if self.list.len() == before => return Err(missing()),
                None => {}
            }
            return Ok(());
        };
        let failed = |e: std::io::Error| format!("cannot write {}: {e}", file.display());
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        let _lock = lock(&file).map_err(failed)?;
        let mut records = Self::records(&file)?;
        let before = records.len();
        records.retain(|p| p["name"] != *name);
        match &brush {
            Some((usage, brush)) => records.push(record(name, usage, brush)),
            None if records.len() == before => return Err(missing()),
            None => {}
        }
        let text = serde_json::to_string_pretty(&json!({ "presets": records }))
            .map_err(|e| e.to_string())?;
        // A whole new file under another name first: a program killed while
        // it writes must not leave half a list.
        let temp = file.with_extension("json.tmp");
        std::fs::write(&temp, text)
            .and_then(|()| std::fs::File::options().write(true).open(&temp)?.sync_all())
            .and_then(|()| std::fs::rename(&temp, &file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                failed(e)
            })?;
        self.list = Self::read(records);
        Ok(())
    }

    /// The file's records as they are; an absent file has none.
    fn records(file: &std::path::Path) -> Result<Vec<Value>, String> {
        if !file.exists() {
            return Ok(Vec::new());
        }
        let bytes = sumi_core::io::read_small_file(file).map_err(|e| e.to_string())?;
        let list = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|mut v| v.get_mut("presets").map(Value::take))
            .and_then(|v| match v {
                Value::Array(list) => Some(list),
                _ => None,
            });
        match list {
            Some(list) if list.len() > 4096 => {
                Err("preset count exceeds 4096; original file was not overwritten".into())
            }
            Some(list) => Ok(list),
            None => {
                // Not ours to repair, but a user may want it back.
                let kept = file.with_extension("json.damaged");
                std::fs::copy(file, &kept)
                    .map_err(|e| format!("cannot keep a copy of the damaged presets file: {e}"))?;
                Ok(Vec::new())
            }
        }
    }

    /// The records this version understands.
    fn read(records: Vec<Value>) -> Vec<(String, String, BrushParams)> {
        records
            .into_iter()
            .filter_map(|mut p| {
                let brush: BrushParams = serde_json::from_value(p.get_mut("brush")?.take()).ok()?;
                let text = |key: &str| p.get(key).and_then(Value::as_str).map(str::to_owned);
                Some((text("name")?, text("use").unwrap_or_default(), brush))
            })
            .collect()
    }
}

fn record(name: &str, usage: &str, brush: &BrushParams) -> Value {
    json!({ "name": name, "use": usage, "saved": true, "brush": complete_brush(brush) })
}

/// Hold the presets file for one change. The lock is a file beside it that
/// Windows opens for one program at a time and frees when that program ends,
/// however it ends; the empty file itself stays. A change takes milliseconds,
/// so a busy lock is tried again for a while.
fn lock(file: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let path = file.with_extension("json.lock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match options.open(&path) {
            // ERROR_SHARING_VIOLATION
            Err(e) if e.raw_os_error() == Some(32) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_presets_are_empty_and_not_overwritten() {
        let brush = || Some((String::new(), BrushParams::default()));
        let path =
            std::env::temp_dir().join(format!("sumi-preset-limits-{}.json", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(sumi_core::io::MAX_SETTINGS_BYTES + 1).unwrap();
        drop(file);
        let mut presets = UserPresets::load(path.clone());
        assert!(presets.list.is_empty());
        assert!(presets.change("new", brush()).is_err());
        assert!(presets.list.is_empty());
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            sumi_core::io::MAX_SETTINGS_BYTES + 1
        );
        let bytes = serde_json::to_vec(&json!({"presets": vec![json!({}); 4097]})).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let mut presets = UserPresets::load(path.clone());
        assert!(presets.list.is_empty());
        assert!(presets.change("new", brush()).is_err());
        assert!(presets.list.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path.with_extension("json.lock")).unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
