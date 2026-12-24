//! Random command sequences against `Editor`, valid and invalid mixed.
//!
//! A sequence is a list of plain numbers; [`command`] turns each into a
//! command against the document as it is at that moment, so most steps make
//! sense (real layer ids, coordinates near the canvas) and proptest can
//! still shrink a failure to a few short steps. The model beside the editor
//! is simply every snapshot seen so far.

mod fault_support;

use fault_support::*;
use proptest::prelude::*;
use serde_json::{Value, json};
use sumi_core::command::{HistoryScope, MemorySpill, RecordedEdit};
use sumi_core::{Command, Document, Editor};

type Step = (u8, u32, i16, i16, u8);

/// The command for one step, or `None` for the history steps the caller
/// handles.
fn command(doc: &Document, (op, pick, a, b, c): Step) -> Command {
    let layers = doc.walk();
    // one in sixteen is a stale id
    let id = |n: u32| {
        if n % 16 == 15 {
            777_777
        } else {
            layers[n as usize % layers.len()].id
        }
    };
    let folders: Vec<_> = layers
        .iter()
        .filter(|l| l.is_folder())
        .map(|l| l.id)
        .collect();
    let folder = |n: u32| -> Value {
        if folders.is_empty() || n.is_multiple_of(3) {
            json!(null)
        } else {
            json!(folders[n as usize % folders.len()])
        }
    };
    let l = id(pick);
    let other = id(pick / 16);
    let path = layers
        .iter()
        .find(|x| x.id == l)
        .and_then(|x| x.linework.as_ref())
        .and_then(|w| w.paths().first().map(|p| p.id))
        .unwrap_or(1);
    let (x, y) = (f64::from(a) / 8.0, f64::from(b) / 8.0);
    let combine = ["replace", "add", "subtract", "intersect"][usize::from(c) % 4];
    let color = format!("#{:02x}{:02x}{:02x}", c, a as u8, b as u8);
    let target = ["pixels", "pixels", "mask", "selection"][usize::from(c) % 4];
    let flag = c % 2 == 0;
    let tool = [
        "pencil",
        "brush",
        "eraser",
        "watercolor",
        "marker",
        "binary",
        "smudge",
        "blur",
    ][usize::from(c / 4) % 8];
    let v = match op {
        0..=5 => {
            json!({"op":"stroke","layer":l,"target":target,"brush":{"tool":tool,"size":1 + c % 40,"color":color},
            "points":[{"x":x,"y":y},{"x":y,"y":x,"pressure":0.4}]})
        }
        6 => {
            json!({"op":"fill","layer":l,"color":color,"opacity":f32::from(c)/250.0,"target":target})
        }
        7 => json!({"op":"clear","layer":l,"target":target}),
        8 => {
            json!({"op":"bucket_fill","layer":l,"x":x,"y":y,"color":color,"tolerance":c,"source":if flag {json!("flattened")} else {json!({"layer":other})}})
        }
        9 => {
            json!({"op":"add_layer","above":if flag {json!(l)} else {json!(null)},"parent":folder(pick)})
        }
        10 => json!({"op":"add_folder","parent":folder(pick),"pass_through":flag}),
        11 => json!({"op":"delete_layer","layer":l}),
        12 => json!({"op":"duplicate_layer","layer":l}),
        13 => json!({"op":"merge_down","layer":l,"keep_upper":flag}),
        14 => json!({"op":"merge_clipping_group","layer":l}),
        15 => json!({"op":(["merge_visible","flatten"][usize::from(c > 200)])}),
        16 | 17 => json!({"op":"move_layer","layer":l,"parent":folder(pick / 7),"index":c % 9}),
        18 => json!({"op":"group_layers","layers":if flag {json!([l])} else {json!([l, other])}}),
        19 => json!({"op":"ungroup","folder":folder(pick).as_u64().unwrap_or(l.into())}),
        20 => json!({"op":"merge_folder","folder":folder(pick).as_u64().unwrap_or(l.into())}),
        21 | 22 => {
            json!({"op":"set_layer","layer":l,"opacity":f32::from(c)/250.0,"visible":c % 3 != 0,"clipping":flag,
            "blend":(["normal","multiply","screen"][usize::from(c) % 3]),
            "locks":{"alpha":c % 16 == 1,"paint":c % 16 == 2,"position":c % 16 == 3,"all":c % 16 == 4}})
        }
        23 => {
            json!({"op":"add_mask","layer":l,"init":(["reveal_all","hide_all","from_selection"][usize::from(c) % 3])})
        }
        24 => {
            json!({"op":(["delete_mask","apply_mask","invert_mask"][usize::from(c) % 3]),"layer":l})
        }
        25 => json!({"op":"set_mask_enabled","layer":l,"enabled":flag}),
        26 => json!({"op":"select_rect","x0":0,"y0":y,"x1":x,"y1":40,"combine":combine}),
        27 => {
            json!({"op":"select_ellipse","x0":-x,"y0":-4,"x1":30,"y1":y,"combine":combine,"antialias":flag})
        }
        28 => {
            json!({"op":"select_polygon","points":[[x,y],[y,x],[30,5],[-3,60]],"combine":combine})
        }
        29 => {
            json!({"op":"select_wand","x":x,"y":y,"source":"flattened","tolerance":c,"gap":c % 4,"expand":c % 3,"combine":combine})
        }
        30 => json!({"op":"select_from_layer_opacity","layer":l,"combine":combine}),
        31 => json!({"op":(["select_all","deselect","invert_selection"][usize::from(c) % 3])}),
        32 => json!({"op":"grow_selection","pixels":c % 12,"grow":flag}),
        33 => json!({"op":"feather_selection","radius":f32::from(c)/20.0}),
        34 | 35 => json!({"op":"move_pixels","layer":l,"dx":a / 8,"dy":b / 8}),
        36 => {
            json!({"op":"transform_layer","layer":l,"scale_x":0.5 + f32::from(c)/128.0,"rotate_degrees":x,"translate_y":y / 8.0,"mode":"bilinear"})
        }
        37 => {
            json!({"op":"warp_layer","layer":l,"corners":[[0,0],[60,x / 9.0],[55,50],[y / 9.0,60]],"perspective":f32::from(c)/255.0})
        }
        38 => json!({"op":"flip_layer","layer":l,"horizontal":flag}),
        39 => json!({"op":"rotate_layer_90","layer":l,"clockwise":flag}),
        40 => json!({"op":"flip_canvas","horizontal":flag}),
        41 => json!({"op":"rotate_canvas_90","clockwise":flag}),
        42 => {
            json!({"op":"resize_canvas","width":20 + u32::from(c),"height":300 - u32::from(c),"anchor":(["top_left","center","bottom_right"][usize::from(c) % 3])})
        }
        43 => json!({"op":"extend_canvas","left":a / 256,"top":b / 256,"right":c % 30}),
        44 => {
            json!({"op":"resample_canvas","width":30 + u32::from(c),"height":90,"mode":"bilinear"})
        }
        45 => json!({"op":"trim_canvas"}),
        46 => {
            json!({"op":"gaussian_blur","layer":l,"radius":0.1 + f32::from(c)/20.0,"sample_outside":flag})
        }
        47 => {
            json!({"op":"adjust_hue_saturation","layer":l,"hue":c,"saturation":a % 100,"lightness":b % 100,"colorize":flag})
        }
        48 => json!({"op":"luminance_to_opacity","layer":l}),
        49 => {
            json!({"op":"outline","layer":l,"color":color,"width":1 + c % 9,"position":(["inside","center","outside"][usize::from(c) % 3]),"canvas_border":flag})
        }
        50 => {
            json!({"op":"gradient","layer":l,"from":[x,y],"to":[y,x],"start":color,"end":if flag {json!("#00ff80")} else {json!(null)},"opacity":0.5})
        }
        51 => {
            json!({"op":"set_layer_effect","layer":l,"fringe":if flag {json!({"kind":"watr","width":3,"strength":60})} else {json!(null)}})
        }
        52 => {
            json!({"op":"pen_path","layer":l,"nodes":[{"x":x,"y":y},{"x":y,"y":x,"pressure":0.3},{"x":9,"y":9}],"closed":flag,"style":{"size":1 + c % 20,"color":color}})
        }
        53 => {
            json!({"op":"pen_stroke","layer":l,"points":[{"x":x,"y":y},{"x":20,"y":x},{"x":y,"y":3}],
            "symmetry":if flag {json!({"kind":"point","center":[30,30],"angle":0.3,"divisions":2,"mirror":true})} else {json!(null)}})
        }
        54 => {
            json!({"op":"add_figure","layer":l,"kind":(["rectangle","ellipse","triangle"][usize::from(c) % 3]),"rect":[0,0,x,y],"color":color})
        }
        55 => {
            json!({"op":"erase_pen_layers","layer":l,"points":[[x,y],[y,x]],"radius":c % 20,"extent":(["touched","intersection","whole"][usize::from(c) % 3]),"scope":(["current","group","all"][usize::from(c) % 3])})
        }
        56 => json!({"op":"move_pen_paths","layer":l,"paths":[path],"dx":x,"dy":y}),
        57 => json!({"op":"edit_pen_geometry","layer":l,"edit":match c % 6 {
            0 => json!({"operation":"insert_node","target":{"path":path,"node":0},"t":0.4}),
            1 => json!({"operation":"delete_node","target":{"path":path,"node":0}}),
            2 => json!({"operation":"duplicate","path":path,"delta":[x,y]}),
            3 => json!({"operation":"corner","target":{"path":path,"node":1}}),
            4 => json!({"operation":"deform","target":{"path":path,"node":0},"fraction":0.5,"delta":[x,y]}),
            _ => json!({"operation":"connect","from":{"path":path,"node":0},"to":{"path":path + 1,"node":0}}),
        }}),
        58 => json!({"op":"materialize_symmetry","layer":l,"paths":[path]}),
        59 => json!({"op":"rasterize_layer","layer":l}),
        60 => {
            json!({"op":"set_text","layer":l,"text":if flag {"i"} else {""},"x":x,"size":4 + c % 30})
        }
        61 => match c % 4 {
            0 => json!({"op":"add_grid_layer","points":2 + c % 3}),
            1 => {
                json!({"op":"add_perspective_ruler_layer","name":null,"above":null,"parent":null,"points":2,"ruler":null})
            }
            2 => {
                json!({"op":"add_symmetry_ruler_layer","name":null,"above":null,"parent":null,"ruler":null})
            }
            _ => json!({"op":(["add_pen_layer","add_shape_layer"][usize::from(c / 4) % 2])}),
        },
        62 => {
            json!({"op":"paste_image","x":a / 8,"y":b / 8,"width":2,"height":2,"rgba":[255,0,0,255,0,255,0,128,0,0,255,3,9,9,9,0]})
        }
        _ => match c % 3 {
            0 => json!({"op":"set_effect_color","color":"vivid"}),
            1 => json!({"op":"set_canvas_print","print":{"dpi":f32::from(c) + 1.0,"unit":"cm"}}),
            _ => {
                json!({"op":"set_paper","layer":l,"paper":{"name":"none","strength":c % 101,"scale":100,"flag":1}})
            }
        },
    };
    cmd(short_numbers(v))
}

/// Round to thousandths. serde_json reads numbers with many digits up to one
/// unit in the last place off (see [`numbers_survive_the_journal`]), which
/// would hide every other difference between a recording and its replay.
fn short_numbers(v: Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => json!((n.as_f64().unwrap() * 1000.0).round() / 1000.0),
        Value::Array(a) => a.into_iter().map(short_numbers).collect(),
        Value::Object(o) => o
            .into_iter()
            .map(|(k, v)| (k, short_numbers(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        v => v,
    }
}

/// FM-07: the journal is JSON. Without serde_json's `float_roundtrip` feature
/// (see the workspace's `Cargo.toml`) a recorded `f64` could come back one unit
/// in the last place off, and a recovered picture was not always the exact one.
#[test]
fn numbers_survive_the_journal() {
    let v = 232.0f64 / 255.0;
    for i in 0..1000 {
        let v = v + f64::from(i) / 977.0;
        let back: f64 = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
        assert_eq!(back, v);
    }
}

/// Replays what an editor recorded, each command through its JSON form, as
/// the recovery journal does.
fn replay(ed: &mut Editor, log: Vec<RecordedEdit>) {
    for e in log {
        match e {
            RecordedEdit::Apply {
                cmd,
                merge,
                author,
                batch,
            } => {
                let text = serde_json::to_string(&*cmd).unwrap();
                let back: Command = serde_json::from_str(&text).unwrap();
                assert_eq!(back, *cmd, "JSON changes the command");
                ed.apply_tagged(back, merge, author, batch)
                    .unwrap_or_else(|e| panic!("replay refuses {text}: {e}"));
            }
            RecordedEdit::Undo => {
                ed.undo().unwrap();
            }
            RecordedEdit::Redo => {
                ed.redo().unwrap();
            }
            RecordedEdit::ClearRedo => ed.clear_redo(),
            RecordedEdit::RestoreRedo => ed.restore_redo(),
            RecordedEdit::BeginBatch => ed.begin_history_batch(),
            RecordedEdit::EndBatch => ed.end_history_batch(),
        }
    }
}

fn run(steps: &[Step], spill: bool) -> Result<usize, TestCaseError> {
    let (mut ed, _) = menagerie(64, 64);
    if spill {
        // budget 0: every record but the newest leaves memory
        ed.set_spill(Box::new(MemorySpill::default()), 0);
    }
    ed.history_limit = 10_000;
    ed.start_recording();
    // `seen[at]` is the current document; the ones after it can be redone
    let mut seen = vec![snapshot(ed.document())];
    let mut at = 0;
    let mut applied = 0;
    let base = ed.history_commands(false, HistoryScope::Step, usize::MAX);
    let mut i = 0;
    while i < steps.len() {
        let step = steps[i];
        i += 1;
        match step.0 {
            64..=66 => {
                if at > 0 {
                    ed.undo().map_err(|e| TestCaseError::fail(e.to_string()))?;
                    at -= 1;
                }
            }
            67 | 68 => {
                if at + 1 < seen.len() {
                    ed.redo().map_err(|e| TestCaseError::fail(e.to_string()))?;
                    at += 1;
                }
            }
            69 | 70 => {
                // a call that fails at the end and takes everything back
                let before = whole_state(&ed);
                let n = usize::from(step.4 % 4);
                let group: Vec<_> = steps[i..]
                    .iter()
                    .take(n)
                    .filter(|s| s.0 < 64)
                    .map(|&s| command(ed.document(), s))
                    .chain([cmd(json!({"op":"delete_layer","layer":777_777}))])
                    .collect();
                i += n.min(steps.len() - i);
                let r = ed.apply_group(group.clone(), "batch", true);
                prop_assert!(r.failed.is_some());
                prop_assert!(r.outcomes.is_empty() && r.rollback_error.is_none());
                prop_assert_eq!(whole_state(&ed), before, "rollback of {:?}", group);
            }
            _ => {
                let c = command(ed.document(), step);
                let before = whole_state(&ed);
                match ed.apply(c.clone()) {
                    Ok(_) => {
                        applied += 1;
                        if let Err(e) = check_invariants(ed.document()) {
                            return Err(TestCaseError::fail(format!("{e} after {c:?}")));
                        }
                        seen.truncate(at + 1);
                        seen.push(snapshot(ed.document()));
                        at += 1;
                    }
                    Err(e) => prop_assert_eq!(whole_state(&ed), before, "{} from {:?}", e, c),
                }
            }
        }
        prop_assert_eq!(&snapshot(ed.document()), &seen[at], "after {:?}", step);
        prop_assert_eq!(
            ed.history_commands(false, HistoryScope::Step, usize::MAX),
            base + at
        );
    }
    let log = ed.take_recording();
    let (mut other, _) = menagerie(64, 64);
    other.history_limit = 10_000;
    replay(&mut other, log);
    prop_assert_eq!(&snapshot(other.document()), &seen[at], "replay");
    for ed in [&mut ed, &mut other] {
        for k in (0..at).rev() {
            ed.undo().map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(&snapshot(ed.document()), &seen[k], "undo to {}", k);
        }
        for (k, want) in seen.iter().enumerate().skip(1) {
            ed.redo().map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(&snapshot(ed.document()), want, "redo to {}", k);
        }
    }
    Ok(applied)
}

fn steps(n: usize) -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        (
            0u8..71,
            any::<u32>(),
            -300i16..900,
            -300i16..900,
            any::<u8>(),
        ),
        1..n,
    )
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 8,
        failure_persistence: None,
        rng_seed: proptest::test_runner::RngSeed::Fixed(0x5075_6d69),
        ..ProptestConfig::default()
    })]
    #[test]
    fn random_sequences_undo_redo_and_replay_exactly(s in steps(30), spill in any::<bool>()) {
        run(&s, spill)?;
    }
}

/// The same with other seeds and many more cases:
/// `SUMI_FAULT_CASES=3000 cargo test -p sumi-core --release --test fault_sequences -- --ignored --nocapture`.
#[test]
#[ignore = "long random search"]
fn random_sequences_long() {
    let cases = std::env::var("SUMI_FAULT_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let total = std::cell::Cell::new(0);
    runner
        .run(&(steps(60), any::<bool>()), |(s, spill)| {
            total.set(total.get() + run(&s, spill)?);
            Ok(())
        })
        .unwrap();
    println!("{cases} cases, {} commands applied", total.get());
}
