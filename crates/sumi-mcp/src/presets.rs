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
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| {
                let name = p.get("name")?.as_str()?.to_string();
                let usage = p
                    .get("use")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let brush: BrushParams = serde_json::from_value(p.get("brush")?.clone()).ok()?;
                Some((name, usage, brush))
            })
            .collect();
        UserPresets {
            file: Some(file),
            list,
        }
    }

    pub(crate) fn json(&self) -> Vec<Value> {
        self.list
            .iter()
            .map(|(name, usage, brush)| {
                json!({ "name": name, "use": usage, "saved": true, "brush": complete_brush(brush) })
            })
            .collect()
    }

    /// Write the file (if any).
    pub(crate) fn store(&self) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if file.exists() {
            let bytes = sumi_core::io::read_small_file(file).map_err(|e| e.to_string())?;
            if serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v.get("presets").and_then(Value::as_array).map(Vec::len))
                .is_some_and(|n| n > 4096)
            {
                return Err("preset count exceeds 4096; original file was not overwritten".into());
            }
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&json!({ "presets": self.json() }))
            .map_err(|e| e.to_string())?;
        std::fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_presets_are_empty_and_not_overwritten() {
        let path =
            std::env::temp_dir().join(format!("sumi-preset-limits-{}.json", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(sumi_core::io::MAX_SETTINGS_BYTES + 1).unwrap();
        drop(file);
        let presets = UserPresets::load(path.clone());
        assert!(presets.list.is_empty());
        assert!(presets.store().is_err());
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            sumi_core::io::MAX_SETTINGS_BYTES + 1
        );
        let bytes = serde_json::to_vec(&json!({"presets": vec![json!({}); 4097]})).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let presets = UserPresets::load(path.clone());
        assert!(presets.list.is_empty());
        assert!(presets.store().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }
}
