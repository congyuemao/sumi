//! Hostile single commands against `Editor::apply`: a refused command must
//! change nothing, an accepted one must leave a sound document that undo
//! and redo can cross, and neither may panic, hang or eat the memory.

mod fault_support;

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use fault_support::*;
use serde_json::{Value, json};
use sumi_core::{Command, Editor};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Apply `v` to a fresh menagerie, check atomicity, invariants, undo, redo.
fn probe(w: u32, h: u32, prepare: &[Value], v: Value) -> Result<String, String> {
    let (mut ed, _) = menagerie(w, h);
    for p in prepare {
        ed.apply(cmd(p.clone()))
            .map_err(|e| format!("prepare {p}: {e}"))?;
    }
    probe_on(&mut ed, v)
}

fn probe_on(ed: &mut Editor, v: Value) -> Result<String, String> {
    let c: Command = match serde_json::from_value(v) {
        Ok(c) => c,
        Err(e) => return Ok(format!("not a command: {e}")),
    };
    let before = whole_state(ed);
    match ed.apply(c) {
        Err(e) => {
            if whole_state(ed) != before {
                return Err(format!("refused ({e}) but changed the document"));
            }
            Ok(format!("refused: {e}"))
        }
        Ok(_) => {
            check_invariants(ed.document())?;
            let after = snapshot(ed.document());
            ed.undo().map_err(|e| format!("undo: {e}"))?;
            if snapshot(ed.document())[..] != before[..before.len() - 1] {
                return Err("undo does not restore the document".into());
            }
            ed.redo().map_err(|e| format!("redo: {e}"))?;
            if snapshot(ed.document()) != after {
                return Err("redo does not restore the document".into());
            }
            Ok("applied".into())
        }
    }
}

struct Report {
    text: String,
    time: Duration,
    peak: usize,
    bad: bool,
}

/// Run `f` on its own thread so a panic is a finding and a hang ends the
/// run with the culprit's name (threads cannot be killed).
fn guarded(limit: Duration, f: impl FnOnce() -> Result<String, String> + Send + 'static) -> Report {
    let (tx, rx) = mpsc::channel();
    let start = Instant::now();
    let (got, peak) = peak_during(|| {
        let t = std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(limit) {
            Ok(r) => r,
            Err(mpsc::RecvTimeoutError::Timeout) if OVER.load(Relaxed) => Err("MEMORY".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err("HANG".into()),
            Err(_) => {
                let p = t.join().unwrap_err();
                let msg = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                Err(format!("PANIC {msg}"))
            }
        }
    });
    let bad = got.is_err();
    Report {
        text: got.unwrap_or_else(|e| format!("*** {e}")),
        time: start.elapsed(),
        peak,
        bad,
    }
}

/// Every command with a layer, on every kind of layer, with extreme values.
fn hostile(ids: Ids) -> Vec<(u32, u32, Vec<Value>, Value)> {
    let mut out = Vec::new();
    let small = |v: Value| (64, 64, vec![], v);
    let sel = json!({"op":"select_rect","x0":3,"y0":4,"x1":30,"y1":33});
    let big = [0.0, 0.5, -1.0, 1e7, -1e9, 1e10, 3e38, 1e300, -1e300];
    let r = ids.raster;
    let layers = [
        ids.raster,
        ids.folder,
        ids.pen,
        ids.shape,
        ids.text,
        ids.grid,
        ids.ruler,
        ids.symmetry,
        ids.locked,
        ids.hidden,
        ids.masked,
        0,
        9999,
        u32::MAX,
    ];
    let mut both = |v: Value| {
        out.push(small(v.clone()));
        out.push((64, 64, vec![sel.clone()], v));
    };
    for l in layers {
        for (dx, dy) in [
            (i32::MIN, 0),
            (0, i32::MIN),
            (i32::MAX, i32::MAX),
            (400_000, -400_000),
            (400_001, 0),
            (3, -4),
        ] {
            both(json!({"op":"move_pixels","layer":l,"dx":dx,"dy":dy}));
        }
        for v in big {
            both(json!({"op":"transform_layer","layer":l,"translate_x":v}));
            both(json!({"op":"transform_layer","layer":l,"scale_x":v,"scale_y":1.0/(v+0.25)}));
            both(json!({"op":"transform_layer","layer":l,"rotate_degrees":v}));
            both(json!({"op":"transform_layer","layer":l,"scale_x":2,"center":[v,-v]}));
            both(json!({"op":"transform_layer","layer":l,"matrix":[1,0,v,0,1,-v]}));
            both(
                json!({"op":"warp_layer","layer":l,"corners":[[v,0],[v+40.0,0],[v+40.0,40],[v,40]]}),
            );
            both(
                json!({"op":"warp_layer","layer":l,"corners":[[v,0],[0,v],[40,40],[-v,40]],"perspective":1}),
            );
            both(
                json!({"op":"warp_layer","layer":l,"corners":[[0,0],[40,0],[40,40],[0,40]],"source_rect":[v,v,v+1.0,v+1e-9+1.0]}),
            );
            both(
                json!({"op":"gradient","layer":l,"from":[v,-v],"to":[0,1],"start":"#ff0000","end":"#00ff00"}),
            );
            both(
                json!({"op":"gradient","layer":l,"from":[v,v],"to":[v+1.0,v],"circular":true,"start":"#ff0000"}),
            );
            both(json!({"op":"bucket_fill","layer":l,"x":v,"y":-v,"color":"#123456"}));
            both(json!({"op":"set_text","layer":l,"x":v}));
            both(json!({"op":"set_text","layer":l,"size":v}));
            for size in [0.1, 5000.0] {
                both(
                    json!({"op":"stroke","layer":l,"brush":{"size":size},"points":[{"x":0,"y":0},{"x":v,"y":-v}]}),
                );
            }
            both(
                json!({"op":"pen_stroke","layer":l,"points":[{"x":0,"y":0},{"x":v,"y":3},{"x":5,"y":v}]}),
            );
            both(
                json!({"op":"pen_path","layer":l,"nodes":[{"x":0,"y":0},{"x":v,"y":3},{"x":5,"y":-v}]}),
            );
            both(json!({"op":"add_figure","layer":l,"rect":[0,0,v,9]}));
            both(json!({"op":"move_pen_paths","layer":l,"paths":[ids.path],"dx":v,"dy":0}));
            both(json!({"op":"erase_pen_lines","layer":l,"points":[[0,0],[v,v]],"radius":5}));
            both(
                json!({"op":"erase_pen_layers","layer":l,"points":[[0,30],[v,30]],"radius":v,"extent":"intersection"}),
            );
        }
        for op in ["flip_layer"] {
            for h in [true, false] {
                both(json!({"op":op,"layer":l,"horizontal":h}));
            }
        }
        both(json!({"op":"rotate_layer_90","layer":l,"clockwise":true}));
        both(json!({"op":"delete_layer","layer":l}));
        both(json!({"op":"duplicate_layer","layer":l}));
        both(json!({"op":"merge_down","layer":l}));
        both(json!({"op":"merge_down","layer":l,"keep_upper":true}));
        both(json!({"op":"merge_clipping_group","layer":l}));
        both(json!({"op":"ungroup","folder":l}));
        both(json!({"op":"merge_folder","folder":l}));
        both(json!({"op":"group_layers","layers":[l]}));
        both(json!({"op":"group_layers","layers":[l,l]}));
        both(json!({"op":"group_layers","layers":[l,ids.child]}));
        both(json!({"op":"move_layer","layer":l,"parent":ids.folder,"index":0}));
        both(json!({"op":"move_layer","layer":l,"parent":l,"index":0}));
        both(json!({"op":"move_layer","layer":l,"index":usize::MAX}));
        both(json!({"op":"rasterize_layer","layer":l}));
        both(json!({"op":"clear","layer":l}));
        both(json!({"op":"clear","layer":l,"target":"mask"}));
        both(json!({"op":"clear","layer":l,"target":"selection"}));
        both(json!({"op":"fill","layer":l,"color":"#112233"}));
        both(json!({"op":"fill","layer":l,"color":"#112233","target":"mask"}));
        both(json!({"op":"fill","layer":l,"color":"#112233","opacity":1e39}));
        for init in ["reveal_all", "hide_all", "from_selection"] {
            both(json!({"op":"add_mask","layer":l,"init":init}));
        }
        for op in ["delete_mask", "apply_mask", "invert_mask"] {
            both(json!({"op":op,"layer":l}));
        }
        both(json!({"op":"set_mask_enabled","layer":l,"enabled":false}));
        both(json!({"op":"select_from_layer_opacity","layer":l}));
        both(json!({"op":"luminance_to_opacity","layer":l}));
        both(json!({"op":"gaussian_blur","layer":l,"radius":1000}));
        both(json!({"op":"gaussian_blur","layer":l,"radius":0.1}));
        both(json!({"op":"outline","layer":l,"color":"#ffffff","width":100,"position":"outside"}));
        both(
            json!({"op":"adjust_hue_saturation","layer":l,"hue":180,"saturation":100,"lightness":-100}),
        );
        both(
            json!({"op":"adjust_brightness_contrast","layer":l,"brightness":100,"contrast":100,"saturation":-100}),
        );
        both(
            json!({"op":"set_layer","layer":l,"visible":true,"clipping":true,"pass_through":true}),
        );
        both(json!({"op":"set_layer","layer":l,"visible":true,"clipping":true}));
        both(
            json!({"op":"set_paper","layer":l,"paper":{"name":"missing","strength":100,"scale":100,"flag":1}}),
        );
        both(
            json!({"op":"set_layer_effect","layer":l,"fringe":{"kind":"watr","width":15,"strength":100}}),
        );
        both(
            json!({"op":"set_layer_effect","layer":l,"fringe":{"kind":"????????","width":15,"strength":100}}),
        );
        both(json!({"op":"materialize_symmetry","layer":l,"paths":[ids.path]}));
        both(
            json!({"op":"select_wand","x":5,"y":5,"source":{"layer":l},"gap":20,"expand":10,"omissions":true,"antialias":true}),
        );
        both(json!({"op":"delete_pen_paths","layer":l,"paths":[ids.path,ids.path]}));
        both(json!({"op":"delete_pen_paths","layer":l,"paths":[u32::MAX]}));
        both(
            json!({"op":"set_pen_style","layer":l,"paths":[ids.path],"size":1000,"hardness":4,"binary":true}),
        );
        for node in [0usize, 2, 3, usize::MAX] {
            let t = json!({"path":ids.path,"node":node});
            for e in [
                json!({"operation":"insert_node","target":t,"t":1e-300}),
                json!({"operation":"insert_node","target":t,"t":0.5}),
                json!({"operation":"delete_node","target":t}),
                json!({"operation":"duplicate","path":ids.path,"delta":[1e7,-1e7]}),
                json!({"operation":"move_shape","path":ids.path,"delta":[1e7,-1e7]}),
                json!({"operation":"connect","from":t,"to":t}),
                json!({"operation":"connect","from":t,"to":{"path":ids.path,"node":0}}),
                json!({"operation":"transform","nodes":[t],"matrix":[1e300,0,0,0,1e300,0]}),
                json!({"operation":"transform","nodes":[t,t],"matrix":[0,0,0,0,0,0]}),
                json!({"operation":"deform","target":t,"fraction":1.0,"delta":[1e7,1e7]}),
                json!({"operation":"deform","target":t,"fraction":0.5,"delta":[1e300,0]}),
                json!({"operation":"deform","target":t,"fraction":null,"delta":[0,0]}),
                json!({"operation":"deform_anchor","target":t}),
                json!({"operation":"corner","target":t}),
                json!({"operation":"handle","target":t,"incoming":true,"mode":"stretch","at":[1e7,1e7]}),
            ] {
                both(json!({"op":"edit_pen_geometry","layer":l,"edit":e}));
            }
        }
    }
    for v in big {
        for combine in ["replace", "add", "subtract", "intersect"] {
            both(json!({"op":"select_rect","x0":-v,"y0":0,"x1":v,"y1":20,"combine":combine}));
            both(
                json!({"op":"select_ellipse","x0":-v,"y0":-v,"x1":v+1.0,"y1":v,"combine":combine}),
            );
            both(
                json!({"op":"select_polygon","points":[[-v,0],[v,3],[5,v],[9,-v]],"combine":combine}),
            );
        }
        both(json!({"op":"select_polygon","points":[[-1e308,-1e308],[1e308,1e308],[1e308,v]]}));
        both(json!({"op":"select_wand","x":v,"y":v,"source":"flattened"}));
        both(json!({"op":"feather_selection","radius":v}));
        both(json!({"op":"set_canvas_print","print":{"dpi":v}}));
        both(
            json!({"op":"stroke","layer":r,"target":"selection","points":[{"x":0,"y":0},{"x":v,"y":v}]}),
        );
        both(json!({"op":"add_text_layer","x":v,"y":v,"text":"x"}));
        both(json!({"op":"add_text_layer","x":0,"y":0,"text":"x","size":v}));
    }
    for (a, b) in [
        (0, 0),
        (1, 1),
        (100_000, 100_000),
        (100_000, 1),
        (u32::MAX, 5),
    ] {
        both(json!({"op":"resize_canvas","width":a,"height":b}));
        both(json!({"op":"resample_canvas","width":a,"height":b}));
        both(json!({"op":"resample_canvas","width":a,"height":b,"mode":"nearest"}));
        both(json!({"op":"paste_image","x":0,"y":0,"width":a,"height":b,"rgba":[1,2,3,4]}));
        both(
            json!({"op":"paste_image","x":i32::MAX,"y":i32::MIN,"width":a,"height":b,"rgba":[1,2,3,4]}),
        );
    }
    for e in [i32::MIN, -999_999, -64, -63, 999_999, i32::MAX] {
        both(json!({"op":"extend_canvas","left":e}));
        both(json!({"op":"extend_canvas","left":e,"right":e}));
        both(json!({"op":"extend_canvas","top":e,"bottom":99_936}));
    }
    for v in [
        json!({"op":"trim_canvas"}),
        json!({"op":"flip_canvas","horizontal":true}),
        json!({"op":"rotate_canvas_90","clockwise":false}),
        json!({"op":"flatten"}),
        json!({"op":"merge_visible"}),
        json!({"op":"select_all"}),
        json!({"op":"deselect"}),
        json!({"op":"invert_selection"}),
        json!({"op":"grow_selection","pixels":100}),
        json!({"op":"grow_selection","pixels":100,"grow":false}),
        json!({"op":"grow_selection","pixels":0}),
        json!({"op":"grow_selection","pixels":u32::MAX}),
        json!({"op":"shrink_selection","pixels":100,"canvas_border":true}),
        json!({"op":"insert_layer_data","data":[]}),
        json!({"op":"insert_layer_data","data":[255,255,255,255,255,255,255,255]}),
    ] {
        both(v);
    }
    out
}

/// The whole table. Release: about a minute; run it in the dev profile too
/// (overflow checks): `cargo test -p sumi-core --test fault_commands -- --ignored --nocapture sweep`.
#[test]
#[ignore = "long sweep; run by hand after changing limits or coordinates"]
fn sweep() {
    let (_, ids) = menagerie(64, 64);
    let mut worst = Vec::new();
    let mut bad = 0;
    let mut cases = hostile(ids);
    // SUMI_FAULT_FROM=n skips the first n cases, to go on after a case that
    // hung or ran into the memory ceiling (its thread cannot be stopped).
    let from = std::env::var("SUMI_FAULT_FROM").map_or(0, |v| v.parse().unwrap());
    let n = cases.len();
    for (at, (w, h, prepare, v)) in cases.drain(..).enumerate().skip(from) {
        let line = format!(
            "{v}{}",
            if prepare.is_empty() {
                ""
            } else {
                " [selection]"
            }
        );
        let r = guarded(Duration::from_secs(90), move || probe(w, h, &prepare, v));
        if r.bad {
            bad += 1;
            println!("BAD #{at} {line}\n    {}", r.text);
            if r.text.contains("HANG") || r.text.contains("MEMORY") {
                println!("stuck: continue with SUMI_FAULT_FROM={}", at + 1);
                std::process::exit(3);
            }
        }
        if r.time > Duration::from_millis(400) || r.peak > 200 << 20 {
            worst.push((r.time, r.peak >> 20, line, r.text));
        }
    }
    worst.sort_by_key(|w| std::cmp::Reverse(w.0));
    for (t, mb, line, text) in worst.iter().take(60) {
        println!(
            "SLOW {t:?} {mb} MiB {line} -> {}",
            &text[..text.len().min(90)]
        );
    }
    println!("{n} cases, {bad} bad, {} slow or large", worst.len());
    assert_eq!(bad, 0);
}
