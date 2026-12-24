//! Resolve names before deserialization so omitted fields keep their meaning.

use std::collections::BTreeSet;

use serde_json::Value;
use sumi_core::Command;

use crate::args::{BrushMap, CommandInput};
use crate::presets::{UserPresets, complete_brush};

/// Shallow overrides preserve explicit nulls and replace nested settings together.
pub(crate) fn resolve_brush(
    mut brush: Value,
    brushes: &BrushMap,
    presets: &UserPresets,
    window: Option<&crate::window::WindowState>,
) -> Result<Value, String> {
    let mut overrides = serde_json::Map::new();
    let mut seen = BTreeSet::new();
    loop {
        let mut fields = brush.as_object().ok_or("brush must be an object")?.clone();
        let base = fields.remove("base");
        for (key, value) in fields {
            overrides.entry(key).or_insert(value);
        }
        let Some(base) = base else {
            return Ok(Value::Object(overrides));
        };
        let name = base.as_str().ok_or("brush.base must be a string")?;
        if !seen.insert(name.to_owned()) {
            return Err(format!("cyclic brush base {name:?}"));
        }
        let saved = || presets.list.iter().find(|(n, _, _)| n == name);
        brush = if is_window_base(name) {
            if let Some(window) = window {
                window.brush(name)?
            } else if name == "window"
                && let Some((_, _, brush)) = saved()
            {
                complete_brush(brush)
            } else {
                return Err("window brush bases require --attach".into());
            }
        } else if let Some(value) = brushes.get(name) {
            value.0.clone()
        } else if let Some((_, _, brush)) = saved() {
            complete_brush(brush)
        } else {
            let names: BTreeSet<_> = brushes
                .keys()
                .chain(presets.list.iter().map(|(name, _, _)| name))
                .collect();
            return Err(format!(
                "unknown brush base {name:?}; available names: {}",
                serde_json::to_string(&names).expect("names serialize")
            ));
        };
    }
}

pub(crate) fn is_window_base(name: &str) -> bool {
    name == "window" || name.starts_with("window:")
}

impl crate::SumiServer {
    // These three tools deserialize plain BrushParams (or validate cards individually).
    // Expand window bases before their usual brush validation.
    pub(crate) fn resolve_window_inputs(
        &self,
        request: &mut rmcp::model::CallToolRequestParams,
    ) -> Result<(), String> {
        let Some(args) = &mut request.arguments else {
            return Ok(());
        };
        let expand = |value: &mut Value| -> Result<(), String> {
            if value
                .get("base")
                .and_then(Value::as_str)
                .is_some_and(is_window_base)
            {
                *value = resolve_brush(
                    value.take(),
                    &BrushMap::new(),
                    &self.user_presets.lock().unwrap_or_else(|e| e.into_inner()),
                    self.window.as_deref(),
                )?;
            }
            Ok(())
        };
        match request.name.as_ref() {
            "scratch_paint" => {
                if let Some(strokes) = args.get_mut("strokes").and_then(Value::as_array_mut) {
                    for (i, stroke) in strokes.iter_mut().enumerate() {
                        if let Some(b) = stroke.get_mut("brush") {
                            expand(b).map_err(|e| format!("stroke {i}: {e}"))?;
                        }
                    }
                }
            }
            "preview_brush" => {
                if let Some(brushes) = args.get_mut("brushes").and_then(Value::as_array_mut) {
                    for (i, b) in brushes.iter_mut().enumerate() {
                        expand(b).map_err(|e| format!("brushes[{i}]: {e}"))?;
                    }
                }
            }
            "save_brush_preset" => {
                if let Some(b) = args.get_mut("brush") {
                    expand(b)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Resolve every brush before executing so malformed input cannot partly paint.
pub(crate) fn resolve_commands(
    commands: Vec<CommandInput>,
    brushes: &BrushMap,
    presets: &UserPresets,
    window: Option<&crate::window::WindowState>,
) -> Result<Vec<Command>, String> {
    commands
        .into_iter()
        .enumerate()
        .map(|(i, CommandInput(mut value))| {
            let resolve = || -> Result<Command, String> {
                // The window's way to carry a layer to another canvas. Its
                // data is a private encoding without a stable form, so it is
                // left out of the schema and must not work from here either.
                if value["op"] == "insert_layer_data" {
                    return Err("insert_layer_data is internal to the sumi window".into());
                }
                if value["op"] == "stroke"
                    && let Some(brush) = value.get_mut("brush")
                {
                    *brush = resolve_brush(brush.take(), brushes, presets, window)?;
                }
                serde_json::from_value(value).map_err(|e| e.to_string())
            };
            resolve().map_err(|e| format!("command {i}: {e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sumi_core::{BrushParams, ToolKind};

    #[test]
    fn batch_map_overrides_saved_presets_and_replaces_nested_objects() {
        let presets = UserPresets {
            list: vec![("fur".into(), String::new(), ToolKind::Watercolor.preset())],
            ..Default::default()
        };
        let brushes = serde_json::from_value(json!({"fur": {
            "tool":"brush", "size":30, "shape":{"name":"old", "strength":0.2}
        }}))
        .unwrap();
        let resolved = resolve_brush(
            json!({"base":"fur", "size":14,
            "color":"#7a3c1c", "shape":{"name":"new"}}),
            &brushes,
            &presets,
            None,
        )
        .unwrap();
        assert_eq!(
            resolved,
            json!({"tool":"brush", "size":14,
            "color":"#7a3c1c", "shape":{"name":"new"}})
        );
        let resolved = resolve_brush(
            json!({"base":"fur", "shape":null}),
            &brushes,
            &presets,
            None,
        )
        .unwrap();
        assert_eq!(resolved["shape"], Value::Null);
    }

    #[test]
    fn saved_preset_can_be_overridden() {
        let original = ToolKind::Watercolor.preset();
        let presets = UserPresets {
            list: vec![("wash".into(), String::new(), original.clone())],
            ..Default::default()
        };
        let value = resolve_brush(
            json!({"base":"wash", "size":14}),
            &BrushMap::new(),
            &presets,
            None,
        )
        .unwrap();
        let brush: BrushParams = serde_json::from_value(value).unwrap();
        assert_eq!(
            brush,
            BrushParams {
                size: 14.0,
                ..original
            }
        );
    }

    #[test]
    fn no_base_leaves_fields_and_tool_defaults_unchanged() {
        for value in [
            json!({}),
            json!({"tool":"watercolor"}),
            json!({"shape":null}),
        ] {
            assert_eq!(
                resolve_brush(
                    value.clone(),
                    &BrushMap::new(),
                    &UserPresets::default(),
                    None
                )
                .unwrap(),
                value
            );
        }
    }

    #[test]
    fn missing_name_lists_both_sources_and_cycles_are_rejected() {
        let presets = UserPresets {
            list: vec![("saved".into(), String::new(), BrushParams::default())],
            ..Default::default()
        };
        let brushes = serde_json::from_value(json!({"local":{}, "loop":{"base":"loop"}})).unwrap();
        let error = resolve_brush(json!({"base":"missing"}), &brushes, &presets, None).unwrap_err();
        for name in ["missing", "local", "saved"] {
            assert!(error.contains(name));
        }
        assert!(
            resolve_brush(json!({"base":"loop"}), &brushes, &presets, None)
                .unwrap_err()
                .contains("cyclic")
        );
        assert!(resolve_brush(json!({"base":null}), &brushes, &presets, None).is_err());
    }

    #[test]
    fn schemas_expose_base_without_losing_core_command_fields() {
        let schema = serde_json::to_value(schemars::schema_for!(crate::ApplyCommandsArgs)).unwrap();
        assert_eq!(
            schema["$defs"]["BrushInput"]["properties"]["base"]["type"],
            "string"
        );
        let variants = schema["$defs"]["CommandInput"]["oneOf"].as_array().unwrap();
        let stroke = variants
            .iter()
            .find(|v| v["properties"]["op"]["const"] == "stroke")
            .unwrap();
        assert_eq!(stroke["properties"]["brush"]["$ref"], "#/$defs/BrushInput");
        assert!(stroke["properties"]["points"].is_object());
    }
}
