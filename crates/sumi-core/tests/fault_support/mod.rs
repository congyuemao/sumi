//! Shared pieces of the fault-injection tests (`fault_*.rs`): a document
//! with one layer of every kind, a comparable snapshot of a whole document,
//! and an allocator that remembers the peak, so a test can say "this small
//! request must not need gigabytes" without watching the process.
#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use serde_json::{Value, json};
use sumi_core::{Color, Command, Document, Editor, LayerId, Outcome};

/// Counts live bytes and their peak. A test binary that wants it declares
/// `#[global_allocator] static A: Counting = Counting;`.
pub struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// Set when a request ran into [`CEILING`].
pub static OVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Most this process may hold. An allocator must not unwind and a failed
/// allocation aborts without naming the case, so the thread that goes over
/// is parked for good: the test sees a hang with [`OVER`] set and ends,
/// before the machine starts to swap.
const CEILING: usize = 900 << 20;

fn count(size: usize) {
    let now = LIVE.fetch_add(size, Relaxed) + size;
    PEAK.fetch_max(now, Relaxed);
    if now > CEILING {
        OVER.store(true, Relaxed);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }
}

// SAFETY: every call is forwarded unchanged to the system allocator; the
// counters never influence the returned pointers.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size());
        // SAFETY: the caller's contract for this method is the one of `System`.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size());
        // SAFETY: the caller's contract for this method is the one of `System`.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        // SAFETY: the caller's contract for this method is the one of `System`.
        unsafe { System.dealloc(p, l) }
    }
}

/// Run `f`; how far the live heap rose above its level at the start.
pub fn peak_during<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = LIVE.load(Relaxed);
    PEAK.store(base, Relaxed);
    let out = f();
    (out, PEAK.load(Relaxed).saturating_sub(base))
}

pub fn cmd(v: Value) -> Command {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"))
}

/// Layer ids of [`menagerie`].
#[derive(Clone, Copy, Debug)]
pub struct Ids {
    pub raster: LayerId,
    pub folder: LayerId,
    /// A raster layer inside `folder`.
    pub child: LayerId,
    pub pen: LayerId,
    /// The path drawn on `pen`.
    pub path: u32,
    pub shape: LayerId,
    pub text: LayerId,
    pub grid: LayerId,
    pub ruler: LayerId,
    pub symmetry: LayerId,
    /// A painted raster layer with every lock set.
    pub locked: LayerId,
    pub hidden: LayerId,
    pub masked: LayerId,
}

pub fn add(ed: &mut Editor, v: Value) -> LayerId {
    match ed.apply(cmd(v.clone())) {
        Ok(Outcome::LayerAdded { layer }) => layer,
        other => panic!("{v}: {other:?}"),
    }
}

/// One layer of every kind on a small canvas, with paint, a mask and a
/// folder. The symmetry ruler is left inactive: an active one would mirror
/// every later stroke that does not say otherwise in the MCP layer.
pub fn menagerie(w: u32, h: u32) -> (Editor, Ids) {
    let mut ed = Editor::new(Document::new(w, h, Some(Color::WHITE)).unwrap());
    let raster = ed.document().layers[0].id;
    let dab = |ed: &mut Editor, layer: LayerId, color: &str| {
        ed.apply(cmd(json!({"op":"stroke","layer":layer,
            "brush":{"size":12,"color":color},
            "points":[{"x":4,"y":5},{"x":40,"y":30}]})))
            .unwrap();
    };
    dab(&mut ed, raster, "#c03020");
    let folder = add(&mut ed, json!({"op":"add_folder"}));
    let child = add(&mut ed, json!({"op":"add_layer","parent":folder}));
    dab(&mut ed, child, "#2040c0");
    let pen = add(&mut ed, json!({"op":"add_pen_layer"}));
    let Ok(Outcome::PathAdded { path, .. }) = ed.apply(cmd(json!({"op":"pen_path","layer":pen,
        "style":{"size":4},"nodes":[{"x":5,"y":50},{"x":30,"y":10},{"x":50,"y":50}]})))
    else {
        panic!("pen path")
    };
    let shape = add(&mut ed, json!({"op":"add_shape_layer"}));
    ed.apply(cmd(
        json!({"op":"add_figure","layer":shape,"rect":[10,10,30,25]}),
    ))
    .unwrap();
    let text = add(
        &mut ed,
        json!({"op":"add_text_layer","x":5,"y":40,"text":"Ab","font":"Arial"}),
    );
    let grid = add(&mut ed, json!({"op":"add_grid_layer","points":3}));
    let ruler = add(
        &mut ed,
        json!({"op":"add_perspective_ruler_layer","name":null,"above":null,"parent":null,"points":2,"ruler":null}),
    );
    let symmetry = add(
        &mut ed,
        json!({"op":"add_symmetry_ruler_layer","name":null,"above":null,"parent":null,"ruler":null}),
    );
    ed.apply(cmd(
        json!({"op":"set_layer","layer":symmetry,"visible":false}),
    ))
    .unwrap();
    let locked = add(&mut ed, json!({"op":"add_layer","name":"locked"}));
    dab(&mut ed, locked, "#208040");
    ed.apply(cmd(json!({"op":"set_layer","layer":locked,
        "locks":{"alpha":true,"paint":true,"position":true,"all":true}})))
        .unwrap();
    let hidden = add(&mut ed, json!({"op":"add_layer","name":"hidden"}));
    dab(&mut ed, hidden, "#808020");
    ed.apply(cmd(
        json!({"op":"set_layer","layer":hidden,"visible":false}),
    ))
    .unwrap();
    let masked = add(&mut ed, json!({"op":"add_layer","name":"masked"}));
    dab(&mut ed, masked, "#802080");
    ed.apply(cmd(json!({"op":"add_mask","layer":masked})))
        .unwrap();
    ed.apply(cmd(json!({"op":"stroke","layer":masked,"target":"mask",
        "brush":{"size":9},"points":[{"x":20,"y":18}]})))
        .unwrap();
    let ids = Ids {
        raster,
        folder,
        child,
        pen,
        path,
        shape,
        text,
        grid,
        ruler,
        symmetry,
        locked,
        hidden,
        masked,
    };
    (ed, ids)
}

fn hash(f: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut h = DefaultHasher::new();
    f(&mut h);
    h.finish()
}

fn mask_line(m: &sumi_core::selection::Mask) -> String {
    let mut keys: Vec<_> = m.tiles.keys().copied().collect();
    keys.sort_unstable();
    keys.into_iter()
        .map(|k| {
            let sum = hash(|h| m.tiles[&k].iter().for_each(|v| v.to_bits().hash(h)));
            format!("{k:?}={sum:x} ")
        })
        .collect()
}

/// Everything a command can change, as text (pixels hashed), one line per
/// layer: unequal snapshots show which layer and which part differ. The id
/// counter is left out on purpose: ids given out by a call that was rolled
/// back are never used again.
pub fn snapshot(doc: &Document) -> Vec<String> {
    let mut out = vec![
        format!(
            "canvas {}x{} {:?} res {} fx {:?} flags {:?}",
            doc.width,
            doc.height,
            doc.canvas_background(),
            doc.resolution,
            doc.effect_color,
            doc.file_extra.flags
        ),
        format!("selection {}", mask_line(doc.selection())),
    ];
    for l in doc.walk() {
        let at = doc.location(l.id).unwrap();
        let mut keys: Vec<_> = l.tiles.keys().copied().collect();
        keys.sort_unstable();
        let tiles: String = keys
            .into_iter()
            .map(|k| format!("{k:?}={:x} ", hash(|h| l.tiles[&k].raw().hash(h))))
            .collect();
        let mask = l
            .mask
            .as_ref()
            .map(|m| format!("{} {:?} {}", m.enabled, m.flags, mask_line(&m.hide)));
        out.push(format!(
            "layer {} in {:?}#{} folder {} {:?}\n  tiles {tiles}\n  mask {mask:?}\n  lines {:?}\n  text {:?}\n  grid {:?}\n  pers {:?}\n  symm {:?}",
            l.id, at.parent, at.index, l.is_folder(), l.props, l.linework, l.text, l.grid, l.pers, l.symm
        ));
    }
    out
}

/// The document and where the history stands: what a refused call must
/// leave alone.
pub fn whole_state(ed: &Editor) -> Vec<String> {
    let mut s = snapshot(ed.document());
    s.push(format!(
        "history {} undo {:?} redo {:?} depth {} / {}",
        ed.state_id(),
        ed.undo_step(),
        ed.redo_step(),
        ed.history_commands(false, sumi_core::command::HistoryScope::Step, usize::MAX),
        ed.history_commands(true, sumi_core::command::HistoryScope::Step, usize::MAX),
    ));
    s
}

/// What must hold after every step, whatever was asked for.
pub fn check_invariants(doc: &Document) -> Result<(), String> {
    let layers = doc.walk();
    let mut ids: Vec<_> = layers.iter().map(|l| l.id).collect();
    let n = ids.len();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() != n || ids.contains(&0) {
        return Err(format!("layer ids are not unique and nonzero: {ids:?}"));
    }
    if doc.raster_count() == 0 {
        return Err("no raster layer is left".into());
    }
    if !(1..=100_000).contains(&doc.width) || !(1..=100_000).contains(&doc.height) {
        return Err(format!("canvas {}x{}", doc.width, doc.height));
    }
    let mask_ok = |m: &sumi_core::selection::Mask, what: &str| -> Result<(), String> {
        for t in m.tiles.values() {
            if let Some(v) = t.iter().find(|v| !(0.0..=1.0).contains(*v)) {
                return Err(format!("{what} holds {v}"));
            }
        }
        Ok(())
    };
    // A selection may reach past the canvas: it moves along with the selected
    // pixels, which can be moved back.
    mask_ok(doc.selection(), "selection")?;
    if let Some((x0, y0, x1, y1)) = doc.selection_bounds()
        && (x0 >= x1 || y0 >= y1)
    {
        return Err("empty selection bounds".into());
    }
    for l in &layers {
        if l.is_folder() && !l.tiles.is_empty() {
            return Err(format!("folder {} has pixels", l.id));
        }
        if let Some(m) = &l.mask {
            mask_ok(&m.hide, "mask")?;
        }
        for t in l.tiles.values() {
            // premultiplied: no channel above alpha, alpha at most one
            if t.raw()
                .iter()
                .any(|p| p[3] > 32768 || p[..3].iter().any(|c| *c > p[3]))
            {
                return Err(format!(
                    "layer {} holds a pixel that is not premultiplied",
                    l.id
                ));
            }
        }
        if !(0.0..=1.0).contains(&l.props.opacity) {
            return Err(format!("layer {} opacity {}", l.id, l.props.opacity));
        }
        if doc.location(l.id).map_err(|e| e.to_string())?.depth > 10 {
            return Err(format!("layer {} is nested too deep", l.id));
        }
    }
    for active in [
        layers
            .iter()
            .filter(|l| l.is_symmetry_ruler() && l.props.visible)
            .count(),
        layers
            .iter()
            .filter(|l| l.is_perspective_ruler() && l.props.visible)
            .count(),
        layers
            .iter()
            .filter(|l| l.grid.is_some() && l.props.visible)
            .count(),
    ] {
        if active > 1 {
            return Err("two rulers of one kind are active".into());
        }
    }
    Ok(())
}
