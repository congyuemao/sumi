//! Drive the server through a real MCP client over an in-memory pipe.

#[path = "e2e/window.rs"]
mod window;

use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};

#[tokio::test]
async fn canvas_changes_accept_editable_text_and_perspective_grids() {
    let client = connect().await;
    let (err, out) = call(&client, "new_document", json!({"width":160,"height":120})).await;
    assert!(!err, "{out:?}");
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({"commands":[
            {"op":"add_text_layer","x":20,"y":30,"text":"Sumi"},
            {"op":"add_grid_layer","points":3},
            {"op":"add_pen_layer"}
        ]}),
    )
    .await;
    assert!(!err, "{out:?}");
    for action in [
        json!({"action":"flip_horizontal"}),
        json!({"action":"rotate_cw"}),
        json!({"action":"resize","width":180,"height":140,"anchor":"bottom_right"}),
        json!({"action":"resample","width":90,"height":105,"mode":"nearest"}),
    ] {
        let (err, out) = call(&client, "change_canvas", action).await;
        assert!(!err, "{out:?}");
        let after = text_json(&out[0]);
        assert_eq!(after["layers"].as_array().unwrap().len(), 4);
        assert!(!call(&client, "undo", json!({})).await.0);
        assert!(!call(&client, "redo", json!({})).await.0);
        let (err, out) = call(&client, "document_info", json!({})).await;
        assert!(!err, "{out:?}");
        let got = text_json(&out[0]);
        assert_eq!(got["layers"], after["layers"]);
        assert_eq!(got["width"], after["width"]);
        assert_eq!(got["height"], after["height"]);
    }
    client.cancel().await.unwrap();
}
use sumi_mcp::SumiServer;

async fn connect() -> RunningService<RoleClient, ()> {
    connect_to(SumiServer::new()).await
}

async fn connect_to(server: SumiServer) -> RunningService<RoleClient, ()> {
    let (server_io, client_io) = tokio::io::duplex(1 << 22);
    tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("server starts");
        let _ = running.waiting().await;
    });
    ().serve(client_io).await.expect("client connects")
}

/// Call a tool; returns (is_error, content blocks as JSON).
async fn call(
    client: &RunningService<RoleClient, ()>,
    name: &'static str,
    args: Value,
) -> (bool, Vec<Value>) {
    let params =
        CallToolRequestParams::new(name).with_arguments(args.as_object().expect("object").clone());
    let result = client.call_tool(params).await.expect("transport ok");
    let v = serde_json::to_value(&result).unwrap();
    let is_error = v.get("isError").and_then(Value::as_bool).unwrap_or(false);
    (
        is_error,
        v["content"].as_array().cloned().unwrap_or_default(),
    )
}

fn text_json(block: &Value) -> Value {
    serde_json::from_str(block["text"].as_str().expect("text block")).expect("json text")
}

#[tokio::test]
async fn named_brushes_paint_with_overrides_and_saved_presets() {
    let client = connect().await;
    let (_, out) = call(&client, "new_document", json!({"width":64,"height":48})).await;
    let layer = text_json(&out[0])["layers"][0]["id"].clone();
    assert!(
        !call(
            &client,
            "save_brush_preset",
            json!({"name":"fur",
                "brush":{"tool":"pencil","size":6,"color":"#0000ff","size_by_pressure":false}
            })
        )
        .await
        .0
    );
    let (error, out) = call(
        &client,
        "apply_commands",
        json!({
            "brushes":{"fur":{"tool":"pencil","size":6,"color":"#ff0000","size_by_pressure":false}},
            "commands":[
                {"op":"stroke","layer":layer,"brush":{"base":"fur"},
                 "points":[{"x":5,"y":10},{"x":55,"y":10}]},
                {"op":"stroke","layer":layer,"brush":{"base":"fur","size":10,"color":"#00ff00"},
                 "points":[{"x":5,"y":26},{"x":55,"y":26}]}
            ], "preview":[0,0,64,48], "preview_size":128
        }),
    )
    .await;
    assert!(!error, "{out:?}");
    assert_eq!(text_json(&out[0])["applied"], 2);
    assert_eq!(text_json(&out[0])["preview"]["scale"], 2.0);
    assert!(
        !call(
            &client,
            "draw_stroke",
            json!({"layer":layer,
                "brush":{"base":"fur","size":4},
                "points":[{"x":5,"y":42},{"x":55,"y":42}]
            })
        )
        .await
        .0
    );
    for (y, color) in [(10, "#ff0000"), (26, "#00ff00"), (42, "#0000ff")] {
        let (error, out) = call(&client, "pick_color", json!({"layer":layer,"x":30,"y":y})).await;
        assert!(!error);
        let pixel = text_json(&out[0]);
        assert_eq!(pixel["color"], color);
        assert!(pixel["rgba"][3].as_u64().unwrap() > 200, "{pixel}");
    }
    let (error, out) = call(
        &client,
        "draw_stroke",
        json!({"layer":layer,
            "brush":{"base":"missing"}, "points":[{"x":1,"y":1}]
        }),
    )
    .await;
    assert!(error);
    let message = out[0]["text"].as_str().unwrap();
    assert!(message.contains("missing") && message.contains("fur"));
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn pressure_notes_reach_single_batch_and_partial_failure_replies() {
    let client = connect().await;
    let (_, out) = call(&client, "new_document", json!({"width":32,"height":32})).await;
    let layer = text_json(&out[0])["layers"][0]["id"].clone();
    let stroke = json!({"op":"stroke","layer":layer,"brush":{"tool":"brush","size":4},
        "points":[{"x":5,"y":16,"pressure":0.25},{"x":16,"y":16,"pressure":0.5},{"x":27,"y":16}]});
    let (error, out) = call(&client, "draw_stroke", stroke.clone()).await;
    assert!(!error);
    assert!(
        text_json(&out[0])["notes"][0]
            .as_str()
            .unwrap()
            .contains("1 of 3 points")
    );
    let (error, out) = call(
        &client,
        "apply_commands",
        json!({"commands":vec![stroke.clone();13],"dry_run":true}),
    )
    .await;
    assert!(!error);
    let body = text_json(&out[0]);
    let notes = body["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 11);
    assert!(notes[9].as_str().unwrap().starts_with("stroke 10:"));
    assert!(
        notes[10]
            .as_str()
            .unwrap()
            .starts_with("3 additional strokes")
    );
    let (error, out) = call(
        &client,
        "apply_commands",
        json!({"commands":[
            stroke, {"op":"fill","layer":999999,"color":"#ffffff"}
        ]}),
    )
    .await;
    assert!(error);
    assert_eq!(text_json(&out[0])["notes"].as_array().unwrap().len(), 1);
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn ellipse_selection_limits_paint_and_exposes_hard_edges() {
    let client = connect().await;
    let (_, out) = call(&client, "new_document", json!({"width":32,"height":32})).await;
    let layer = text_json(&out[0])["layers"][0]["id"].clone();
    let (error, out) = call(
        &client,
        "select",
        json!({"shape":"ellipse","rect":[28,26,4,6]}),
    )
    .await;
    assert!(!error, "{out:?}");
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([4, 6, 28, 26])
    );
    assert!(
        !call(
            &client,
            "fill_layer",
            json!({"layer":layer,"color":"#ff0000"})
        )
        .await
        .0
    );
    for (x, y, inside) in [(16, 16, true), (4, 6, false), (0, 16, false)] {
        let (_, out) = call(&client, "pick_color", json!({"layer":layer,"x":x,"y":y})).await;
        assert_eq!(text_json(&out[0])["rgba"][3], if inside { 255 } else { 0 });
    }
    let (_, out) = call(&client, "pick_color", json!({"layer":layer,"x":15,"y":6})).await;
    let alpha = text_json(&out[0])["rgba"][3].as_u64().unwrap();
    assert!(alpha > 0 && alpha < 255);
    assert!(
        !call(
            &client,
            "select",
            json!({"shape":"ellipse","rect":[4,6,28,26],"antialias":false})
        )
        .await
        .0
    );
    assert!(!call(&client,"apply_commands",json!({"commands":[
        {"op":"select_ellipse","x0":4,"y0":6,"x1":28,"y1":26,"combine":"subtract","antialias":false}
    ]})).await.0);
    let (_, out) = call(&client, "get_selection", json!({})).await;
    assert_eq!(text_json(&out[0])["selected"], false);
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn history_scope_and_authors_through_mcp() {
    let client = connect().await;
    call(&client, "new_document", json!({"width":32,"height":32})).await;
    let commands = ["one", "two", "three"].map(|name| json!({"op":"add_layer","name":name}));
    assert!(
        !call(&client, "apply_commands", json!({"commands":commands}))
            .await
            .0
    );
    let (_, out) = call(&client, "undo", json!({"scope":"step"})).await;
    let body = text_json(&out[0]);
    assert_eq!(body["steps"], 1);
    assert_eq!(body["history"].as_array().unwrap().len(), 1);
    assert_eq!(body["history"][0]["author"], "agent");
    let batch = body["history"][0]["batch"].clone();
    let (_, out) = call(&client, "document_info", json!({})).await;
    let body = text_json(&out[0]);
    assert_eq!(body["layers"].as_array().unwrap().len(), 3);
    assert_eq!(body["undo_step"]["author"], "agent");
    assert_eq!(body["undo_step"]["batch"], batch);
    let (_, out) = call(&client, "undo", json!({})).await;
    assert_eq!(text_json(&out[0])["history"].as_array().unwrap().len(), 2);
    let (_, out) = call(&client, "redo", json!({"scope":"step"})).await;
    assert_eq!(text_json(&out[0])["history"].as_array().unwrap().len(), 1);
    let (_, out) = call(&client, "redo", json!({"scope":"batch"})).await;
    assert_eq!(text_json(&out[0])["history"].as_array().unwrap().len(), 2);
    assert!(
        text_json(&out[0])["history"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["author"] == "agent" && s["batch"] == batch)
    );
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn attached_history_and_checkpoint_never_cross_user_steps() {
    use sumi_core::{Command, Document, Editor};
    let mut editor = Editor::new(Document::new(16, 16, None).unwrap());
    editor
        .apply(Command::AddLayer {
            name: Some("user".into()),
            above: None,
            parent: None,
        })
        .unwrap();
    let mut server = SumiServer::new();
    server.attach_editor(editor);
    let control = server.clone();
    let (server_io, client_io) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    let client = ().serve(client_io).await.unwrap();
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&out[0])["undo_step"]["author"], "user");
    call(
        &client,
        "checkpoint",
        json!({"action":"save","name":"before-user"}),
    )
    .await;
    // Ownership is idle between calls; emulate the user taking over.
    let mut editor = control.take_editor();
    editor.set_author(sumi_core::command::Author::User);
    editor
        .apply(Command::AddLayer {
            name: Some("user-2".into()),
            above: None,
            parent: None,
        })
        .unwrap();
    let mut control = control;
    control.attach_editor(editor);
    call(&client, "add_layer", json!({"name":"agent"})).await;
    let (_, out) = call(
        &client,
        "checkpoint",
        json!({"action":"restore","name":"before-user"}),
    )
    .await;
    let body = text_json(&out[0]);
    assert!(body["stopped"].as_str().unwrap().contains("user"));
    assert!(body["restored"].is_null());
    assert_eq!(body["history"][0]["author"], "agent");
    assert!(call(&client, "undo", json!({"steps":200})).await.0);
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&out[0])["layers"].as_array().unwrap().len(), 3);
    // Dropped history cannot be bypassed by restoring the checkpoint copy.
    let mut editor = control.take_editor();
    editor
        .apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap();
    editor.set_history_limit(1);
    control.attach_editor(editor);
    let (err, out) = call(
        &client,
        "checkpoint",
        json!({"action":"restore","name":"before-user"}),
    )
    .await;
    assert!(err, "{out:?}");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn text_tools_through_mcp() {
    let client = connect().await;
    assert!(
        !call(
            &client,
            "new_document",
            json!({"width":200,"height":100,"transparent":true})
        )
        .await
        .0
    );
    let (err, out) = call(&client, "add_text", json!({"x":20,"y":25,"text":"Hello"})).await;
    assert!(!err, "{out:?}");
    let added = text_json(&out[0]);
    let layer = added["layer"].as_u64().unwrap();
    let (err, out) = call(&client, "get_text", json!({"layer":layer})).await;
    assert!(!err);
    let t = text_json(&out[0]);
    assert_eq!(t["origin"], json!([20.0, 25.0]));
    assert_eq!(t["runs"][0]["text"], "Hello");
    assert_eq!(t["runs"][0]["font"], "Microsoft YaHei");
    assert!(t["bounds"].is_array());
    assert!(
        !call(
            &client,
            "set_text",
            json!({"layer":layer,"text":"Edited","x":40,"italic":true})
        )
        .await
        .0
    );
    let (_, out) = call(&client, "get_text", json!({"layer":layer})).await;
    let t = text_json(&out[0]);
    assert_eq!(t["runs"][0]["text"], "Edited");
    assert_eq!(t["runs"][0]["italic"], true);
    assert_eq!(t["origin"], json!([40.0, 25.0]));
    let (err, out) = call(&client, "list_fonts", json!({})).await;
    assert!(!err);
    assert!(text_json(&out[0])["fonts"].is_array());
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn enclosed_bucket_and_marked_wand_through_mcp() {
    let client = connect().await;
    let (err, out) = call(
        &client,
        "new_document",
        json!({"width":32,"height":32,"transparent":true}),
    )
    .await;
    assert!(!err);
    let dest = text_json(&out[0])["layers"][0]["id"].as_u64().unwrap();
    let mut rgba = Vec::new();
    for y in 0..32 {
        for x in 0..32 {
            let ring = (6..26).contains(&x)
                && (6..26).contains(&y)
                && (!(8..24).contains(&x) || !(8..24).contains(&y));
            rgba.extend(if ring { [0, 0, 0, 255] } else { [0; 4] });
        }
    }
    assert!(
        !call(
            &client,
            "apply_commands",
            json!({"commands":[
                {"op":"paste_image","x":0,"y":0,"width":32,"height":32,"rgba":rgba}
            ]})
        )
        .await
        .0
    );
    let (_, out) = call(&client, "document_info", json!({})).await;
    let ink = text_json(&out[0])["layers"][1]["id"].as_u64().unwrap();
    assert!(
        !call(
            &client,
            "set_layer",
            json!({"layer":ink,"selection_source":true})
        )
        .await
        .0
    );
    assert!(!call(&client,"bucket_fill",json!({"layer":dest,"x":16,"y":16,"color":"#ff0000","source":"marked","mode":"enclosed"})).await.0);
    for (x, y, color, alpha) in [
        (16, 16, "#ff0000", 1.0),
        (6, 16, "#000000", 0.0),
        (0, 0, "#000000", 0.0),
    ] {
        let (err, out) = call(&client, "pick_color", json!({"layer":dest,"x":x,"y":y})).await;
        assert!(!err);
        let px = text_json(&out[0]);
        assert_eq!(px["rgba"][3], json!((alpha * 255.0) as u8));
        if alpha > 0.0 {
            assert_eq!(px["color"], color);
        }
    }
    assert!(
        !call(
            &client,
            "select",
            json!({"shape":"wand","x":16,"y":16,"source":"marked","mode":"enclosed"})
        )
        .await
        .0
    );
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([8, 8, 24, 24])
    );
    assert!(!call(&client, "undo", json!({})).await.0);
    assert!(!call(&client, "undo", json!({})).await.0);
    let (_, out) = call(&client, "pick_color", json!({"layer":dest,"x":16,"y":16})).await;
    assert_eq!(text_json(&out[0])["rgba"][3], 0);
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn selection_stroke_limits_fill_and_undo_through_mcp() {
    let client = connect().await;
    let (_, out) = call(
        &client,
        "new_document",
        json!({"width":48,"height":32,"transparent":true}),
    )
    .await;
    let id = text_json(&out[0])["layers"][0]["id"].as_u64().unwrap();
    assert!(
        !call(
            &client,
            "draw_stroke",
            json!({"layer":99999,"target":"selection",
        "brush":{"tool":"marker","size":12,"density":1,"hardness":1,"size_by_pressure":false},
        "points":[{"x":10,"y":16},{"x":38,"y":16}]})
        )
        .await
        .0
    );
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert!(text_json(&out[0])["selection"].is_object());
    assert!(
        !call(&client, "fill_layer", json!({"layer":id,"color":"#ff0000"}))
            .await
            .0
    );
    let (_, out) = call(&client, "pick_color", json!({"layer":id,"x":24,"y":16})).await;
    assert!(text_json(&out[0])["rgba"][3].as_u64().unwrap() > 230);
    let (_, out) = call(&client, "pick_color", json!({"layer":id,"x":0,"y":0})).await;
    assert_eq!(text_json(&out[0])["rgba"][3], 0);
    assert!(!call(&client, "undo", json!({})).await.0);
    assert!(!call(&client, "undo", json!({})).await.0);
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert!(text_json(&out[0])["selection"].is_null());
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn new_mode_source_target_and_brush_values_are_in_tool_schemas() {
    let client = connect().await;
    let tools = client.list_all_tools().await.unwrap();
    for name in ["bucket_fill", "select", "draw_stroke"] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        let schema = serde_json::to_value(&tool.input_schema).unwrap();
        let encoded = schema.to_string();
        let variants = if name == "draw_stroke" {
            let items = &schema["properties"]["points"]["items"];
            let point = items["$ref"]
                .as_str()
                .and_then(|r| r.strip_prefix('#'))
                .and_then(|path| schema.pointer(path))
                .unwrap_or(items);
            assert!(point["properties"].get("tip_angle").is_some(), "{point}");
            vec!["selection", "blur", "smudge"]
        } else {
            vec!["connected", "enclosed", "all_similar", "marked"]
        };
        for variant in variants {
            fn contains_enum(value: &Value, needle: &str) -> bool {
                match value {
                    Value::Object(o) => {
                        o.get("enum")
                            .and_then(Value::as_array)
                            .is_some_and(|e| e.contains(&json!(needle)))
                            || o.get("const") == Some(&json!(needle))
                            || o.values().any(|v| contains_enum(v, needle))
                    }
                    Value::Array(a) => a.iter().any(|v| contains_enum(v, needle)),
                    _ => false,
                }
            }
            assert!(
                contains_enum(&schema, variant),
                "{name}: {variant} missing from {encoded}"
            );
        }
    }
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn lists_the_painting_tools() {
    let client = connect().await;
    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    for expected in [
        "new_document",
        "document_info",
        "add_layer",
        "draw_stroke",
        "apply_commands",
        "get_canvas",
        "undo",
        "export_png",
        "select",
        "modify_selection",
        "get_selection",
        "move_pixels",
        "transform_layer",
        "warp_layer",
        "grid_warp_layer",
        "flip_rotate_layer",
        "change_canvas",
        "add_folder",
        "group_layers",
        "ungroup",
        "merge_folder",
        "layer_mask",
        "get_layer_mask",
        "duplicate_layer",
        "merge_layers",
        "bucket_fill",
        "pick_color",
        "place_image",
        "adjust_hue_saturation",
        "adjust_brightness_contrast",
        "gaussian_blur",
        "gradient",
    ] {
        assert!(
            names.iter().any(|n| n == expected),
            "missing tool {expected}: {names:?}"
        );
    }
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn color_effect_tools_defaults_values_validation_and_undo() {
    let client = connect().await;
    let (err, out) = call(
        &client,
        "new_document",
        json!({"width":5,"height":3,"transparent":true}),
    )
    .await;
    assert!(!err);
    let info = text_json(&out[0]);
    let layer = info["layers"][0]["id"].as_u64().unwrap();
    let (err, _) = call(
        &client,
        "fill_layer",
        json!({"layer":layer,"color":"#ff0000"}),
    )
    .await;
    assert!(!err);
    for (tool, args, expected, label) in [
        (
            "adjust_hue_saturation",
            json!({"layer":layer,"hue":180}),
            "#00ffff",
            "hue/saturation",
        ),
        (
            "adjust_brightness_contrast",
            json!({"layer":layer,"brightness":100}),
            "#ffffff",
            "brightness/contrast",
        ),
        (
            "gaussian_blur",
            json!({"layer":layer}),
            "#ff0000",
            "gaussian blur",
        ),
        (
            "gradient",
            json!({"layer":layer,"from":[0.5,0.5],"to":[4.5,0.5],"start":"#0000ff"}),
            "#0000ff",
            "gradient",
        ),
    ] {
        let before = pixels(&client).await;
        let (err, _) = call(&client, tool, args).await;
        assert!(!err, "{tool}");
        let (err, out) = call(&client, "pick_color", json!({"layer":layer,"x":0,"y":0})).await;
        assert!(!err);
        assert_eq!(text_json(&out[0])["color"], expected);
        let after = pixels(&client).await;
        let (err, out) = call(&client, "undo", json!({})).await;
        assert!(!err);
        assert_eq!(text_json(&out[0])["undone"], label);
        assert_eq!(pixels(&client).await, before);
        assert!(!call(&client, "redo", json!({})).await.0);
        assert_eq!(pixels(&client).await, after);
        assert!(!call(&client, "undo", json!({})).await.0);
    }
    for tool in ["adjust_hue_saturation", "adjust_brightness_contrast"] {
        let before = pixels(&client).await;
        assert!(!call(&client, tool, json!({"layer":layer})).await.0);
        assert_eq!(pixels(&client).await, before);
    }
    for (tool, args) in [
        ("adjust_hue_saturation", json!({"layer":layer,"hue":181})),
        (
            "adjust_brightness_contrast",
            json!({"layer":layer,"contrast":101}),
        ),
        ("gaussian_blur", json!({"layer":layer,"radius":0})),
        (
            "gradient",
            json!({"layer":layer,"from":[0,0],"to":[0,0],"start":"#ffffff"}),
        ),
    ] {
        let before = pixels(&client).await;
        assert!(call(&client, tool, args).await.0);
        assert_eq!(pixels(&client).await, before);
    }
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn draw_look_undo_export() {
    let client = connect().await;

    let (err, out) = call(
        &client,
        "new_document",
        json!({ "width": 400, "height": 300 }),
    )
    .await;
    assert!(!err);
    let info = text_json(&out[0]);
    assert_eq!(info["width"], 400);

    let (err, out) = call(&client, "add_layer", json!({ "name": "ink" })).await;
    assert!(!err);
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();

    let (err, _) = call(
        &client,
        "draw_stroke",
        json!({
            "layer": layer,
            "points": [{ "x": 20, "y": 150 }, { "x": 200, "y": 40, "pressure": 0.6 }, { "x": 380, "y": 150, "pressure": 0.2 }],
            "brush": { "size": 24, "color": "#d03030", "min_size": 0.2 }
        }),
    )
    .await;
    assert!(!err);

    // Several strokes in one call, plus a bad one that must stop the batch.
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": [
            { "op": "stroke", "layer": layer, "points": [{ "x": 50, "y": 250 }, { "x": 350, "y": 250 }] },
            { "op": "stroke", "layer": layer, "brush": { "tool": "watercolor", "size": 30, "color": "#2060c0" },
              "points": [{ "x": 30, "y": 200 }, { "x": 370, "y": 260, "pressure": 0.8 }] },
            { "op": "set_layer", "layer": layer, "opacity": 0.8 },
            { "op": "stroke", "layer": 9999, "points": [{ "x": 1, "y": 1 }] }
        ]}),
    )
    .await;
    assert!(err);
    assert_eq!(text_json(&out[0])["applied"], 3);

    // Unknown brush fields (like the old `opacity`) are rejected.
    let (err, _) = call(
        &client,
        "draw_stroke",
        json!({ "layer": layer, "points": [{ "x": 1, "y": 1 }], "brush": { "opacity": 0.5 } }),
    )
    .await;
    assert!(err);

    let (err, out) = call(&client, "get_canvas", json!({ "max_size": 200 })).await;
    assert!(!err);
    assert_eq!(out[1]["type"], "image");
    assert_eq!(out[1]["mimeType"], "image/png");
    assert_eq!(text_json(&out[0])["image"], json!([200, 150]));

    // the failed batch kept its first three commands as one undo step
    let (err, out) = call(&client, "undo", json!({})).await;
    assert!(!err);
    assert_eq!(text_json(&out[0])["undone"], "apply_commands");

    let path = std::env::temp_dir().join(format!("sumi-e2e-{}.png", std::process::id()));
    let (err, _) = call(&client, "export_png", json!({ "path": path })).await;
    assert!(!err);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let _ = std::fs::remove_file(&path);

    let (err, out) = call(&client, "export_png", json!({ "path": "relative.png" })).await;
    assert!(err, "relative paths are refused: {out:?}");

    client.cancel().await.unwrap();
}

/// Export the canvas and decode it: (width, height, straight RGBA8).
async fn pixels(client: &RunningService<RoleClient, ()>) -> (u32, u32, Vec<u8>) {
    let path = std::env::temp_dir().join(format!(
        "sumi-e2e-sel-{}-{:?}.png",
        std::process::id(),
        std::thread::current().id()
    ));
    let (err, out) = call(client, "export_png", json!({ "path": path })).await;
    assert!(!err, "{out:?}");
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let _ = std::fs::remove_file(&path);
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let o = ((y * img.0 + x) * 4) as usize;
    img.2[o..o + 4].try_into().unwrap()
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

#[tokio::test]
async fn selection_limits_painting_and_moves_with_pixels() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 200, "height": 100 }),
    )
    .await;
    let (_, out) = call(&client, "add_layer", json!({ "name": "ink" })).await;
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();

    // nothing selected yet
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&out[0])["selection"], Value::Null);

    let (err, out) = call(
        &client,
        "select",
        json!({ "shape": "rect", "rect": [10, 10, 30, 20] }),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([10, 10, 30, 20])
    );
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([10, 10, 30, 20])
    );

    // fill and a stroke across the canvas only change the selected pixels
    let (err, _) = call(
        &client,
        "fill_layer",
        json!({ "layer": layer, "color": "#ff0000" }),
    )
    .await;
    assert!(!err);
    let (err, _) = call(
        &client,
        "draw_stroke",
        json!({ "layer": layer, "brush": { "size": 30, "color": "#0000ff" },
                "points": [{ "x": 0, "y": 50 }, { "x": 200, "y": 50 }] }),
    )
    .await;
    assert!(!err);
    let img = pixels(&client).await;
    assert_eq!(at(&img, 15, 15), RED);
    assert_eq!(at(&img, 40, 15), WHITE);
    assert_eq!(
        at(&img, 100, 50),
        WHITE,
        "the stroke is outside the selection"
    );

    // the mask as a picture
    let (err, out) = call(
        &client,
        "get_selection",
        json!({ "image": true, "max_size": 100 }),
    )
    .await;
    assert!(!err);
    let info = text_json(&out[0]);
    assert_eq!(info["selected"], true);
    assert_eq!(info["bounds"], json!([10, 10, 30, 20]));
    assert_eq!(info["image"], json!([100, 50]));
    assert_eq!(out[1]["type"], "image");
    let (_, out) = call(&client, "get_selection", json!({})).await;
    assert_eq!(out.len(), 1, "no image unless asked");

    // move the selected part: pixels and selection go together
    let (err, out) = call(
        &client,
        "move_pixels",
        json!({ "layer": layer, "dx": 100, "dy": 50 }),
    )
    .await;
    assert!(!err);
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([110, 60, 130, 70])
    );
    let img = pixels(&client).await;
    assert_eq!(at(&img, 115, 65), RED);
    assert_eq!(at(&img, 15, 15), WHITE);

    // scale ×2 around the selection's middle (120, 65)
    let (err, out) = call(
        &client,
        "transform_layer",
        json!({ "layer": layer, "scale_x": 2, "scale_y": 2, "mode": "nearest" }),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([100, 55, 140, 75])
    );
    let img = pixels(&client).await;
    assert_eq!(at(&img, 101, 56), RED);
    assert_eq!(at(&img, 139, 74), RED);

    // both forms at once are refused
    let (err, _) = call(
        &client,
        "transform_layer",
        json!({ "layer": layer, "matrix": [1, 0, 0, 0, 1, 0], "rotate_degrees": 10 }),
    )
    .await;
    assert!(err);

    // invert, then deselect
    let (_, out) = call(&client, "modify_selection", json!({ "action": "invert" })).await;
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([0, 0, 200, 100])
    );
    let (err, _) = call(&client, "modify_selection", json!({ "action": "grow" })).await;
    assert!(err, "grow needs pixels");
    let (err, _) = call(&client, "modify_selection", json!({ "action": "feather" })).await;
    assert!(err, "feather needs radius");
    let (err, out) = call(
        &client,
        "modify_selection",
        json!({ "action": "feather", "radius": 4 }),
    )
    .await;
    assert!(!err, "{out:?}");
    // the inverted selection already spans the canvas; feathering keeps it there
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([0, 0, 200, 100])
    );
    let (_, out) = call(&client, "modify_selection", json!({ "action": "deselect" })).await;
    assert_eq!(text_json(&out[0])["selection"], Value::Null);

    // magic wand on the merged picture picks the red block
    let (err, out) = call(
        &client,
        "select",
        json!({ "shape": "wand", "x": 120, "y": 65, "tolerance": 8 }),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([100, 55, 140, 75])
    );
    let (err, _) = call(&client, "select", json!({ "shape": "wand", "x": 1 })).await;
    assert!(err, "the wand needs y");
    let (err, out) = call(
        &client,
        "select",
        json!({ "shape": "polygon", "points": [[0, 0], [50, 0], [0, 50]], "combine": "add" }),
    )
    .await;
    assert!(!err);
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([0, 0, 140, 75])
    );
    let (_, out) = call(
        &client,
        "select",
        json!({ "shape": "layer_opacity", "layer": layer }),
    )
    .await;
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([100, 55, 140, 75])
    );

    // flip the selected part within its bounds, warp, grid warp
    let (err, _) = call(
        &client,
        "flip_rotate_layer",
        json!({ "layer": layer, "action": "flip_vertical" }),
    )
    .await;
    assert!(!err);
    let (err, out) = call(
        &client,
        "warp_layer",
        json!({ "layer": layer, "corners": [[0, 0], [40, 0], [40, 20], [0, 20]], "mode": "nearest" }),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(
        text_json(&out[0])["selection"]["bounds"],
        json!([0, 0, 40, 20])
    );
    let img = pixels(&client).await;
    assert_eq!(at(&img, 20, 10), RED);
    assert_eq!(at(&img, 120, 65), WHITE);
    let (err, out) = call(
        &client,
        "grid_warp_layer",
        json!({ "layer": layer, "cols": 2, "rows": 2, "kind": "mesh",
                "nodes": [{ "col": 1, "row": 1, "dx": 4, "dy": 3 }] }),
    )
    .await;
    assert!(!err, "{out:?}");
    let (err, _) = call(
        &client,
        "grid_warp_layer",
        json!({ "layer": layer, "cols": 2, "rows": 2, "nodes": [{ "col": 3, "row": 0 }] }),
    )
    .await;
    assert!(err, "node outside the grid");

    // undo walks back through all of it, selection included
    let (_, out) = call(&client, "undo", json!({})).await;
    assert_eq!(text_json(&out[0])["undone"], "grid warp");
    let (_, out) = call(&client, "undo", json!({})).await;
    assert_eq!(text_json(&out[0])["undone"], "free deform");
    let (_, out) = call(&client, "get_selection", json!({})).await;
    assert_eq!(text_json(&out[0])["bounds"], json!([100, 55, 140, 75]));

    client.cancel().await.unwrap();
}

#[tokio::test]
async fn canvas_changes_and_batched_selection_commands() {
    let client = connect().await;
    let (_, created) = call(
        &client,
        "new_document",
        json!({ "width": 300, "height": 200 }),
    )
    .await;
    let layer = text_json(&created[0])["layers"][0]["id"].as_u64().unwrap();
    // a red block at the top-left, via one batch with a selection
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": [
            { "op": "select_rect", "x0": 0, "y0": 0, "x1": 10, "y1": 10 },
            { "op": "fill", "layer": layer, "color": "#ff0000" },
            { "op": "select_wand", "x": 5, "y": 5, "source": { "layer": layer } },
            { "op": "grow_selection", "pixels": 2 },
            { "op": "invert_selection" },
            { "op": "deselect" },
            { "op": "move_pixels", "layer": layer, "dx": 1, "dy": 1 },
            { "op": "move_pixels", "layer": layer, "dx": -1, "dy": -1 },
            { "op": "rotate_layer_90", "layer": layer, "clockwise": true },
            { "op": "rotate_layer_90", "layer": layer, "clockwise": false }
        ]}),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(text_json(&out[0])["applied"], 10);
    assert_eq!(at(&pixels(&client).await, 5, 5), RED);

    // the selection is removed by canvas changes
    call(&client, "select", json!({ "shape": "all" })).await;
    let (err, out) = call(&client, "change_canvas", json!({ "action": "rotate_cw" })).await;
    assert!(!err);
    let info = text_json(&out[0]);
    assert_eq!(
        (info["width"].as_u64(), info["height"].as_u64()),
        (Some(200), Some(300))
    );
    assert_eq!(info["selection"], Value::Null);
    let img = pixels(&client).await;
    assert_eq!((img.0, img.1), (200, 300));
    assert_eq!(at(&img, 195, 5), RED);

    let (err, out) = call(
        &client,
        "change_canvas",
        json!({ "action": "resize", "width": 220, "height": 310, "anchor": "bottom_right" }),
    )
    .await;
    assert!(!err);
    assert_eq!(text_json(&out[0])["width"], 220);
    assert_eq!(at(&pixels(&client).await, 215, 15), RED);

    let (err, out) = call(
        &client,
        "change_canvas",
        json!({ "action": "resample", "width": 440, "height": 620, "mode": "nearest" }),
    )
    .await;
    assert!(!err);
    assert_eq!(text_json(&out[0])["height"], 620);
    let img = pixels(&client).await;
    assert_eq!(at(&img, 430, 30), RED);
    assert_eq!(at(&img, 10, 600), WHITE);

    let (err, _) = call(
        &client,
        "change_canvas",
        json!({ "action": "resize", "width": 10 }),
    )
    .await;
    assert!(err, "resize needs both sides");
    let (err, _) = call(
        &client,
        "change_canvas",
        json!({ "action": "resample", "width": 100001, "height": 10 }),
    )
    .await;
    assert!(err, "too large");
    let (err, _) = call(
        &client,
        "change_canvas",
        json!({ "action": "flip_horizontal" }),
    )
    .await;
    assert!(!err);

    // undo restores the size and the selection from before the rotation
    for _ in 0..4 {
        call(&client, "undo", json!({})).await;
    }
    let (_, out) = call(&client, "document_info", json!({})).await;
    let info = text_json(&out[0]);
    assert_eq!(
        (info["width"].as_u64(), info["height"].as_u64()),
        (Some(300), Some(200))
    );
    assert_eq!(info["selection"]["bounds"], json!([0, 0, 300, 200]));
    assert_eq!(at(&pixels(&client).await, 5, 5), RED);

    client.cancel().await.unwrap();
}

/// The entry of `id` in document_info's flat layer list.
async fn layer_info(client: &RunningService<RoleClient, ()>, id: u64) -> Value {
    let (_, out) = call(client, "document_info", json!({})).await;
    text_json(&out[0])["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn folders_and_masks() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 100, "height": 60 }),
    )
    .await;
    let (err, out) = call(&client, "add_folder", json!({ "name": "F" })).await;
    assert!(!err, "{out:?}");
    let f = text_json(&out[0])["layer"].as_u64().unwrap();
    let (err, out) = call(
        &client,
        "add_layer",
        json!({ "name": "inner", "parent": f }),
    )
    .await;
    assert!(!err, "{out:?}");
    let l = text_json(&out[0])["layer"].as_u64().unwrap();
    let (err, _) = call(
        &client,
        "fill_layer",
        json!({ "layer": l, "color": "#ff0000" }),
    )
    .await;
    assert!(!err);
    // the tree as a flat list with parents
    let info = layer_info(&client, l).await;
    assert_eq!(
        (
            &info["parent"],
            &info["depth"],
            &info["index"],
            &info["kind"]
        ),
        (&json!(f), &json!(1), &json!(0), &json!("raster"))
    );
    let fi = layer_info(&client, f).await;
    assert_eq!(
        (&fi["kind"], &fi["children"]),
        (&json!("folder"), &json!(1))
    );
    // painting a folder is refused
    let (err, out) = call(
        &client,
        "fill_layer",
        json!({ "layer": f, "color": "#000000" }),
    )
    .await;
    assert!(err && out[0]["text"].as_str().unwrap().contains("folder"));

    // a mask hiding the left half
    let (err, out) = call(
        &client,
        "layer_mask",
        json!({ "layer": l, "action": "add" }),
    )
    .await;
    assert!(!err, "{out:?}");
    call(
        &client,
        "select",
        json!({ "shape": "rect", "rect": [0, 0, 50, 60] }),
    )
    .await;
    let (err, out) = call(
        &client,
        "fill_layer",
        json!({ "layer": l, "color": "#000000", "target": "mask" }),
    )
    .await;
    assert!(!err, "{out:?}");
    call(&client, "modify_selection", json!({ "action": "deselect" })).await;
    let img = pixels(&client).await;
    assert_eq!(at(&img, 10, 10), WHITE, "hidden");
    assert_eq!(at(&img, 80, 10), RED);
    let info = layer_info(&client, l).await;
    assert_eq!(
        (&info["has_mask"], &info["mask_enabled"]),
        (&json!(true), &json!(true))
    );
    let (err, out) = call(
        &client,
        "get_layer_mask",
        json!({ "layer": l, "max_size": 50 }),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(text_json(&out[0])["image"], json!([50, 30]));
    assert_eq!(out[1]["mimeType"], "image/png");
    // switched off, and back on
    call(
        &client,
        "layer_mask",
        json!({ "layer": l, "action": "disable" }),
    )
    .await;
    assert_eq!(at(&pixels(&client).await, 10, 10), RED);
    call(
        &client,
        "layer_mask",
        json!({ "layer": l, "action": "enable" }),
    )
    .await;
    // the eraser reveals along its path
    let (err, out) = call(
        &client,
        "draw_stroke",
        json!({ "layer": l, "target": "mask", "brush": { "tool": "eraser", "size": 12 },
                "points": [{ "x": 0, "y": 30 }, { "x": 99, "y": 30 }] }),
    )
    .await;
    assert!(!err, "{out:?}");
    let img = pixels(&client).await;
    assert_eq!(at(&img, 10, 30), RED);
    assert_eq!(at(&img, 10, 10), WHITE);

    // pass-through is for folders
    let (err, _) = call(
        &client,
        "set_layer",
        json!({ "layer": f, "pass_through": true }),
    )
    .await;
    assert!(!err);
    assert_eq!(layer_info(&client, f).await["pass_through"], true);
    let (err, _) = call(
        &client,
        "set_layer",
        json!({ "layer": l, "pass_through": true }),
    )
    .await;
    assert!(err);

    // save and open: the tree and the mask come back
    let path = std::env::temp_dir().join(format!("sumi-e2e-tree-{}.sai2", std::process::id()));
    let (err, out) = call(
        &client,
        "save_file",
        json!({ "path": path, "verify": true }),
    )
    .await;
    assert!(!err, "{out:?}");
    let report = &text_json(&out[0])["verification"];
    for key in [
        "count_match",
        "ids_match",
        "names_match",
        "properties_match",
        "order_match",
    ] {
        assert_eq!(report[key], true, "{report}");
    }
    let masked = report["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == l)
        .unwrap();
    assert!(masked["mask_15"]["max_channel_delta"].as_u64().unwrap() <= 1);
    let before = pixels(&client).await;
    let (err, out) = call(&client, "open_file", json!({ "path": path })).await;
    assert!(!err, "{out:?}");
    let _ = std::fs::remove_file(&path);
    let opened = text_json(&out[0]);
    assert_eq!(opened["warnings"], json!([]));
    let layers = opened["layers"].as_array().unwrap();
    let folder = layers.iter().find(|x| x["name"] == "F").unwrap();
    assert_eq!(
        (&folder["kind"], &folder["pass_through"]),
        (&json!("folder"), &json!(true))
    );
    let inner = layers.iter().find(|x| x["name"] == "inner").unwrap();
    assert_eq!(
        (&inner["parent"], &inner["has_mask"]),
        (&folder["id"], &json!(true))
    );
    let after = pixels(&client).await;
    assert_eq!(
        (at(&after, 10, 10), at(&after, 10, 30)),
        (at(&before, 10, 10), at(&before, 10, 30))
    );
    let (f, l) = (
        folder["id"].as_u64().unwrap(),
        inner["id"].as_u64().unwrap(),
    );

    // moving out of the folder, grouping, ungrouping, merging, in a batch
    let (err, out) = call(
        &client,
        "move_layer",
        json!({ "layer": l, "parent": null, "index": 2 }),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(layer_info(&client, l).await["depth"], 0);
    let (err, out) = call(
        &client,
        "move_layer",
        json!({ "layer": f, "parent": f, "index": 0 }),
    )
    .await;
    assert!(err, "a folder cannot go into itself: {out:?}");
    let (err, out) = call(
        &client,
        "group_layers",
        json!({ "layers": [l], "name": "G" }),
    )
    .await;
    assert!(!err, "{out:?}");
    let g = text_json(&out[0])["layer"].as_u64().unwrap();
    assert_eq!(layer_info(&client, l).await["parent"], g);
    let (err, _) = call(&client, "ungroup", json!({ "folder": g })).await;
    assert!(!err);
    assert_eq!(layer_info(&client, g).await, Value::Null);
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": [
            { "op": "apply_mask", "layer": l },
            { "op": "move_layer", "layer": l, "parent": f, "index": 0 },
            { "op": "set_layer", "layer": f, "pass_through": false },
            { "op": "merge_folder", "folder": f },
            { "op": "add_folder", "name": "empty" }
        ]}),
    )
    .await;
    assert!(!err, "{out:?}");
    let merged = layer_info(&client, f).await;
    assert_eq!(
        (&merged["kind"], &merged["has_mask"]),
        (&json!("raster"), &json!(false))
    );
    let img = pixels(&client).await;
    assert_eq!(at(&img, 10, 30), RED);
    assert_eq!(at(&img, 10, 10), WHITE);
    let (err, _) = call(
        &client,
        "layer_mask",
        json!({ "layer": f, "action": "apply" }),
    )
    .await;
    assert!(err, "no mask left to apply");

    client.cancel().await.unwrap();
}

/// The daily-drawing tools: bucket, picker, locks, duplicate and merge.
#[tokio::test]
async fn bucket_picker_locks_and_merging() {
    let client = connect().await;
    let (e, _) = call(&client, "new_document", json!({"width": 40, "height": 40})).await;
    assert!(!e);
    let (_, c) = call(&client, "document_info", json!({})).await;
    let base = text_json(&c[0])["layers"][0]["id"].as_u64().unwrap();
    // a black outline, then the bucket inside it
    for r in [
        [10, 10, 30, 12],
        [10, 28, 30, 30],
        [10, 10, 12, 30],
        [28, 10, 30, 30],
    ] {
        call(&client, "select", json!({"shape": "rect", "rect": r})).await;
        call(
            &client,
            "fill_layer",
            json!({"layer": base, "color": "#000000"}),
        )
        .await;
    }
    call(&client, "modify_selection", json!({"action": "deselect"})).await;
    let (e, c) = call(
        &client,
        "bucket_fill",
        json!({"layer": base, "x": 20, "y": 20, "color": "#ff0000"}),
    )
    .await;
    assert!(!e, "{c:?}");
    let (_, c) = call(&client, "pick_color", json!({"x": 20, "y": 20})).await;
    assert_eq!(text_json(&c[0])["color"], "#ff0000");
    let (_, c) = call(
        &client,
        "pick_color",
        json!({"x": 5, "y": 5, "layer": base}),
    )
    .await;
    assert_eq!(
        text_json(&c[0])["rgba"][3],
        0,
        "outside the outline is empty"
    );
    // a paint lock refuses painting; document_info reports it
    let (e, _) = call(
        &client,
        "set_layer",
        json!({"layer": base, "locks": {"paint": true}}),
    )
    .await;
    assert!(!e);
    let (e, c) = call(
        &client,
        "fill_layer",
        json!({"layer": base, "color": "#00ff00"}),
    )
    .await;
    assert!(
        e && c[0]["text"].as_str().unwrap().contains("locked"),
        "{c:?}"
    );
    let info = layer_info(&client, base).await;
    assert_eq!(info["locks"]["paint"], true);
    call(&client, "set_layer", json!({"layer": base, "locks": {}})).await;
    // duplicate, then merge the copy back down
    let (_, c) = call(&client, "duplicate_layer", json!({"layer": base})).await;
    let copy = text_json(&c[0])["layer"].as_u64().unwrap();
    let (_, c) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&c[0])["layers"].as_array().unwrap().len(), 2);
    let (e, c) = call(&client, "merge_layers", json!({"mode": "down"})).await;
    assert!(e, "down needs a layer: {c:?}");
    let (e, _) = call(
        &client,
        "merge_layers",
        json!({"mode": "down", "layer": copy}),
    )
    .await;
    assert!(!e);
    let (_, c) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&c[0])["layers"].as_array().unwrap().len(), 1);
    let (e, c) = call(&client, "merge_layers", json!({"mode": "flatten"})).await;
    assert!(!e);
    assert!(text_json(&c[0])["layer"].is_u64());
    let (_, c) = call(&client, "pick_color", json!({"x": 20, "y": 20})).await;
    assert_eq!(
        text_json(&c[0])["color"],
        "#ff0000",
        "flattening keeps the look"
    );
    // a 2x1 PNG placed at (1, 1) on a new layer
    let png = sumi_core::io::encode_png(&[0, 0, 255, 255, 0, 255, 0, 128], 2, 1).unwrap();
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let (e, c) = call(
        &client,
        "place_image",
        json!({"png_base64": b64, "x": 1, "y": 1}),
    )
    .await;
    assert!(!e, "{c:?}");
    let placed = text_json(&c[0])["layer"].as_u64().unwrap();
    let (_, c) = call(
        &client,
        "pick_color",
        json!({"x": 1, "y": 1, "layer": placed}),
    )
    .await;
    assert_eq!(text_json(&c[0])["rgba"], json!([0, 0, 255, 255]));
    let (_, c) = call(
        &client,
        "pick_color",
        json!({"x": 2, "y": 1, "layer": placed}),
    )
    .await;
    assert_eq!(text_json(&c[0])["rgba"], json!([0, 255, 0, 128]));
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn get_canvas_zooms_draws_a_grid_and_strokes_nudge_to_look() {
    let client = connect().await;
    let (_, out) = call(&client, "add_layer", json!({})).await;
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let stroke = json!({ "op": "stroke", "layer": layer, "points": [{ "x": 100, "y": 100 }, { "x": 300, "y": 120 }] });

    // A few strokes: no reminder yet.
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": vec![stroke.clone(); 4] }),
    )
    .await;
    assert!(!err);
    assert_eq!(out.len(), 1);
    // Past the threshold the result carries a hint to look.
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": vec![stroke.clone(); 10] }),
    )
    .await;
    assert!(!err);
    assert!(
        out[1]["text"].as_str().unwrap().contains("get_canvas"),
        "{out:?}"
    );

    let (err, out) = call(
        &client,
        "get_canvas",
        json!({ "region": [80, 80, 330, 140], "grid": 50, "max_size": 1000 }),
    )
    .await;
    assert!(!err, "{out:?}");
    let info = text_json(&out[0]);
    assert_eq!(info["region"], json!([80, 80, 330, 140]));
    assert_eq!(info["image"], json!([1000, 240]));
    assert_eq!(info["scale"], json!(4.0));
    assert_eq!(info["grid"], json!(50));
    assert_eq!(out[1]["type"], "image");

    // Looking resets the count.
    let (_, out) = call(
        &client,
        "draw_stroke",
        json!({ "layer": layer, "points": [{ "x": 1, "y": 1 }, { "x": 9, "y": 9 }] }),
    )
    .await;
    assert_eq!(out.len(), 1);

    let (err, _) = call(
        &client,
        "get_canvas",
        json!({ "region": [500, 500, 500, 600] }),
    )
    .await;
    assert!(err, "empty regions are refused");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn pen_layer_lines_through_mcp() {
    let client = connect().await;
    let (err, out) = call(&client, "add_pen_layer", json!({})).await;
    assert!(!err, "{out:?}");
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let (err, out) = call(
        &client,
        "pen_path",
        json!({"layer":layer,"nodes":[
            {"x":100,"y":100,"pressure":0.2},
            {"x":300,"y":160},
            {"x":500,"y":100,"pressure":0.2}
        ],"style":{"size":8,"color":"#c80000"}}),
    )
    .await;
    assert!(!err, "{out:?}");
    let path = text_json(&out[0])["path"].as_u64().unwrap();
    let (err, out) = call(&client, "get_pen_paths", json!({"layer":layer})).await;
    assert!(!err);
    let paths = text_json(&out[0])["paths"].clone();
    assert_eq!(paths.as_array().unwrap().len(), 1);
    assert_eq!(paths[0]["id"].as_u64(), Some(path));
    assert_eq!(paths[0]["nodes"].as_array().unwrap().len(), 3);
    let geometry = |operation| json!({"layer":layer,"action":"geometry","geometry":operation});
    let (err, out) = call(
        &client,
        "edit_pen_paths",
        geometry(json!({"operation":"duplicate","path":path,"delta":[0,100]})),
    )
    .await;
    assert!(!err, "{out:?}");
    let copy = text_json(&out[0])["path"].as_u64().unwrap();
    let (err, out) = call(
        &client,
        "edit_pen_paths",
        geometry(json!({"operation":"connect",
        "from":{"path":path,"node":2},"to":{"path":copy,"node":2}})),
    )
    .await;
    assert!(!err, "{out:?}");
    let joined = text_json(&out[0])["path"].as_u64().unwrap();
    let (_, out) = call(&client, "get_pen_paths", json!({"layer":layer})).await;
    let data = text_json(&out[0]);
    assert_eq!(data["paths"][0]["id"], joined);
    assert_eq!(data["paths"][0]["nodes"].as_array().unwrap().len(), 6);
    assert!(!call(&client, "undo", json!({"steps":2})).await.0);
    let node = paths[0]["nodes"][0]["id"].as_u64().unwrap();
    let edit =
        |e| json!({"layer":layer, "paths":[path], "node":node, "action":"pressure", "edit":e});
    let (err, out) = call(
        &client,
        "edit_pen_paths",
        edit(json!({"op":"insert","at":0.4})),
    )
    .await;
    assert!(!err, "{out:?}");
    let (_, out) = call(&client, "get_pen_paths", json!({"layer":layer})).await;
    let point = text_json(&out[0])["paths"][0]["nodes"][0]["pressure_points"][0]["id"]
        .as_u64()
        .unwrap();
    for op in [
        json!({"op":"set","point":point,"channel":"density","value":0.25}),
        json!({"op":"move","point":point,"at":0.6}),
    ] {
        let (err, out) = call(&client, "edit_pen_paths", edit(op)).await;
        assert!(!err, "{out:?}");
    }
    let (_, out) = call(&client, "get_pen_paths", json!({"layer":layer})).await;
    let point_info = &text_json(&out[0])["paths"][0]["nodes"][0]["pressure_points"][0];
    assert_eq!(point_info["at"], 0.6);
    assert_eq!(point_info["density_pressure"], 0.25);
    assert!(
        !call(
            &client,
            "edit_pen_paths",
            edit(json!({"op":"delete","point":point}))
        )
        .await
        .0
    );
    let (err, _) = call(
        &client,
        "edit_pen_paths",
        json!({"layer":layer,"action":"move","paths":[path],"dx":10,"dy":0}),
    )
    .await;
    assert!(!err);
    let (err, _) = call(
        &client,
        "draw_stroke",
        json!({"layer":layer,"points":[{"x":1,"y":1},{"x":50,"y":50}]}),
    )
    .await;
    assert!(err, "brushes refuse a pen layer");
    let (err, out) = call(
        &client,
        "edit_pen_paths",
        json!({"layer":layer,"action":"erase","paths":[],"points":[[310,160]],"radius":6}),
    )
    .await;
    assert!(!err, "{out:?}");
    let (_, out) = call(&client, "get_pen_paths", json!({"layer":layer})).await;
    assert_eq!(
        text_json(&out[0])["paths"].as_array().unwrap().len(),
        2,
        "erasing the middle leaves two lines"
    );
    let (err, _) = call(&client, "rasterize_layer", json!({"layer":layer})).await;
    assert!(!err);
}

#[tokio::test]
async fn shape_layer_figures_through_mcp() {
    let client = connect().await;
    let (err, out) = call(&client, "add_shape_layer", json!({})).await;
    assert!(!err, "{out:?}");
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    for kind in ["rectangle", "ellipse", "triangle"] {
        let (err, out) = call(
            &client,
            "add_figure",
            json!({"layer":layer,"kind":kind,"rect":[100,100,300,250],"color":"#3060ff"}),
        )
        .await;
        assert!(!err, "{kind}: {out:?}");
    }
    let (_, out) = call(&client, "get_pen_paths", json!({"layer":layer})).await;
    assert_eq!(text_json(&out[0])["paths"].as_array().unwrap().len(), 3);
    let (err, _) = call(
        &client,
        "add_figure",
        json!({"layer":layer,"rect":[1,1,1,1]}),
    )
    .await;
    assert!(err, "an empty box is refused");
}

/// 28 strokes in one call: one undo takes them all back, one redo brings
/// them back; "each" keeps the old one-step-per-command history; rollback
/// leaves nothing behind; undo can go back several steps at once.
#[tokio::test]
async fn batches_undo_as_one_step_and_roll_back() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 200, "height": 200 }),
    )
    .await;
    let (_, out) = call(&client, "add_layer", json!({})).await;
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let strokes = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| {
                json!({ "op": "stroke", "layer": layer, "brush": { "size": 3 },
                        "points": [{ "x": 5, "y": 5 + i * 6 }, { "x": 190, "y": 5 + i * 6 }] })
            })
            .collect()
    };
    let empty = pixels(&client).await;
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": strokes(28) }),
    )
    .await;
    assert!(!err);
    let body = text_json(&out[0]);
    assert_eq!(body["applied"], 28);
    assert_eq!(body["undo_steps"], 1);
    assert!(body["timing"]["execute_ms"].is_number());
    let drawn = pixels(&client).await;
    assert_ne!(drawn, empty);
    let (_, out) = call(&client, "undo", json!({})).await;
    assert_eq!(text_json(&out[0])["undone"], "apply_commands");
    assert_eq!(pixels(&client).await, empty, "one undo takes all 28 back");
    call(&client, "redo", json!({})).await;
    assert_eq!(pixels(&client).await, drawn, "one redo brings all 28 back");

    // a bad command in the middle, rolled back: nothing changes
    let mut cmds = strokes(3);
    cmds.push(json!({ "op": "stroke", "layer": 9999, "points": [{ "x": 1, "y": 1 }] }));
    cmds.extend(strokes(2));
    for undo in ["group", "each"] {
        let (err, out) = call(
            &client,
            "apply_commands",
            json!({ "commands": cmds, "undo": undo, "on_error": "rollback" }),
        )
        .await;
        assert!(err);
        let body = text_json(&out[0]);
        assert_eq!(body["failed_index"], 3);
        assert_eq!(body["rolled_back"], true);
        assert_eq!(body["applied"], 0);
        assert_eq!(
            pixels(&client).await,
            drawn,
            "{undo}: rollback changes nothing"
        );
        let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
        assert_eq!(
            info["can_redo"], false,
            "{undo}: nothing to redo after a rollback"
        );
    }

    // "each": three steps; undo steps 3 takes them back at once
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": strokes(3), "undo": "each" }),
    )
    .await;
    assert!(!err);
    assert_eq!(text_json(&out[0])["undo_steps"], 3);
    let (_, out) = call(&client, "undo", json!({ "steps": 3 })).await;
    let body = text_json(&out[0]);
    assert_eq!(body["steps"], 3);
    assert_eq!(body["labels"], json!(["stroke", "stroke", "stroke"]));
    assert_eq!(pixels(&client).await, drawn);
}

/// preview "auto" returns the changed area with the reply, the same picture
/// get_canvas gives for that region; "full", a region and "off" too.
#[tokio::test]
async fn drawing_calls_return_a_preview() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 600, "height": 400 }),
    )
    .await;
    let (_, out) = call(&client, "add_layer", json!({})).await;
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let (err, out) = call(
        &client,
        "draw_stroke",
        json!({ "layer": layer, "brush": { "size": 10, "color": "#c03020" },
                "points": [{ "x": 100, "y": 100 }, { "x": 220, "y": 140 }],
                "preview": "auto", "preview_size": 300 }),
    )
    .await;
    assert!(!err);
    assert_eq!(out.len(), 2);
    assert_eq!(out[1]["type"], "image");
    let body = text_json(&out[0]);
    let region = body["preview"]["region"].clone();
    let r: Vec<u64> = region
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    // the stroke (95..225 x 95..145) is inside, with context, not the whole canvas
    assert!(r[0] < 95 && r[1] < 95 && r[2] > 225 && r[3] > 145, "{r:?}");
    assert!(r[2] - r[0] < 600, "{r:?}");
    assert!(body["timing"]["preview_render_ms"].is_number());
    let (_, look) = call(
        &client,
        "get_canvas",
        json!({ "region": region, "max_size": 300 }),
    )
    .await;
    assert_eq!(
        out[1]["data"], look[1]["data"],
        "same picture as get_canvas"
    );

    let (_, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": [{ "op": "stroke", "layer": layer,
                "points": [{ "x": 10, "y": 10 }, { "x": 20, "y": 20 }] }], "preview": "full" }),
    )
    .await;
    assert_eq!(
        text_json(&out[0])["preview"]["region"],
        json!([0, 0, 600, 400])
    );
    let (_, out) = call(&client, "undo", json!({ "preview": [0, 0, 100, 50] })).await;
    assert_eq!(
        text_json(&out[0])["preview"]["region"],
        json!([0, 0, 100, 50])
    );
    let (_, out) = call(
        &client,
        "set_layer",
        json!({ "layer": layer, "opacity": 0.5, "preview": "off" }),
    )
    .await;
    assert_eq!(out.len(), 1, "no picture when off");
}

/// The scratch pad mixes colours with a mixing brush, lets them be picked
/// and never touches the document or its history; bad brush values are
/// refused with the legal range.
#[tokio::test]
async fn scratch_pad_mixes_and_picks_without_touching_the_document() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 100, "height": 100 }),
    )
    .await;
    let before = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    // red on the left, blue on the right, then a mixing brush dragged across
    let (err, out) = call(
        &client,
        "scratch_paint",
        json!({ "clear": true, "size": [400, 200], "strokes": [
            { "brush": { "tool": "pencil", "size": 120, "color": "#ff0000" },
              "points": [{ "x": 0, "y": 100 }, { "x": 200, "y": 100 }] },
            { "brush": { "tool": "pencil", "size": 120, "color": "#0000ff" },
              "points": [{ "x": 200, "y": 100 }, { "x": 400, "y": 100 }] },
            { "brush": { "tool": "brush", "size": 60, "color": "#ff0000", "blending": 0.8, "persistence": 0.9 },
              "points": [{ "x": 60, "y": 100 }, { "x": 340, "y": 100 }] }
        ]}),
    )
    .await;
    assert!(!err, "{out:?}");
    assert_eq!(out[1]["type"], "image");
    assert_eq!(text_json(&out[0])["pad"], json!([400, 200]));
    let (_, out) = call(
        &client,
        "scratch_pick",
        json!({ "points": [[10, 10], [250, 100], [1000, 0]] }),
    )
    .await;
    let colors = text_json(&out[0])["colors"].clone();
    assert_eq!(colors[0], "#ffffff", "untouched pad is white");
    let mixed = colors[1].as_str().unwrap();
    let r = u8::from_str_radix(&mixed[1..3], 16).unwrap();
    let b = u8::from_str_radix(&mixed[5..7], 16).unwrap();
    assert!(r > 40 && b > 40, "red dragged into the blue: {mixed}");
    assert_eq!(colors[2], Value::Null);
    let after = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(after, before, "the document and its history did not change");

    // an out-of-range value names the field and its range
    let (err, out) = call(
        &client,
        "scratch_paint",
        json!({ "strokes": [{ "brush": { "tool": "brush", "blending": 1.5 },
                "points": [{ "x": 1, "y": 1 }, { "x": 9, "y": 9 }] }] }),
    )
    .await;
    assert!(err);
    let msg = out[0]["text"].as_str().unwrap();
    assert!(msg.contains("brush.blending must be in 0..=1"), "{msg}");
}

/// Checkpoints: save, change, restore through the history (and forward
/// again), list them, and restore from the copy once the document was
/// replaced.
#[tokio::test]
async fn checkpoints_save_and_restore() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 120, "height": 80 }),
    )
    .await;
    let (_, out) = call(&client, "add_layer", json!({})).await;
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let stroke = |y: i32| {
        json!({ "layer": layer, "brush": { "size": 6 },
                "points": [{ "x": 5, "y": y }, { "x": 115, "y": y }] })
    };
    call(&client, "draw_stroke", stroke(20)).await;
    let first = pixels(&client).await;
    let (err, _) = call(
        &client,
        "checkpoint",
        json!({ "action": "save", "name": "one line" }),
    )
    .await;
    assert!(!err);
    call(&client, "draw_stroke", stroke(50)).await;
    call(&client, "draw_stroke", stroke(70)).await;
    let three = pixels(&client).await;
    let (err, out) = call(
        &client,
        "checkpoint",
        json!({ "action": "restore", "name": "one line" }),
    )
    .await;
    assert!(!err, "{out:?}");
    let body = text_json(&out[0]);
    assert_eq!(body["by"], "history");
    assert_eq!(body["steps"], -2);
    assert_eq!(pixels(&client).await, first);
    // the later work is still there to redo
    call(&client, "redo", json!({ "steps": 2 })).await;
    assert_eq!(pixels(&client).await, three);
    let (_, out) = call(&client, "checkpoint", json!({ "action": "list" })).await;
    let list = text_json(&out[0])["checkpoints"].clone();
    assert_eq!(list[0]["name"], "one line");
    assert_eq!(list[0]["restore_by"], "history");
    assert_eq!(text_json(&out[0])["auto_every_s"], 300);
    // a new document: the checkpoint comes back from its copy
    call(
        &client,
        "new_document",
        json!({ "width": 120, "height": 80 }),
    )
    .await;
    let (_, out) = call(
        &client,
        "checkpoint",
        json!({ "action": "restore", "name": "one line" }),
    )
    .await;
    assert_eq!(text_json(&out[0])["by"], "copy");
    assert_eq!(pixels(&client).await, first);
    let (err, _) = call(
        &client,
        "checkpoint",
        json!({ "action": "restore", "name": "nope" }),
    )
    .await;
    assert!(err);
    let (err, _) = call(
        &client,
        "checkpoint",
        json!({ "action": "save", "name": "auto-9" }),
    )
    .await;
    assert!(err, "auto- names are reserved");
}

/// A reference beside the document: compared side by side and blended,
/// read with pick_color, never part of the picture.
#[tokio::test]
async fn reference_compare_and_pick() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 100, "height": 50 }),
    )
    .await;
    let before = pixels(&client).await;
    // a 50x25 red picture, fitted (scale 2) over the 100x50 canvas
    let red: Vec<u8> = [255u8, 0, 0, 255].repeat(50 * 25);
    let png = sumi_core::io::encode_png(&red, 50, 25).unwrap();
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let (err, out) = call(&client, "set_reference", json!({ "png_base64": b64 })).await;
    assert!(!err, "{out:?}");
    assert_eq!(text_json(&out[0])["reference"]["scale"], 2.0);
    assert_eq!(pixels(&client).await, before, "the picture did not change");
    let (_, out) = call(
        &client,
        "pick_color",
        json!({ "x": 90, "y": 40, "reference": true }),
    )
    .await;
    assert_eq!(text_json(&out[0])["color"], "#ff0000");
    let (err, out) = call(
        &client,
        "compare_view",
        json!({ "region": [0, 0, 100, 50], "max_size": 206 }),
    )
    .await;
    assert!(!err);
    let body = text_json(&out[0]);
    assert_eq!(
        body["image"],
        json!([406, 100]),
        "max_size is per view: two halves enlarged twice and a 6 px gap"
    );
    let (_, out) = call(
        &client,
        "compare_view",
        json!({ "region": [0, 0, 100, 50], "max_size": 100 }),
    )
    .await;
    assert_eq!(text_json(&out[0])["image"], json!([206, 50]));
    let (_, out) = call(
        &client,
        "compare_view",
        json!({ "mode": "overlay", "opacity": 1.0 }),
    )
    .await;
    assert_eq!(out[1]["type"], "image");
    let (_, out) = call(&client, "set_reference", json!({ "clear": true })).await;
    assert_eq!(text_json(&out[0])["reference"], Value::Null);
    let (err, _) = call(&client, "compare_view", json!({})).await;
    assert!(err, "no reference any more");
}

/// get_canvas with `layers` shows only those layers and leaves the
/// document's visibility alone.
#[tokio::test]
async fn get_canvas_shows_chosen_layers_only() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 64, "height": 64 }),
    )
    .await;
    let (_, out) = call(&client, "add_layer", json!({ "name": "a" })).await;
    let a = text_json(&out[0])["layer"].as_u64().unwrap();
    let (_, out) = call(&client, "add_layer", json!({ "name": "b" })).await;
    let b = text_json(&out[0])["layer"].as_u64().unwrap();
    call(
        &client,
        "fill_layer",
        json!({ "layer": a, "color": "#ff0000" }),
    )
    .await;
    call(
        &client,
        "fill_layer",
        json!({ "layer": b, "color": "#0000ff" }),
    )
    .await;
    let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    let (_, all) = call(&client, "get_canvas", json!({ "region": [0, 0, 64, 64] })).await;
    let (_, only_a) = call(
        &client,
        "get_canvas",
        json!({ "region": [0, 0, 64, 64], "layers": [a] }),
    )
    .await;
    assert_ne!(
        all[1]["data"], only_a[1]["data"],
        "b covers a unless hidden"
    );
    let after = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(after, info, "visibility unchanged");
    let (err, _) = call(&client, "get_canvas", json!({ "layers": [999] })).await;
    assert!(err);
}

/// dry_run shows what a batch would do and keeps nothing; every change
/// reports its changed area; batches are numbered.
#[tokio::test]
async fn dry_run_keeps_nothing_and_changes_report_their_area() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 200, "height": 200 }),
    )
    .await;
    let (_, out) = call(&client, "add_layer", json!({})).await;
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let before = pixels(&client).await;
    let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    let cmds = json!([{ "op": "stroke", "layer": layer, "brush": { "size": 10 },
                        "points": [{ "x": 50, "y": 50 }, { "x": 150, "y": 60 }] }]);
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": cmds, "dry_run": true, "preview": "auto" }),
    )
    .await;
    assert!(!err);
    let body = text_json(&out[0]);
    assert_eq!(body["dry_run"], true);
    assert_eq!(body["applied"], 1);
    assert_eq!(body["undo_steps"], 0);
    assert_eq!(out[1]["type"], "image", "the picture of what it would do");
    assert_eq!(pixels(&client).await, before, "nothing kept");
    let after = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(after, info, "nothing to undo or redo");
    // a bad command found by a dry run
    let (err, out) = call(
        &client,
        "apply_commands",
        json!({ "commands": [{ "op": "delete_layer", "layer": 999 }], "dry_run": true }),
    )
    .await;
    assert!(err);
    assert_eq!(text_json(&out[0])["failed_index"], 0);
    // a real batch: numbered, with the area it changed
    let (_, out) = call(&client, "apply_commands", json!({ "commands": cmds })).await;
    let body = text_json(&out[0]);
    assert!(body["batch"].as_u64().unwrap() >= 3);
    let area: Vec<u64> = body["changed_area"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert!(
        area[0] <= 45 && area[1] <= 45 && area[2] >= 155 && area[3] >= 65,
        "{area:?}"
    );
    assert!(area[2] - area[0] < 200, "{area:?}");
}

/// move_layer by place: top, bottom, above and below another layer.
#[tokio::test]
async fn move_layer_by_place() {
    let client = connect().await;
    call(
        &client,
        "new_document",
        json!({ "width": 32, "height": 32 }),
    )
    .await;
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        let (_, out) = call(&client, "add_layer", json!({ "name": name })).await;
        ids.push(text_json(&out[0])["layer"].as_u64().unwrap());
    }
    let order = |info: Value| -> Vec<String> {
        info["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (err, _) = call(
        &client,
        "move_layer",
        json!({ "layer": ids[0], "to": "top" }),
    )
    .await;
    assert!(!err);
    let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(order(info)[1..], ["b", "c", "a"]);
    call(
        &client,
        "move_layer",
        json!({ "layer": ids[0], "below": ids[1] }),
    )
    .await;
    let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(order(info)[1..], ["a", "b", "c"]);
    call(
        &client,
        "move_layer",
        json!({ "layer": ids[0], "above": ids[2] }),
    )
    .await;
    let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(order(info)[1..], ["b", "c", "a"]);
    call(
        &client,
        "move_layer",
        json!({ "layer": ids[0], "to": "bottom" }),
    )
    .await;
    let info = text_json(&call(&client, "document_info", json!({})).await.1[0]);
    assert_eq!(order(info)[0], "a");
    let (err, _) = call(
        &client,
        "move_layer",
        json!({ "layer": ids[0], "to": "top", "index": 1 }),
    )
    .await;
    assert!(err, "only one way to say where");
}

/// Saved brush presets are listed with their complete settings and can be
/// deleted; built-in names are taken; preview_paper refuses a missing
/// paper by name.
#[tokio::test]
async fn saved_brush_presets_and_paper_ladder() {
    let client = connect().await;
    let (err, out) = call(
        &client,
        "save_brush_preset",
        json!({ "name": "my glaze", "use": "thin warm glaze",
                "brush": { "tool": "airbrush", "size": 80, "density": 0.2, "color": "#a06030" } }),
    )
    .await;
    assert!(!err, "{out:?}");
    let (_, out) = call(&client, "list_brush_presets", json!({})).await;
    let saved = text_json(&out[0])["saved"].clone();
    assert_eq!(saved[0]["name"], "my glaze");
    assert_eq!(saved[0]["brush"]["tool"], "airbrush");
    assert_eq!(saved[0]["brush"]["size"], 80.0);
    assert!(
        saved[0]["brush"]["hardness"].is_number(),
        "complete settings"
    );
    let (err, _) = call(
        &client,
        "save_brush_preset",
        json!({ "name": "铺色", "brush": {} }),
    )
    .await;
    assert!(err, "built-in names are taken");
    let (err, _) = call(
        &client,
        "save_brush_preset",
        json!({ "name": "bad", "brush": { "density": 3 } }),
    )
    .await;
    assert!(err);
    let (err, _) = call(&client, "save_brush_preset", json!({ "name": "my glaze" })).await;
    assert!(!err, "omitting brush deletes");
    let (_, out) = call(&client, "list_brush_presets", json!({})).await;
    assert_eq!(text_json(&out[0])["saved"], json!([]));
    let (err, out) = call(&client, "preview_paper", json!({ "name": "no such paper" })).await;
    assert!(err);
    assert!(out[0]["text"].as_str().unwrap().contains("list_assets"));
}

#[tokio::test]
async fn perspective_grid_create_edit_save_reopen_and_undo() {
    let client = connect().await;
    let (err, _) = call(
        &client,
        "new_document",
        json!({"width":80,"height":60,"transparent":true}),
    )
    .await;
    assert!(!err);
    let empty = pixels(&client).await;
    let (err, out) = call(&client, "add_perspective_grid", json!({"points":3,"name":"guide","corners":[[10,10],[50,12],[45,40],[12,42]],"divisions":[3,5,7],"snap":"lines"})).await;
    assert!(!err, "{out:?}");
    let layer = text_json(&out[0])["layer"].as_u64().unwrap();
    let (_, created) = call(&client, "document_info", json!({})).await;
    let created = text_json(&created[0]);
    let initial = created["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == layer)
        .unwrap();
    assert_eq!(initial["grid"]["divisions"], json!([3, 5, 7]));
    assert_eq!(initial["grid"]["snap"], json!([1, 0]));
    assert!(!call(&client, "undo", json!({"steps":1})).await.0);
    let (_, undone) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&undone[0])["layers"].as_array().unwrap().len(), 1);
    assert!(!call(&client, "redo", json!({"steps":1})).await.0);
    let (err, out) = call(&client, "set_perspective_grid", json!({"layer":layer,"corners":[[11,10],[51,12],[46,40],[13,42]],"divisions":[6,8,10],"snap":"knots","move":[3,-2]})).await;
    assert!(!err, "{out:?}");
    let (_, info) = call(&client, "document_info", json!({})).await;
    let info = text_json(&info[0]);
    let guide = info["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == layer)
        .unwrap();
    assert_eq!(guide["kind"], "vector");
    assert_eq!(guide["vector"], "perspective_grid");
    assert_eq!(guide["tiles"], 0);
    assert_eq!(guide["grid"]["points"], 3);
    assert_eq!(guide["grid"]["divisions"], json!([6, 8, 10]));
    assert_eq!(guide["grid"]["snap"], json!([2, 0]));
    assert_eq!(
        guide["grid"]["corners"],
        json!([[14.0, 8.0], [54.0, 10.0], [49.0, 38.0], [16.0, 40.0]])
    );
    for (tool, args) in [
        ("add_perspective_grid", json!({"points":1})),
        (
            "add_perspective_grid",
            json!({"points":2,"divisions":[0,4,4]}),
        ),
        (
            "set_perspective_grid",
            json!({"layer":layer,"corners":[[0,0],[1,1],[1,0],[0,1]]}),
        ),
        (
            "set_perspective_grid",
            json!({"layer":layer,"snap":"invalid"}),
        ),
    ] {
        assert!(call(&client, tool, args).await.0);
    }
    let (_, unchanged) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&unchanged[0]), info);
    assert_eq!(pixels(&client).await, empty);
    let path = std::env::temp_dir().join(format!("sumi-e2e-grid-{}.sai2", std::process::id()));
    let (err, out) = call(&client, "save_file", json!({"path":path})).await;
    assert!(!err, "{out:?}");
    // open_file starts a new editor, as it does for every layer kind. Use a
    // second session to verify disk contents while retaining the edit history.
    let reopened = connect().await;
    let (err, out) = call(&reopened, "open_file", json!({"path":path})).await;
    assert!(!err, "{out:?}");
    let opened = text_json(&out[0]);
    let back = opened["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "guide")
        .unwrap();
    assert_eq!(back["grid"], guide["grid"]);
    assert_eq!(pixels(&reopened).await, empty);
    assert!(
        !call(&client, "undo", json!({"scope":"batch","steps":2}))
            .await
            .0
    );
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&out[0])["layers"].as_array().unwrap().len(), 1);
    assert!(
        !call(&client, "redo", json!({"scope":"batch","steps":2}))
            .await
            .0
    );
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&out[0])["layers"][1]["grid"], guide["grid"]);
    std::fs::remove_file(path).unwrap();
    reopened.cancel().await.unwrap();
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn save_verification_measures_rounding_and_preserves_the_editor() {
    let client = connect().await;
    let (_, out) = call(&client, "new_document", json!({"width":259, "height":9})).await;
    let layer = text_json(&out[0])["layers"][0]["id"].clone();
    let path = std::env::temp_dir().join(format!("sumi-e2e-verify-{}.sai2", std::process::id()));
    let (err, out) = call(&client, "save_file", json!({"path":path})).await;
    assert!(!err, "{out:?}");
    assert!(text_json(&out[0]).get("verification").is_none());
    let (err, out) = call(&client, "save_file", json!({"path":path, "verify":true})).await;
    assert!(!err, "{out:?}");
    assert_eq!(text_json(&out[0])["verification"]["identical"], true);
    for (name, args) in [
        ("select", json!({"shape":"rect", "rect":[255,2,259,5]})),
        ("fill_layer", json!({"layer":layer, "color":"#010203"})),
    ] {
        let (err, out) = call(&client, name, args).await;
        assert!(!err, "{out:?}");
    }
    let (err, out) = call(&client, "save_file", json!({"path":path, "verify":true})).await;
    assert!(!err, "{out:?}");
    let report = &text_json(&out[0])["verification"];
    assert_eq!(report["mismatched_layers"], json!([layer]));
    assert_eq!(report["within_1_native_level"], true, "{report}");
    for diff in [&report["layers"][0]["pixels"], &report["composite"]] {
        assert_eq!(
            diff["native_15"],
            json!({"max_channel_delta":1, "changed_pixels":12, "bounds":[255,2,259,5]})
        );
        assert_eq!(
            diff["display_8"],
            json!({"max_channel_delta":0, "changed_pixels":0, "bounds":null})
        );
    }
    // The editor rounds opacity to a whole percent before saving. Hidden paint
    // still participates in the per-layer check without affecting the composite.
    let (err, out) = call(
        &client,
        "set_layer",
        json!({"layer":layer, "opacity":0.504, "visible":false}),
    )
    .await;
    assert!(!err, "{out:?}");
    let (err, out) = call(&client, "save_file", json!({"path":path, "verify":true})).await;
    assert!(!err, "{out:?}");
    let report = &text_json(&out[0])["verification"];
    assert_eq!(report["properties_match"], true);
    assert_eq!(report["layers"][0]["changed_properties"], json!([]));
    assert_eq!(
        report["layers"][0]["pixels"]["native_15"]["changed_pixels"],
        12
    );
    assert_eq!(report["composite"]["native_15"]["changed_pixels"], 0);
    assert_eq!(report["within_1_native_level"], true);
    assert_eq!(report["mismatched_layers"], json!([layer]));
    assert!(!call(&client, "undo", json!({})).await.0);
    let (_, out) = call(&client, "document_info", json!({})).await;
    assert_eq!(text_json(&out[0])["layers"][0]["visible"], true);
    // Reject a non-native verification before replacing an existing file.
    let psd = path.with_extension("psd");
    std::fs::write(&psd, b"keep").unwrap();
    let (err, out) = call(&client, "save_file", json!({"path":psd, "verify":true})).await;
    assert!(err && out[0]["text"].as_str().unwrap().contains(".sai2"));
    assert_eq!(std::fs::read(&psd).unwrap(), b"keep");
    std::fs::remove_file(psd).unwrap();
    std::fs::remove_file(path).unwrap();
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn brush_card_uses_paper_ink_and_mixable_bands() {
    use base64::Engine as _;
    let client = connect().await;
    let (err, blocks) = call(
        &client,
        "preview_brush",
        json!({
            "max_size":2048, "background":"#1a2345", "bands":["#0000ff","#ff0000"],
            "brushes":[{"size":20,"color":"#00ff00"}, {"size":20,"color":"#ffff00"},
                       {"tool":"watercolor","size":32,"blending":1,"dilution":1,"persistence":0.75}]
        }),
    )
    .await;
    assert!(!err, "{blocks:?}");
    let meta = text_json(&blocks[0]);
    assert_eq!(meta["background"], "#1a2345");
    assert_eq!(meta["ground"], json!(["#0000ff", "#ff0000"]));
    let png = base64::engine::general_purpose::STANDARD
        .decode(blocks[1]["data"].as_str().unwrap())
        .unwrap();
    let image = sumi_core::io::decode_png(&png).unwrap();
    for (index, panel) in meta["panels"].as_array().unwrap().iter().enumerate() {
        let x0 = panel["image_region"][0].as_u64().unwrap() as u32;
        let x1 = panel["image_region"][2].as_u64().unwrap() as u32;
        let mid = (x0 + x1) / 2;
        assert_eq!(at(&image, x0, 0), [0x1a, 0x23, 0x45, 255]);
        assert_eq!(at(&image, mid - 20, image.1 / 4), [0, 0, 255, 255]);
        assert_eq!(at(&image, mid + 20, image.1 / 4), [255, 0, 0, 255]);
        let color = at(&image, mid, image.1 * 89 / 100);
        match index {
            0 => assert_eq!(color, [0, 255, 0, 255]),
            1 => assert_eq!(color, [255, 255, 0, 255]),
            _ => assert!(
                at(&image, mid + 3, image.1 * 89 / 100)[2] > 10,
                "blue pigment crossed onto red"
            ),
        }
    }
    for bands in [json!([]), json!(["#aaaaaa"]), json!(vec!["#aaaaaa"; 9])] {
        let (err, out) = call(
            &client,
            "preview_brush",
            json!({"brushes":[{}], "bands":bands}),
        )
        .await;
        assert!(err && out[0]["text"].as_str().unwrap().contains("2..=8"));
    }
    client.cancel().await.unwrap();
}
