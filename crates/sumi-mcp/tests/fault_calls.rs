//! One small test per defect found by injecting faults into tool calls.
//! `FM-..` are the findings of the fault report, `A-..` those of the
//! independent audit, `UC-..` those of the concurrency review.

#[path = "../../sumi-core/tests/fault_support/mod.rs"]
mod fault_support;

use fault_support::{Ids, menagerie, whole_state};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Value, json};
use sumi_core::{Document, Editor};
use sumi_mcp::SumiServer;

struct Rig {
    client: RunningService<RoleClient, ()>,
    server: SumiServer,
}

async fn serve(server: SumiServer) -> Rig {
    let served = server.clone();
    let (server_io, client_io) = tokio::io::duplex(1 << 22);
    tokio::spawn(async move {
        let running = served.serve(server_io).await.expect("server starts");
        let _ = running.waiting().await;
    });
    let client = ().serve(client_io).await.expect("client connects");
    Rig { client, server }
}

impl Rig {
    /// `(is_error, first text block)`.
    async fn call(&self, name: &'static str, args: Value) -> (bool, String) {
        let params =
            CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone());
        let r = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            self.client.call_tool(params),
        )
        .await
        .expect("the call is answered")
        .expect("transport ok");
        let v = serde_json::to_value(&r).unwrap();
        (
            v["isError"] == true,
            v["content"][0]["text"].as_str().unwrap_or("").to_owned(),
        )
    }

    fn state(&self) -> Vec<String> {
        let ed = self.server.take_editor();
        let s = whole_state(&ed);
        self.server.clone().attach_editor(ed);
        s
    }
}

async fn zoo() -> (Rig, Ids) {
    let (ed, ids) = menagerie(64, 64);
    (serve(SumiServer::with_editor(ed)).await, ids)
}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("{e}: {s}"))
}

/// A-21: a preview area outside the canvas used to answer "error" after the
/// change was made; a client that tried again made it twice.
#[tokio::test]
async fn an_impossible_preview_never_hides_a_change() {
    let (rig, ids) = zoo().await;
    let before = rig.state();
    for region in [[5, 5, 5, 5], [900, 900, 950, 950]] {
        let (error, text) = rig
            .call(
                "fill_layer",
                json!({"layer":ids.raster,"color":"#010203","preview":region}),
            )
            .await;
        assert!(error && text.contains("region"), "{text}");
        assert_eq!(rig.state(), before);
    }
    // never a valid area: refused before anything runs
    let (error, _) = rig
        .call(
            "apply_commands",
            json!({"commands":[{"op":"add_layer"}],"preview":[9,9,3,3]}),
        )
        .await;
    assert!(error);
    assert_eq!(rig.state(), before);
    // valid only on the old canvas: the change stands and says so
    let (error, text) = rig
        .call(
            "apply_commands",
            json!({"commands":[{"op":"resize_canvas","width":20,"height":20}],"preview":[30,30,60,60]}),
        )
        .await;
    assert!(!error, "{text}");
    let body = parse(&text);
    assert_eq!(body["applied"], 1);
    assert!(body["preview_error"].is_string(), "{text}");
}

/// A-26: the window's layer transfer is an internal encoding.
#[tokio::test]
async fn internal_layer_data_is_not_accepted_from_clients() {
    let (ed, ids) = menagerie(64, 64);
    let data = ed.document().layer_data(ids.raster).unwrap();
    let rig = serve(SumiServer::with_editor(ed)).await;
    let before = rig.state();
    let (error, text) = rig
        .call(
            "apply_commands",
            json!({"commands":[{"op":"insert_layer_data","data":data}]}),
        )
        .await;
    assert!(error, "{text}");
    assert_eq!(rig.state(), before);
}

/// A-23: a 1x1000 strip shown as 1x100 is 1:1 across and 1:10 down.
#[tokio::test]
async fn narrow_views_report_both_scales() {
    let doc = Document::new(40, 1000, None).unwrap();
    let rig = serve(SumiServer::with_editor(Editor::new(doc))).await;
    let (_, text) = rig
        .call("get_canvas", json!({"region":[0,0,1,1000],"max_size":100}))
        .await;
    let v = parse(&text);
    assert_eq!(v["image"], json!([1, 100]));
    assert_eq!(v["scale"], 0.1);
    assert_eq!((&v["scale_x"], &v["scale_y"]), (&json!(1.0), &json!(0.1)));
    assert!(v["to_canvas"].as_str().unwrap().contains("scale_y"));
}

/// A-20: `.sai2` keeps the canvas only. The check compared only the canvas
/// too and called the file identical.
#[tokio::test]
async fn verification_names_paint_outside_the_canvas() {
    let (rig, ids) = zoo().await;
    let dir = std::env::temp_dir().join(format!("sumi-fault-verify-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.sai2").display().to_string();
    let save = json!({"path":path,"verify":true});
    let v = parse(&rig.call("save_file", save.clone()).await.1);
    assert_eq!(v["verification"]["outside_canvas"]["layers"], json!([]));
    for dx in [300, 30] {
        rig.call("move_pixels", json!({"layer":ids.raster,"dx":dx,"dy":0}))
            .await;
        let v = parse(&rig.call("save_file", save.clone()).await.1);
        let v = &v["verification"];
        assert_eq!(v["outside_canvas"]["layers"], json!([ids.raster]), "{dx}");
        assert_eq!(v["identical"], false);
        rig.call("undo", json!({})).await;
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// FM-05: `\\.\pipe\..` and the console are "absolute paths" that block a
/// read for ever or feed it whatever another program sends.
#[tokio::test]
async fn device_paths_are_refused() {
    let (rig, _) = zoo().await;
    #[cfg(windows)]
    let paths = [
        r"\\.\pipe\sumi-fault-none.png",
        r"\\?\pipe\sumi-fault-none.png",
        r"\\localhost\pipe\sumi-fault-none.png",
        r"\\.\NUL",
        r"\\.\CONIN$",
    ];
    #[cfg(not(windows))]
    let paths = ["/dev/null", "/dev/zero", "/dev/tty"];
    for path in paths {
        for tool in [
            "place_image",
            "set_reference",
            "open_file",
            "export_png",
            "save_file",
        ] {
            let (error, text) = rig.call(tool, json!({"path":path})).await;
            assert!(error && text.contains("device"), "{tool} {path}: {text}");
        }
    }
    let dir = std::env::temp_dir().display().to_string();
    let (error, text) = rig.call("place_image", json!({"path":dir})).await;
    assert!(error && text.contains("not a file"), "{text}");
}

/// UC-06: two servers share one presets file.
#[tokio::test]
async fn presets_of_two_servers_survive_each_other() {
    let dir = std::env::temp_dir().join(format!("sumi-fault-presets-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("presets.json");
    let server = || SumiServer::new().with_preset_file(file.clone());
    let (a, b) = (serve(server()).await, serve(server()).await);
    for (rig, name) in [(&a, "one"), (&b, "two")] {
        let (error, text) = rig
            .call("save_brush_preset", json!({"name":name,"brush":{"size":5}}))
            .await;
        assert!(!error, "{text}");
    }
    let names = |text: String| -> Vec<String> {
        parse(&text)["saved"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let c = serve(server()).await;
    let seen = names(c.call("list_brush_presets", json!({})).await.1);
    assert_eq!(seen, ["one", "two"]);
    // Deleting one keeps the other, and a record this version cannot read
    // (a newer one's) is left alone.
    let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    v["presets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"future","brush":{"tool":"hologram"}}));
    std::fs::write(&file, v.to_string()).unwrap();
    assert!(!a.call("save_brush_preset", json!({"name":"two"})).await.0);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("future") && text.contains("one") && !text.contains("two"));
    // A file that cannot be written leaves the list as it was.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(
        a.call("save_brush_preset", json!({"name":"three","brush":{}}))
            .await
            .0
    );
    let seen = names(a.call("list_brush_presets", json!({})).await.1);
    assert_eq!(seen, ["one"]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A-49: the reminder to look counts strokes on the canvas, not attempts,
/// and only a picture that was delivered counts as a look.
#[tokio::test]
async fn look_reminders_count_real_strokes() {
    let (rig, ids) = zoo().await;
    let hinted = |layer: u32| {
        let args = json!({"layer":layer,"points":[[5,5],[9,9]]});
        let params = CallToolRequestParams::new("draw_stroke")
            .with_arguments(args.as_object().unwrap().clone());
        let call = rig.client.call_tool(params);
        async move { call.await.unwrap().content.len() > 1 }
    };
    for _ in 0..12 {
        assert!(!hinted(9999).await);
    }
    for _ in 0..11 {
        assert!(!hinted(ids.raster).await);
    }
    let (error, _) = rig.call("get_canvas", json!({"region":[4,4,4,4]})).await;
    assert!(error);
    assert!(hinted(ids.raster).await, "a refused look is not a look");
    rig.call("get_canvas", json!({})).await;
    assert!(!hinted(ids.raster).await);
}

/// FM-19: the curve to a far-away point becomes 65536 short pieces. Each is
/// short enough by itself, together they took hours.
#[tokio::test]
async fn interpolating_to_a_far_point_is_refused_at_once() {
    let (rig, ids) = zoo().await;
    let before = rig.state();
    for far in [2.1e9, 3e38] {
        let (error, text) = rig
            .call(
                "draw_stroke",
                json!({"layer":ids.raster,"points":[{"x":far,"y":5},{"x":9,"y":9},{"x":2,"y":40}],
                    "brush":{"details":{"curve_interpolation":true}}}),
            )
            .await;
        assert!(error && text.contains("too long"), "{text}");
    }
    assert_eq!(rig.state(), before);
}
