//! Keep supplied fields intact until named brushes have been resolved.

use std::{borrow::Cow, collections::BTreeMap};

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::Deserialize;
use serde_json::{Value, json};
use sumi_core::{BrushParams, Command};

pub type BrushMap = BTreeMap<String, BrushInput>;

#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
pub struct BrushInput(pub Value);

impl Default for BrushInput {
    fn default() -> Self {
        Self(json!({}))
    }
}

impl JsonSchema for BrushInput {
    fn schema_name() -> Cow<'static, str> {
        "BrushInput".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = BrushParams::json_schema(generator);
        schema
            .get_mut("properties")
            .expect("brush schema has properties")["base"] = json!({
            "type": "string",
            "description": "Named brush: call's brushes map first, then saved presets; sibling fields override, nested objects replace as a whole."
        });
        schema
    }
}

#[derive(Debug, Deserialize)]
#[serde(transparent)]
pub struct CommandInput(pub Value);

impl JsonSchema for CommandInput {
    fn schema_name() -> Cow<'static, str> {
        "CommandInput".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = Command::json_schema(generator);
        // Retain the core command schema, changing only the MCP brush extension.
        if let Some(variants) = schema.get_mut("oneOf").and_then(Value::as_array_mut) {
            for variant in variants {
                if variant["properties"]["op"]["const"] == "stroke" {
                    variant["properties"]["brush"] =
                        generator.subschema_for::<BrushInput>().to_value();
                }
            }
        }
        schema
    }
}
