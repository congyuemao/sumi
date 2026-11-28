use super::{call, connect, connect_to, text_json};
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};
use sumi_core::{Color, Document, Editor, ToolKind};
use sumi_mcp::{
    SumiServer,
    window::{ReferencePixels, WindowState, WindowTool},
};

type Client = RunningService<RoleClient, ()>;

async fn ok(c: &Client, name: &'static str, args: Value) -> Value {
    let (err, out) = call(c, name, args).await;
    assert!(!err, "{name}: {out:?}");
    text_json(&out[0])
}

fn stroke(layer: &Value, brush: Value) -> Value {
    json!({"layer": layer, "brush":brush, "points":[{"x":4,"y":12},{"x":28,"y":12}]})
}

async fn fixture() -> (SumiServer, Client, Value) {
    let mut server = SumiServer::new();
    let doc = Document::new(48, 32, None).unwrap();
    let layer = json!(doc.layers[0].id);
    server.attach_editor(Editor::new(doc));
    let tools = [("笔", 7, 6.), ("同名", 8, 4.), ("同名", 9, 12.)]
        .into_iter()
        .enumerate()
        .map(|(i, (name, uid, size))| {
            let mut brush = ToolKind::Binary.preset();
            brush.size = size;
            brush.color = Color::BLACK;
            WindowTool {
                uid,
                name: name.into(),
                kind: "binary".into(),
                panel: "raster",
                group: "基本".into(),
                set: Some(0),
                cell: i,
                custom: i > 0,
                current: i == 0,
                brush,
            }
        })
        .collect();
    server.attach_window(
        WindowState {
            foreground: Color([0x12, 0x34, 0x56]),
            background: Color::WHITE,
            tools,
            references: Vec::new(),
            swatches: vec![None, Some(Color::BLACK)],
            scratch_size: [40, 32],
            // A stable id that differs from the window's list position.
            selected_reference: Some((
                7,
                ReferencePixels {
                    width: 2,
                    height: 2,
                    rgba: std::sync::Arc::new([1, 2, 3, 255].repeat(4)),
                },
            )),
            reference_budget: 4096,
            foreign_batches: Vec::new(),
        },
        Some(Document::new(40, 32, Some(Color([31, 42, 53]))).unwrap()),
    );
    let client = connect_to(server.clone()).await;
    (server, client, layer)
}

#[tokio::test]
async fn standalone_hides_window_tools_and_refuses_window_sources() {
    let c = connect().await;
    let tools = c.list_all_tools().await.unwrap();
    for name in ["window_state", "set_window_colors", "set_window_swatches"] {
        assert!(!tools.iter().any(|t| t.name == name));
    }
    for base in ["window", "window:笔", "window:#8"] {
        let mut args = stroke(&json!(1), json!({"base":base}));
        args["brushes"] = json!({base:{"size":20}});
        let (err, out) = call(&c, "draw_stroke", args).await;
        assert!(err && out[0]["text"].as_str().unwrap().contains("--attach"));
    }
    assert!(call(&c, "set_reference", json!({"window":0})).await.0);
    c.cancel().await.unwrap();
}

#[tokio::test]
async fn window_brush_lookup_and_reference_pixels() {
    let (s, c, layer) = fixture().await;
    let state = ok(&c, "window_state", json!({})).await;
    assert_eq!(state["foreground"], "#123456");
    assert_eq!(state["current_tool"]["uid"], 7);
    assert_eq!(state["swatches"], json!([null, "#000000"]));
    let (_, out) = call(
        &c,
        "draw_stroke",
        stroke(&layer, json!({"base":"window:同名"})),
    )
    .await;
    let message = out[0]["text"].as_str().unwrap();
    assert!(message.contains("window:#8") && message.contains("window:#9"));
    let brushes = json!([
        {"base":"window"}, {"base":"window:笔","color":"#abcdef"}, {"base":"window:#9","density":0.5}
    ]);
    let panel = ok(
        &c,
        "preview_brush",
        json!({"max_size":64,"brushes":brushes}),
    )
    .await;
    for (i, (size, color)) in [(6., "#123456"), (6., "#abcdef"), (12., "#123456")]
        .iter()
        .enumerate()
    {
        assert_eq!(panel["panels"][i]["effective"]["size"], *size);
        assert_eq!(panel["panels"][i]["effective"]["color"], *color);
    }
    assert_eq!(panel["panels"][2]["effective"]["density"], 0.5);
    assert!(s.take_window_changes().foreground.is_none());
    ok(&c, "draw_stroke", stroke(&layer, json!({"base":"window"}))).await;
    assert_eq!(
        ok(&c, "pick_color", json!({"x":15,"y":12})).await["color"],
        "#123456"
    );
    assert_eq!(
        s.take_window_changes().foreground,
        Some(Color([18, 52, 86]))
    );
    ok(&c, "draw_stroke", stroke(&layer, json!({}))).await;
    assert_eq!(
        s.take_window_changes().foreground,
        Some(Color::BLACK),
        "no base keeps the default pencil"
    );
    ok(&c, "set_reference", json!({"window":7})).await;
    assert_eq!(
        ok(&c, "pick_color", json!({"reference":true,"x":3,"y":2})).await["rgba"],
        json!([1, 2, 3, 255])
    );
    ok(&c, "compare_view", json!({"mode":"reference"})).await;
    assert!(call(&c, "set_reference", json!({"window":0})).await.0);
    c.cancel().await.unwrap();
}

#[tokio::test]
async fn attached_scratch_uses_the_supplied_page_and_keeps_completed_strokes() {
    let (s, c, _) = fixture().await;
    let points = json!({"points":[[15,12]]});
    for invalid in [
        json!({"clear":true}),
        json!({"size":[32,32]}),
        json!({"background":"#eeeeee"}),
    ] {
        let (err, out) = call(&c, "scratch_paint", invalid).await;
        assert!(err && out[0]["text"].as_str().unwrap().contains("only paint"));
        let before = ok(&c, "scratch_pick", points.clone()).await;
        assert_eq!(before["colors"], json!(["#1f2a35"]));
        assert_eq!(before["pad"], json!([40, 32]));
    }
    let strokes = json!([{"points":[{"x":4,"y":12},{"x":28,"y":12}],"brush":{"base":"window"}}]);
    let painted = ok(&c, "scratch_paint", json!({"strokes":strokes})).await;
    assert_eq!(painted["pad"], json!([40, 32]));
    assert_eq!(painted["painted"], 1);
    assert_eq!(
        ok(&c, "scratch_pick", points).await["colors"],
        json!(["#123456"])
    );
    let changes = s.take_window_changes();
    let doc = changes.scratch.unwrap();
    assert_eq!((doc.width, doc.height), (40, 32));
    assert!(doc.layers[0].pixel(15, 12)[3] > 0.9);
    assert!(changes.foreground.is_none());

    let (s, c2, _) = fixture().await;
    let mut strokes = strokes.as_array().unwrap().clone();
    strokes.push(json!({"points":[]}));
    assert!(
        call(&c2, "scratch_paint", json!({"strokes":strokes}))
            .await
            .0
    );
    assert!(s.take_window_changes().scratch.is_some());
    c.cancel().await.unwrap();
    c2.cancel().await.unwrap();
}

#[tokio::test]
async fn window_colors_and_atomic_swatch_updates() {
    let (s, c, _) = fixture().await;
    ok(
        &c,
        "set_window_colors",
        json!({"foreground":"#102030","background":"#405060"}),
    )
    .await;
    let change = s.take_window_changes();
    assert_eq!(change.foreground, Some(Color([16, 32, 48])));
    assert_eq!(change.background, Some(Color([64, 80, 96])));
    ok(
        &c,
        "set_window_swatches",
        json!({"cells":[{"index":0,"color":"#112233"},{"index":1,"color":null}]}),
    )
    .await;
    let cells = s.take_window_changes().swatches;
    assert_eq!(
        (cells[0].index, cells[0].color),
        (0, Some(Color([17, 34, 51])))
    );
    assert_eq!((cells[1].index, cells[1].color), (1, None));
    assert!(
        call(
            &c,
            "set_window_swatches",
            json!({"cells":[{"index":0,"color":"#ff0000"},{"index":2,"color":null}]})
        )
        .await
        .0
    );
    assert!(s.take_window_changes().swatches.is_empty());
    c.cancel().await.unwrap();
}

#[tokio::test]
async fn only_retained_canvas_ink_updates_foreground() {
    let (s, c, layer) = fixture().await;
    for tool in ["eraser", "binary_eraser", "blur", "smudge"] {
        ok(
            &c,
            "draw_stroke",
            stroke(&layer, json!({"tool":tool,"color":"#778899"})),
        )
        .await;
        assert!(s.take_window_changes().foreground.is_none(), "{tool}");
    }
    let mut select = stroke(&layer, json!({"base":"window"}));
    select["target"] = json!("selection");
    ok(&c, "draw_stroke", select).await;
    assert!(s.take_window_changes().foreground.is_none());
    let command = |brush| {
        let mut v = stroke(&layer, brush);
        v["op"] = json!("stroke");
        v
    };
    let commands = json!([
        command(json!({"color":"#ff0000"})),
        command(json!({"base":"ink","color":"#0022ff"})),
        command(json!({"tool":"eraser"}))
    ]);
    let mut args =
        json!({"brushes":{"ink":{"base":"window:笔"}},"commands":commands,"dry_run":true});
    ok(&c, "apply_commands", args.clone()).await;
    assert!(s.take_window_changes().foreground.is_none());
    args["dry_run"] = json!(false);
    ok(&c, "apply_commands", args.clone()).await;
    let blue = Some(Color([0, 34, 255]));
    assert_eq!(s.take_window_changes().foreground, blue);
    args["commands"]
        .as_array_mut()
        .unwrap()
        .push(json!({"op":"stroke","layer":987654,"brush":{},"points":[{"x":4,"y":4}]}));
    assert!(call(&c, "apply_commands", args.clone()).await.0);
    assert_eq!(s.take_window_changes().foreground, blue);
    args["on_error"] = json!("rollback");
    assert!(call(&c, "apply_commands", args).await.0);
    assert!(s.take_window_changes().foreground.is_none());
    let pen = ok(&c, "add_pen_layer", json!({})).await;
    ok(&c, "pen_stroke", json!({
        "layer":pen["layer"], "style":{"color":"#334455"}, "points":[{"x":5,"y":5},{"x":25,"y":18}]
    })).await;
    assert_eq!(
        s.take_window_changes().foreground,
        Some(Color([51, 68, 85]))
    );
    c.cancel().await.unwrap();
}
