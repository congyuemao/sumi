//! Hostile arguments for every tool, sent by a real MCP client. The cases
//! are made from a valid call of each tool and from the tools' own JSON
//! schemas, so a new tool or field is covered as soon as it has a base call
//! here (`every_tool_has_a_base_call` fails until it does).
//!
//! Each call must be answered within a few seconds; a refused one must
//! leave the document, the selection and both history stacks untouched.

#[path = "../../sumi-core/tests/fault_support/mod.rs"]
mod fault_support;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use fault_support::{Counting, Ids, menagerie, peak_during, whole_state};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use serde_json::{Map, Value, json};
use sumi_mcp::SumiServer;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Rig {
    client: RunningService<RoleClient, ()>,
    server: SumiServer,
    ids: Ids,
}

impl Rig {
    async fn new(w: u32, h: u32) -> Rig {
        let (editor, ids) = menagerie(w, h);
        let server = SumiServer::with_editor(editor);
        let served = server.clone();
        let (server_io, client_io) = tokio::io::duplex(1 << 22);
        tokio::spawn(async move {
            let running = served.serve(server_io).await.expect("server starts");
            let _ = running.waiting().await;
        });
        let client = ().serve(client_io).await.expect("client connects");
        Rig {
            client,
            server,
            ids,
        }
    }

    /// Look at the editor between calls (nothing else holds it then).
    fn state(&self) -> Vec<String> {
        let ed = self.server.take_editor();
        let s = whole_state(&ed);
        let check = fault_support::check_invariants(ed.document());
        self.server.clone().attach_editor(ed);
        check.expect("invariants");
        s
    }

    /// `Ok((is_error, first text))`, or why there was no usable answer.
    async fn call(&self, name: &str, args: Value) -> Result<(bool, String), String> {
        let mut params = CallToolRequestParams::new(name.to_owned());
        if let Value::Object(o) = args {
            params = params.with_arguments(o);
        }
        match tokio::time::timeout(Duration::from_secs(60), self.client.call_tool(params)).await {
            Err(_) => Err("NO REPLY".into()),
            // arguments that do not fit the schema: a protocol error is a
            // clear answer too
            Ok(Err(e)) => Ok((true, format!("protocol: {e}"))),
            Ok(Ok(r)) => {
                let v = serde_json::to_value(&r).unwrap();
                Ok((
                    v["isError"] == true,
                    v["content"][0]["text"].as_str().unwrap_or("").to_owned(),
                ))
            }
        }
    }
}

/// A valid call of every tool on the menagerie. `dir` takes written files.
fn base_calls(i: &Ids, dir: &std::path::Path) -> Vec<(&'static str, Value)> {
    let file = |n: &str| dir.join(n).display().to_string();
    let pts = json!([{"x":5,"y":6},{"x":40,"y":30,"pressure":0.5,"tip_angle":10}]);
    vec![
        (
            "new_document",
            json!({"width":64,"height":64,"background":"#ffffff","transparent":false}),
        ),
        ("document_info", json!({})),
        ("recover_session", json!({"session_id":"none"})),
        (
            "add_perspective_ruler",
            json!({"points":2,"name":"r","above":i.raster,"parent":null,"angle":0.1,"origin":[3,4],"controls":[[0,0],[60,0],[30,30],[0,60],[60,60]],"detect":3,"fixed":[false,false,false]}),
        ),
        (
            "set_perspective_ruler",
            json!({"layer":i.ruler,"reset":true,"angle":0.1,"origin":[3,4],"detect":3,"move":[1,2]}),
        ),
        (
            "add_symmetry_ruler",
            json!({"name":"s","center":[30,30],"angle":0.5,"divisions":3,"mirror":true,"pixel_boundary":true}),
        ),
        (
            "set_symmetry_ruler",
            json!({"layer":i.symmetry,"center":[30,30],"angle":0.5,"divisions":3,"mirror":true}),
        ),
        (
            "add_perspective_grid",
            json!({"points":3,"corners":[[5,5],[50,8],[55,50],[8,48]],"divisions":[4,5,6],"snap":"lines"}),
        ),
        (
            "set_perspective_grid",
            json!({"layer":i.grid,"red":[30,300],"depth_ratio":0.2,"depth_distance":10,"surface":1,"fixed":true,"corners":[[5,5],[50,8],[55,50],[8,48]],"divisions":[4,5,6],"snap":"lines","move":[1,2]}),
        ),
        (
            "add_layer",
            json!({"name":"n","above":i.child,"parent":i.folder}),
        ),
        (
            "add_folder",
            json!({"name":"n","above":i.child,"parent":i.folder,"pass_through":true}),
        ),
        ("delete_layer", json!({"layer":i.hidden})),
        (
            "set_layer",
            json!({"layer":i.folder,"name":"n","opacity":0.5,"visible":true,"blend":"multiply","clipping":true,"pass_through":false,"locks":{"alpha":false,"paint":false,"position":false,"all":false},"selection_source":true,"preview":"auto","preview_size":64,"preview_grid":10}),
        ),
        ("duplicate_layer", json!({"layer":i.folder})),
        ("merge_layers", json!({"mode":"down","layer":i.masked})),
        (
            "bucket_fill",
            json!({"layer":i.raster,"x":60,"y":3,"color":"#ff0000","sample_layer":i.child,"merged":false,"tolerance":3,"mode":"connected","source":{"layer":i.raster},"gap":2,"expand":1,"omissions":true,"antialias":true,"ignore_filled":true,"opacity":0.5,"preview":[0,0,32,32]}),
        ),
        (
            "place_image",
            json!({"png_base64":PNG,"x":3,"y":4,"above":i.raster,"name":"p"}),
        ),
        (
            "pick_color",
            json!({"x":5,"y":6,"layer":i.raster,"reference":false}),
        ),
        (
            "set_reference",
            json!({"png_base64":PNG,"x":1.5,"y":2,"scale":2,"clear":false}),
        ),
        (
            "compare_view",
            json!({"region":[0,0,40,40],"mode":"side_by_side","opacity":0.5,"layers":[i.raster],"max_size":64,"grid":8}),
        ),
        (
            "checkpoint",
            json!({"action":"save","name":"c","preview":"auto"}),
        ),
        (
            "scratch_paint",
            json!({"strokes":[{"points":pts,"brush":{"size":8}}],"clear":true,"size":[64,64],"background":"#ffffff","max_size":64}),
        ),
        ("scratch_pick", json!({"points":[[5,6],[900,-4]]})),
        (
            "move_layer",
            json!({"layer":i.masked,"parent":i.folder,"index":0}),
        ),
        (
            "group_layers",
            json!({"layers":[i.hidden,i.masked],"name":"g"}),
        ),
        ("ungroup", json!({"folder":i.folder})),
        ("merge_folder", json!({"folder":i.folder})),
        (
            "layer_mask",
            json!({"layer":i.raster,"action":"add","init":"hide_all"}),
        ),
        ("get_layer_mask", json!({"layer":i.masked,"max_size":64})),
        (
            "draw_stroke",
            json!({"layer":i.raster,"points":pts,"stabilizer":"3","brush":{"tool":"watercolor","size":8,"color":"#102030","density":0.5,"hardness":0.5,"spacing":0.1,"details":{"curve_interpolation":true}},"brushes":{"a":{"size":3}},"target":"pixels","symmetry":{"kind":"point","center":[30,30],"angle":0.2,"divisions":3,"mirror":true},"preview":"auto","preview_size":64,"preview_grid":8}),
        ),
        (
            "fill_layer",
            json!({"layer":i.raster,"color":"#010203","opacity":0.5,"target":"pixels","preview":"full"}),
        ),
        (
            "adjust_hue_saturation",
            json!({"layer":i.raster,"hue":10,"saturation":10,"lightness":10,"colorize":true}),
        ),
        (
            "adjust_brightness_contrast",
            json!({"layer":i.raster,"brightness":10,"contrast":10,"saturation":10}),
        ),
        (
            "gaussian_blur",
            json!({"layer":i.raster,"radius":2,"sample_outside":true}),
        ),
        ("luminance_to_opacity", json!({"layer":i.raster})),
        ("list_assets", json!({"kind":"paper"})),
        (
            "create_asset_from_layer",
            json!({"layer":i.raster,"kind":"paper","name":"fault-asset","mode":"alpha"}),
        ),
        (
            "preview_brush",
            json!({"brushes":[{"size":8}],"background":"#ffffff","bands":["#ff0000","#00ff00"],"max_size":64}),
        ),
        ("list_brush_presets", json!({})),
        (
            "save_brush_preset",
            json!({"name":"mine","usage":"u","brush":{"size":5}}),
        ),
        (
            "preview_paper",
            json!({"name":"missing","strengths":[10],"scale":100,"color":"#ff0000"}),
        ),
        (
            "set_layer_effect",
            json!({"layer":i.raster,"effect":"water_fringe","width":3,"strength":50,"threshold":50}),
        ),
        (
            "add_text",
            json!({"name":"t","text":"Hi","font":"Arial","size":12,"color":"#000000","bold":true,"italic":true,"vertical":true,"x":5,"y":6}),
        ),
        (
            "set_text",
            json!({"layer":i.text,"text":"Hi","font":"Arial","size":12,"color":"#000000","bold":true,"italic":true,"vertical":true,"hinted":true,"x":5,"y":6}),
        ),
        ("list_fonts", json!({})),
        ("get_text", json!({"layer":i.text})),
        (
            "add_pen_layer",
            json!({"name":"p","above":i.raster,"parent":null}),
        ),
        (
            "add_shape_layer",
            json!({"name":"p","above":i.raster,"parent":null}),
        ),
        (
            "add_figure",
            json!({"layer":i.shape,"kind":"ellipse","rect":[5,6,30,40],"color":"#ff0000"}),
        ),
        (
            "pen_stroke",
            json!({"layer":i.pen,"points":pts,"style":{"size":3,"color":"#ff0000"},"tolerance":1,"curve":"bezier","symmetry":{"kind":"line","center":[30,30],"angle":0.2},"preview":"auto"}),
        ),
        (
            "pen_path",
            json!({"layer":i.pen,"nodes":[{"x":5,"y":6,"pressure":0.5,"sharp":true,"handle_in":[4,4],"handle_out":[9,9],"pressure_points":[{"at":0.5,"pressure":0.7}]},{"x":30,"y":20}],"closed":true,"style":{"size":3},"curve":"normal","preview":"auto"}),
        ),
        ("get_pen_paths", json!({"layer":i.pen})),
        (
            "edit_pen_paths",
            json!({"layer":i.pen,"action":"erase","paths":[i.path],"points":[[30,10]],"radius":5,"extent":"touched","scope":"all"}),
        ),
        ("rasterize_layer", json!({"layer":i.pen})),
        (
            "set_paper",
            json!({"layer":i.raster,"name":"missing","strength":50,"scale":100,"apply_to_lines":true}),
        ),
        (
            "outline",
            json!({"layer":i.raster,"color":"#ffffff","width":3,"position":"outside","canvas_border":true}),
        ),
        (
            "gradient",
            json!({"layer":i.raster,"from":[0,0],"to":[60,60],"start":"#ff0000","end":"#00ff00","reverse":true,"s_curve":true,"opacity":0.5,"preview":"auto"}),
        ),
        ("clear_layer", json!({"layer":i.masked,"target":"mask"})),
        (
            "select",
            json!({"shape":"rect","rect":[3,4,30,30],"combine":"replace"}),
        ),
        (
            "modify_selection",
            json!({"action":"grow","pixels":3,"radius":2}),
        ),
        ("get_selection", json!({"image":true,"max_size":64})),
        ("move_pixels", json!({"layer":i.raster,"dx":3,"dy":-4})),
        (
            "transform_layer",
            json!({"layer":i.raster,"scale_x":1.5,"scale_y":0.5,"rotate_degrees":30,"translate_x":2,"translate_y":3,"center":[20,20],"nodes":[],"keep_line_width":true,"mode":"nearest"}),
        ),
        (
            "warp_layer",
            json!({"layer":i.raster,"corners":[[0,0],[50,5],[45,45],[3,40]],"perspective":0.5,"source_rect":[0,0,40,40],"mode":"bicubic"}),
        ),
        (
            "grid_warp_layer",
            json!({"layer":i.raster,"source_rect":[0,0,40,40],"cols":3,"rows":3,"nodes":[{"col":1,"row":1,"dx":4,"dy":5}],"kind":"lattice","mode":"nearest"}),
        ),
        (
            "flip_rotate_layer",
            json!({"layer":i.raster,"action":"rotate_cw"}),
        ),
        (
            "change_canvas",
            json!({"action":"resize","width":70,"height":60,"anchor":"center"}),
        ),
        (
            "apply_commands",
            json!({"commands":[{"op":"add_layer"},{"op":"stroke","layer":i.raster,"points":pts,"brush":{"base":"a"}},{"op":"fill","layer":i.child,"color":"#112233"}],"brushes":{"a":{"size":3}},"undo":"group","on_error":"rollback","dry_run":false,"preview":"auto"}),
        ),
        ("undo", json!({"scope":"step","steps":1,"preview":"auto"})),
        ("redo", json!({"scope":"step","steps":1,"preview":"auto"})),
        (
            "get_canvas",
            json!({"max_size":64,"region":[0,0,40,40],"grid":10,"layers":[i.raster]}),
        ),
        ("open_file", json!({"path":file("missing.sai2")})),
        ("save_file", json!({"path":file("a.sai2"),"verify":true})),
        (
            "export_jpeg",
            json!({"path":file("a.jpg"),"quality":90,"subsampling":"4:2:0"}),
        ),
        ("export_bmp", json!({"path":file("a.bmp"),"alpha":true})),
        ("export_tga", json!({"path":file("a.tga"),"alpha":true})),
        ("export_png", json!({"path":file("a.png")})),
    ]
}

/// A 2x2 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFElEQVR4nGP8z8Dwn4GBgYGJAQoAHxcCAr7pC1wAAAAASUVORK5CYII=";

/// Tools the window adds (`e2e/window.rs` covers them).
fn hostile_values() -> Vec<Value> {
    let big: String = "A".repeat(70_000);
    let mut v = vec![
        json!(null),
        json!(true),
        json!(0),
        json!(1),
        json!(-1),
        json!(0.5),
        json!(255),
        json!(256),
        json!(65536),
        json!(i32::MAX),
        json!(i32::MIN),
        json!(u32::MAX),
        json!(u64::MAX),
        json!(i64::MIN),
        json!(1e-300),
        json!(1e39),
        json!(-1e39),
        json!(1e300),
        json!(-1.7e308),
        json!(3.4e38),
        json!(""),
        json!("x"),
        json!("\u{0}\u{1}\u{1b}[2J\u{202e}\u{2066}\u{feff}"),
        json!("NUL"),
        json!("#gg0000"),
        json!("#ffffff"),
        json!("all"),
        json!("auto"),
        json!([]),
        json!({}),
        json!([[]]),
        json!([null]),
        json!([0, 0, 0, 0]),
        json!([5, 5, 5, 5]),
        json!([u32::MAX, 0, u32::MAX, 1]),
        json!([1e300, -1e300]),
        json!([-1e9, 1e9, 1e9, -1e9]),
        json!([[1e300, 1e300], [0, 0], [1e300, -1e300]]),
        json!({"kind":"point","divisions":255}),
    ];
    v.push(Value::String(big));
    v
}

/// Every place in `v`, as JSON pointers.
fn places(v: &Value, at: String, out: &mut Vec<String>) {
    if !at.is_empty() {
        out.push(at.clone());
    }
    match v {
        Value::Object(o) => o
            .iter()
            .for_each(|(k, v)| places(v, format!("{at}/{k}"), out)),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .for_each(|(i, v)| places(v, format!("{at}/{i}"), out)),
        _ => {}
    }
}

fn mutations(base: &Value, schema: &Map<String, Value>) -> Vec<(String, Value)> {
    let mut out = vec![
        ("base".to_owned(), base.clone()),
        ("nothing".into(), json!({})),
    ];
    let mut at = Vec::new();
    places(base, String::new(), &mut at);
    let mut base = base.clone();
    // fields the base call leaves out, from the schema
    if let Some(p) = schema.get("properties").and_then(Value::as_object) {
        for k in p.keys() {
            if base.get(k).is_none() {
                at.push(format!("/{k}"));
            }
        }
    }
    for a in at {
        let (parent, key) = a.rsplit_once('/').unwrap();
        for v in hostile_values() {
            let mut m = base.clone();
            match m.pointer_mut(parent) {
                Some(Value::Object(o)) => {
                    o.insert(key.to_owned(), v.clone());
                }
                Some(Value::Array(l)) => l[key.parse::<usize>().unwrap()] = v.clone(),
                _ => unreachable!(),
            }
            let shown = v.to_string();
            out.push((
                format!(
                    "{a} = {}",
                    &shown[..shown
                        .len()
                        .min(60)
                        .min(shown.char_indices().nth(40).map_or(60, |c| c.0))]
                ),
                m,
            ));
        }
        let mut m = base.clone();
        if let Some(Value::Object(o)) = m.pointer_mut(parent)
            && o.remove(key).is_some()
        {
            out.push((format!("without {a}"), m));
        }
    }
    base["surprise"] = json!({"extra":[1,2,3]});
    out.push(("extra field".into(), base));
    out
}

/// Paths stay inside the test's own directory: only fields that cannot
/// name a file are mutated freely.
fn is_path(tool: &str, place: &str) -> bool {
    place.contains("/path") || (tool == "create_asset_from_layer" && place.contains("/name"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn every_tool_has_a_base_call() {
    let rig = Rig::new(64, 64).await;
    let tools: BTreeSet<_> = rig
        .client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    let calls: BTreeSet<_> = base_calls(&rig.ids, std::path::Path::new("C:\\"))
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    assert_eq!(tools, calls);
}

fn quiet_panics() {
    std::panic::set_hook(Box::new(|i| {
        println!("PANIC HOOK: {}", i.to_string().replace('\n', " "))
    }));
}

/// All mutations of all tools, one fresh server each time something changed.
/// `SUMI_FAULT_TOOL=name` limits it to one tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "long sweep: cargo test -p sumi-mcp --test fault_tools -- --ignored --nocapture sweep"]
async fn sweep_every_tool() {
    quiet_panics();
    let dir = std::env::temp_dir().join(format!("sumi-fault-tools-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    sumi_core::texture::set_roots(vec![dir.join("assets")]);
    let only = std::env::var("SUMI_FAULT_TOOL").ok();
    let mut rig = Rig::new(64, 64).await;
    let schemas: std::collections::HashMap<_, _> = rig
        .client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| (t.name.to_string(), t.input_schema))
        .collect();
    let (mut n, mut accepted, mut bad) = (0, 0, 0);
    let mut fresh = rig.state();
    for (tool, base) in base_calls(&rig.ids, &dir) {
        if only.as_deref().is_some_and(|o| o != tool) {
            continue;
        }
        let t0 = Instant::now();
        let (mut count, mut ok) = (0, 0);
        for (what, args) in mutations(&base, &schemas[tool]) {
            if is_path(tool, &what) {
                continue;
            }
            if matches!(tool, "redo") {
                let _ = rig.call("undo", json!({"scope":"step"})).await;
                fresh = rig.state();
            }
            if matches!(tool, "compare_view") {
                let _ = rig.call("set_reference", json!({"png_base64":PNG})).await;
            }
            let start = Instant::now();
            let before_peak = peak_during(|| ()).1;
            let got = rig.call(tool, args).await;
            let took = start.elapsed();
            let _ = before_peak;
            count += 1;
            let mut renew = false;
            match got {
                Err(e) => {
                    bad += 1;
                    println!("BAD {tool} {what}: {e}");
                    renew = true;
                }
                Ok((true, text)) => {
                    if rig.state() != fresh {
                        bad += 1;
                        println!(
                            "BAD {tool} {what}: refused but changed: {}",
                            &text[..text.len().min(200)]
                        );
                        renew = true;
                    }
                    if text.trim().is_empty() {
                        println!("ODD {tool} {what}: empty error");
                    }
                    if text.len() > 4000 {
                        println!("ODD {tool} {what}: error of {} bytes", text.len());
                    }
                }
                Ok((false, _)) => {
                    ok += 1;
                    renew = rig.state() != fresh;
                }
            }
            if took > Duration::from_millis(1500) {
                println!("SLOW {tool} {what}: {took:?}");
            }
            if renew || tool == "redo" || tool == "checkpoint" {
                rig = Rig::new(64, 64).await;
                fresh = rig.state();
            }
        }
        println!("{tool}: {count} calls, {ok} accepted, {:?}", t0.elapsed());
        n += count;
        accepted += ok;
    }
    std::fs::remove_dir_all(&dir).unwrap();
    println!("{n} calls, {accepted} accepted, {bad} bad");
    assert_eq!(bad, 0);
}
