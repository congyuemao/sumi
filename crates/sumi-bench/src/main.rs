use std::{hint::black_box, time::Instant};
use sumi_core::{resample::Mode, selection::Combine, *};

mod files;
mod gpu;
mod guard;

#[cfg(windows)]
fn peak() -> u64 {
    #[repr(C)]
    struct Counters {
        cb: u32,
        faults: u32,
        peak: usize,
        working: usize,
        pool_peak: usize,
        pool: usize,
        non_peak: usize,
        non: usize,
        page: usize,
        page_peak: usize,
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetProcessMemoryInfo(process: isize, counters: *mut Counters, size: u32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
    }
    // SAFETY: C-compatible initialized structure, correct byte count, current-process pseudo handle.
    unsafe {
        let mut c: Counters = std::mem::zeroed();
        c.cb = std::mem::size_of::<Counters>() as u32;
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c,
            std::mem::size_of::<Counters>() as u32,
        ) == 0
        {
            panic!(
                "GetProcessMemoryInfo failed: {}",
                std::io::Error::last_os_error()
            );
        }
        c.peak as u64
    }
}
#[cfg(not(windows))]
fn peak() -> u64 {
    0
}
fn apply(e: &mut Editor, c: Command) {
    e.apply(c).unwrap();
}
fn added(e: &mut Editor, c: Command) -> LayerId {
    match e.apply(c).unwrap() {
        Outcome::LayerAdded { layer } => layer,
        _ => unreachable!(),
    }
}
fn fill(id: LayerId) -> Command {
    Command::Fill {
        layer: id,
        color: Color([70, 130, 200]),
        opacity: 0.8,
        target: Target::Pixels,
    }
}
fn rect(n: u32) -> Command {
    Command::SelectRect {
        x0: 0.,
        y0: 0.,
        x1: n as f64,
        y1: n as f64,
        combine: Combine::Replace,
    }
}
fn scene(w: u32, h: u32, n: usize, complex: bool) -> Editor {
    let mut e = Editor::new(Document::new(w, h, None).unwrap());
    e.history_limit = 0;
    let first = e.document().layers[0].id;
    let mut folders = Vec::new();
    if complex {
        for pass in [true, false] {
            folders.push(added(
                &mut e,
                Command::AddFolder {
                    name: None,
                    above: None,
                    parent: None,
                    pass_through: pass,
                },
            ));
        }
    }
    for i in 0..n {
        let id = if i == 0 {
            first
        } else {
            added(
                &mut e,
                Command::AddLayer {
                    name: None,
                    above: None,
                    parent: if complex { Some(folders[i % 2]) } else { None },
                },
            )
        };
        apply(&mut e, fill(id));
        if complex {
            apply(
                &mut e,
                Command::SetLayer {
                    layer: id,
                    name: None,
                    opacity: Some(0.7),
                    visible: None,
                    blend: Some([BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen][i % 3]),
                    clipping: Some(i % 4 == 3),
                    pass_through: None,
                    locks: None,
                    selection_source: None,
                },
            );
            if i == 0 {
                apply(
                    &mut e,
                    Command::AddMask {
                        layer: id,
                        init: MaskInit::RevealAll,
                    },
                );
                apply(
                    &mut e,
                    Command::Fill {
                        layer: id,
                        color: Color([220, 220, 220]),
                        opacity: 1.,
                        target: Target::Mask,
                    },
                );
            }
        }
    }
    // Fixture commands discard history; measurements use the normal limit.
    e.history_limit = 200;
    e
}
struct Row {
    case: String,
    params: String,
    median: f64,
    min: f64,
    rate: f64,
    unit: String,
    bytes: u64,
    samples: Vec<f64>,
}
struct Bench {
    quick: bool,
    filter: String,
    rows: Vec<Row>,
    /// How busy the machine was when the run started.
    busy: Option<f64>,
}
impl Bench {
    fn wants(&self, name: &str) -> bool {
        name.to_lowercase().contains(&self.filter)
    }
    fn run<S>(
        &mut self,
        name: &str,
        params: String,
        units: f64,
        unit: &str,
        mut setup: impl FnMut() -> S,
        mut op: impl FnMut(&mut S),
    ) {
        if !self.wants(name) {
            return;
        }
        eprintln!("running {name} {params}");
        let mut samples = Vec::new();
        for i in 0..4 {
            let mut s = setup();
            let t = Instant::now();
            op(&mut s);
            let ms = t.elapsed().as_secs_f64() * 1000.;
            black_box(&s);
            if i > 0 {
                samples.push(ms);
            }
        }
        samples.sort_by(f64::total_cmp);
        let median = samples[1];
        let min = samples[0];
        let rate = units / (median / 1000.);
        println!("| {name} | {params} | {median:.3} | {min:.3} | {rate:.2} {unit} |");
        self.rows.push(Row {
            case: name.into(),
            params,
            median,
            min,
            rate,
            unit: unit.into(),
            bytes: 0,
            samples,
        });
    }
    fn json(&self, path: &str) {
        fn q(s: &str) -> String {
            format!(
                "\"{}\"",
                s.replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n")
            )
        }
        let rows:Vec<_>=self.rows.iter().map(|r|format!("{{\"case\":{},\"parameters\":{},\"median_ms\":{},\"min_ms\":{},\"throughput\":{},\"unit\":{},\"bytes\":{},\"samples_ms\":{:?}}}",q(&r.case),q(&r.params),r.median,r.min,r.rate,q(&r.unit),r.bytes,r.samples)).collect();
        std::fs::write(
            path,
            format!(
                "{{\"quick\":{},\"warmups\":1,\"repetitions\":3,{}\"results\":[{}]}}",
                self.quick,
                self.busy
                    .map_or(String::new(), |b| format!("\"cpu_busy_percent\":{b:.1},")),
                rows.join(",")
            ),
        )
        .unwrap();
    }
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--memory-child") {
        let w = args[1].parse().unwrap();
        let h = args[2].parse().unwrap();
        let n = args[3].parse().unwrap();
        let e = scene(w, h, n, false);
        let tiles = e
            .document()
            .walk()
            .into_iter()
            .flat_map(|l| l.tiles.values().map(|t| t.pixels_id()))
            .collect::<std::collections::HashSet<_>>()
            .len();
        let per_tile = std::mem::size_of_val(sumi_core::tile::Tile::transparent().raw());
        println!("{} {}", tiles * per_tile, peak());
        black_box(e);
        return;
    }
    if args.first().map(String::as_str) == Some("--compare") {
        std::process::exit(guard::compare(&args[1..]));
    }
    let mut b = Bench {
        quick: false,
        filter: String::new(),
        rows: Vec::new(),
        busy: None,
    };
    let mut json = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--quick" => b.quick = true,
            "--filter" | "--json" => {
                let flag = &args[i];
                i += 1;
                let value = args.get(i).expect("missing option value").clone();
                if flag == "--filter" {
                    b.filter = value.to_lowercase()
                } else {
                    json = Some(value)
                }
            }
            "--help" => {
                println!("sumi-bench [--quick] [--filter <case substring>] [--json <path>]");
                println!(
                    "sumi-bench --compare <old.json[,...]> <new.json[,...]> [--limit 2] [--floor-ms 2]"
                );
                return;
            }
            x => panic!("unknown option {x}"),
        }
        i += 1;
    }
    // Other programs using the CPU make every timing unreliable.
    b.busy = guard::cpu_busy_percent();
    if let Some(busy) = b.busy
        && busy > guard::BUSY_PERCENT
    {
        eprintln!(
            "warning: the machine is {busy:.0}% busy; close other programs, the timings are unreliable"
        );
    }
    let (w, h, npoints, length, area) = if b.quick {
        (800, 600, 201, 400., 400)
    } else {
        (4000, 3000, 1001, 2000., 2000)
    };
    println!("| case | parameters | median ms | min ms | throughput |\n|---|---|---:|---:|---:|");
    files::run(&mut b);
    // Normalize polyline arc length to exactly 2000 px (quick: 400 px).
    let mut points: Vec<_> = (0..npoints)
        .map(|i| {
            let t = i as f32 / (npoints - 1) as f32;
            StrokePoint {
                x: t,
                y: 0.04 * (t * std::f32::consts::TAU * 3.).sin(),
                pressure: 0.2 + 0.8 * (t * std::f32::consts::PI * 5.).sin().abs(),
                tip_angle: None,
            }
        })
        .collect();
    let arc: f32 = points
        .windows(2)
        .map(|p| ((p[1].x - p[0].x).powi(2) + (p[1].y - p[0].y).powi(2)).sqrt())
        .sum();
    for p in &mut points {
        p.x = 100. + p.x * length / arc;
        p.y = h as f32 / 2. + p.y * length / arc;
    }
    for tool in ToolKind::ALL {
        for size in [5., 30., 150.] {
            let brush = BrushParams {
                size,
                color: Color([210, 80, 50]),
                ..tool.preset()
            };
            let params = format!("{w}x{h}, {size}px, {length}px arc, {npoints} points");
            let name = format!("stroke.replay.{tool:?}");
            b.run(
                &name,
                params.clone(),
                npoints as f64,
                "points/s",
                || {
                    let e = scene(w, h, 1, false);
                    let id = e.document().layers[0].id;
                    let c = Command::Stroke {
                        layer: id,
                        brush: brush.clone(),
                        points: points.clone(),
                        symmetry: None,
                        target: Target::Pixels,
                    };
                    (e, c)
                },
                |s| {
                    apply(&mut s.0, s.1.clone());
                },
            );
            // What lifting the pen costs in the window: the stroke was drawn
            // live, so committing finishes and installs the builder's tiles
            // (until 2026-12 it replayed the stroke: `stroke.replay`).
            let name = format!("stroke.lift.{tool:?}");
            b.run(
                &name,
                params.clone(),
                npoints as f64,
                "points/s",
                || {
                    let e = scene(w, h, 1, false);
                    let start = e.stroke_start();
                    let mut builder =
                        StrokeBuilder::for_document(brush.clone(), e.document()).unwrap();
                    for &p in &points {
                        builder.push(&e.document().layers[0], p).unwrap();
                    }
                    let c = Command::Stroke {
                        layer: e.document().layers[0].id,
                        brush: brush.clone(),
                        points: points.clone(),
                        symmetry: None,
                        target: Target::Pixels,
                    };
                    (e, Some((c, start, builder)))
                },
                |s| {
                    let (c, start, builder) = s.1.take().unwrap();
                    let prepared = s.0.prepare_live_stroke(&c, start, builder).unwrap();
                    s.0.apply_prepared(c, prepared).unwrap();
                },
            );
            let push = |(editor, builder): &mut (Editor, StrokeBuilder)| {
                for &p in &points {
                    builder.push(&editor.document().layers[0], p).unwrap();
                }
                black_box(builder.tiles());
            };
            b.run(
                &format!("stroke.push.{tool:?}"),
                params.clone(),
                npoints as f64,
                "points/s",
                || {
                    let e = scene(w, h, 1, false);
                    let builder = StrokeBuilder::for_document(brush.clone(), e.document()).unwrap();
                    (e, builder)
                },
                push,
            );
            // Cross both a fractional selection edge and full tiles.
            // As in stroke.push, only point ingestion is timed.
            if tool == ToolKind::Pencil && (size == 5.0 || size == 150.0) {
                b.run(
                    "stroke.selected.Pencil",
                    params.clone(),
                    npoints as f64,
                    "points/s",
                    || {
                        let mut e = scene(w, h, 1, false);
                        apply(
                            &mut e,
                            Command::SelectRect {
                                x0: f64::from(w) * 0.12 + 0.25,
                                y0: 0.,
                                x1: f64::from(w) * 0.35 + 0.75,
                                y1: f64::from(h),
                                combine: Combine::Replace,
                            },
                        );
                        let builder =
                            StrokeBuilder::for_document(brush.clone(), e.document()).unwrap();
                        (e, builder)
                    },
                    push,
                );
            }
            // Blurring a uniform fill can skip the entire convolution.
            // Exercise the same path over existing pigment and soft edges.
            if size == 150.0
                && matches!(
                    tool,
                    ToolKind::Blur | ToolKind::Smudge | ToolKind::Watercolor
                )
            {
                b.run(
                    &format!("stroke.overpaint.{tool:?}"),
                    params,
                    npoints as f64,
                    "points/s",
                    || {
                        let mut e = scene(w, h, 1, false);
                        let layer = e.document().layers[0].id;
                        e.history_limit = 0;
                        apply(
                            &mut e,
                            Command::Stroke {
                                layer,
                                brush: BrushParams {
                                    size: 80.,
                                    color: Color([245, 160, 40]),
                                    ..ToolKind::Airbrush.preset()
                                },
                                points: points.clone(),
                                symmetry: None,
                                target: Target::Pixels,
                            },
                        );
                        e.history_limit = 200;
                        let builder =
                            StrokeBuilder::for_document(brush.clone(), e.document()).unwrap();
                        (e, builder)
                    },
                    push,
                );
            }
        }
    }
    // bristle tufts on the mixing brush (the slow case an agent hit): a
    // generated 63×63 bristle picture, so no SAI assets are needed
    if b.wants("stroke.bristle.Brush") {
        let dir = std::env::temp_dir().join(format!("sumi-bench-assets-{}", std::process::id()));
        let tufts = dir.join("brushfom").join("bristle");
        std::fs::create_dir_all(&tufts).unwrap();
        std::fs::write(tufts.join("bench.bmp"), bristle_bmp(40)).unwrap();
        sumi_core::texture::set_roots(vec![dir.clone()]);
        for size in [40., 280.] {
            let brush = BrushParams {
                size,
                color: Color([210, 80, 50]),
                shape: Some(sumi_core::brush::BrushShape {
                    kind: sumi_core::brush::ShapeKind::Bristle,
                    name: "bench".into(),
                    strength: 1.0,
                    scale: 100,
                    bristle: Default::default(),
                }),
                ..ToolKind::Brush.preset()
            };
            let params = format!("{w}x{h}, {size}px, 40 tufts, {length}px arc, {npoints} points");
            b.run(
                "stroke.bristle.Brush",
                params,
                npoints as f64,
                "points/s",
                || {
                    let e = scene(w, h, 1, false);
                    let id = e.document().layers[0].id;
                    let c = Command::Stroke {
                        layer: id,
                        brush: brush.clone(),
                        points: points.clone(),
                        symmetry: None,
                        target: Target::Pixels,
                    };
                    (e, c)
                },
                |s| {
                    apply(&mut s.0, s.1.clone());
                },
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    gpu::run(&mut b);
    // a real document (SUMI_BENCH_DOC=<.sai2>): the whole canvas, as a
    // full redraw of the view at 100 % or less draws it
    if b.wants("composite.document")
        && let Some(path) = std::env::var_os("SUMI_BENCH_DOC")
    {
        let doc = sumi_format::load(std::path::Path::new(&path)).unwrap().doc;
        // SUMI_BENCH_TREE: print the layer tree (what each layer costs)
        if std::env::var_os("SUMI_BENCH_TREE").is_some() {
            fn walk(layers: &[Layer], depth: usize) {
                for l in layers.iter().rev() {
                    let p = &l.props;
                    println!(
                        "{:indent$}{} vis={} op={:.2} {:?} clip={} pass={} mask={} paper={} fringe={} bin={} tiles={} lines={} text={}",
                        "",
                        p.name,
                        p.visible,
                        p.opacity,
                        p.blend,
                        p.clipping,
                        p.pass_through,
                        l.mask.is_some(),
                        p.paper.is_some(),
                        p.fringe.is_some(),
                        p.binary.is_some(),
                        l.tiles.len(),
                        l.linework.is_some(),
                        l.text.is_some(),
                        indent = depth * 2
                    );
                    if let Some(c) = &l.children {
                        walk(c, depth + 1);
                    }
                }
            }
            walk(&doc.layers, 0);
        }
        // SUMI_BENCH_ABLATE: the composite's time with one kind of work
        // taken out at a time (what each costs)
        if std::env::var_os("SUMI_BENCH_ABLATE").is_some() {
            fn strip(layers: &mut [Layer], f: &dyn Fn(&mut Layer)) {
                for l in layers {
                    f(l);
                    if let Some(c) = &mut l.children {
                        strip(c, f);
                    }
                }
            }
            fn flatten(layers: Vec<Layer>) -> Vec<Layer> {
                let mut out = Vec::new();
                for mut l in layers {
                    if let Some(c) = l.children.take() {
                        out.extend(flatten(c));
                    } else {
                        out.push(l);
                    }
                }
                out
            }
            let time = |d: &Document| {
                let mut best = f64::MAX;
                for _ in 0..7 {
                    let t = Instant::now();
                    black_box(d.render_rgba8());
                    best = best.min(t.elapsed().as_secs_f64() * 1000.0);
                }
                best
            };
            println!("topology {:?}", sumi_core::parallelism::topology());
            println!("ablate all: {:.1} ms", time(&doc));
            // single thread, per tile: the composite and the RGBA8 output
            {
                let keys: Vec<(i32, i32)> = (0..doc.height.div_ceil(256) as i32)
                    .flat_map(|y| (0..doc.width.div_ceil(256) as i32).map(move |x| (x, y)))
                    .collect();
                let mut buf = vec![[0f32; 4]; 65536];
                let mut comp = Vec::new();
                for &k in &keys {
                    let mut best = f64::MAX;
                    for _ in 0..3 {
                        let t = Instant::now();
                        doc.composite_tile(k, None, &mut buf);
                        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
                    }
                    comp.push((best, k));
                }
                let t = Instant::now();
                for _ in 0..keys.len() {
                    for p in &buf {
                        black_box(document::unpremultiply_u8(*p));
                    }
                }
                let rgba = t.elapsed().as_secs_f64() * 1000.0;
                let mut best = f64::MAX;
                for _ in 0..5 {
                    let t = Instant::now();
                    black_box(doc.render_tiles_rgba8(&keys, None));
                    best = best.min(t.elapsed().as_secs_f64() * 1000.0);
                }
                for mode in [
                    sumi_core::parallelism::CpuAssignment::System,
                    sumi_core::parallelism::CpuAssignment::Responsive,
                ] {
                    sumi_core::parallelism::configure(mode, 0);
                    let mut b2 = f64::MAX;
                    for _ in 0..5 {
                        let t = Instant::now();
                        black_box(doc.render_tiles_rgba8(&keys, None));
                        b2 = b2.min(t.elapsed().as_secs_f64() * 1000.0);
                    }
                    println!("ablate {mode:?}: {b2:.1} ms");
                }
                for n in [1, 2, 3, 6] {
                    sumi_core::parallelism::configure(
                        sumi_core::parallelism::CpuAssignment::System,
                        n,
                    );
                    let mut b2 = f64::MAX;
                    for _ in 0..5 {
                        let t = Instant::now();
                        black_box(doc.render_tiles_rgba8(&keys, None));
                        b2 = b2.min(t.elapsed().as_secs_f64() * 1000.0);
                    }
                    println!("ablate {n} workers: {b2:.1} ms");
                }
                sumi_core::parallelism::configure(Default::default(), 0);
                println!(
                    "ablate all {} tiles at once on {} workers: {best:.1} ms",
                    keys.len(),
                    sumi_core::parallelism::workers()
                );
                let total: f64 = comp.iter().map(|c| c.0).sum();
                comp.sort_by(|a, b| b.0.total_cmp(&a.0));
                println!(
                    "ablate single-thread composite {:.1} ms over {} tiles, rgba8 {:.1} ms; slowest {:?}",
                    total,
                    keys.len(),
                    rgba,
                    &comp[..5]
                );
            }
            type Strip<'a> = (&'a str, &'a dyn Fn(&mut Layer));
            let cases: [Strip; 5] = [
                ("paper", &|l: &mut Layer| l.props.paper = None),
                ("fringe", &|l: &mut Layer| l.props.fringe = None),
                ("mask", &|l: &mut Layer| l.mask = None),
                ("clipping", &|l: &mut Layer| l.props.clipping = false),
                ("blend", &|l: &mut Layer| l.props.blend = BlendMode::Normal),
            ];
            for (name, f) in cases {
                let mut d = doc.clone();
                strip(&mut d.layers, f);
                println!("ablate no {name}: {:.1} ms", time(&d));
            }
            let mut d = doc.clone();
            d.layers = flatten(std::mem::take(&mut d.layers));
            println!("ablate no folders: {:.1} ms", time(&d));
            let mut d = doc.clone();
            d.layers = flatten(std::mem::take(&mut d.layers));
            strip(&mut d.layers, &|l: &mut Layer| {
                l.props.paper = None;
                l.props.fringe = None;
                l.mask = None;
                l.props.clipping = false;
            });
            println!("ablate plain: {:.1} ms", time(&d));
            let mut flat = d.clone();
            flat.layers
                .retain(|l| l.linework.is_none() && l.text.is_none());
            println!("ablate plain, no pen/text layers: {:.1} ms", time(&flat));
            let mut pens = d.clone();
            pens.layers
                .retain(|l| l.linework.is_some() || l.text.is_some());
            println!("ablate only pen/text layers: {:.1} ms", time(&pens));
            let mut one = d.clone();
            one.layers.truncate(1);
            println!("ablate one layer: {:.1} ms", time(&one));
            let mut d = doc.clone();
            d.layers.clear();
            println!("ablate empty: {:.1} ms", time(&d));
        }
        // SUMI_BENCH_DUMP=<file>: the composite's bytes, to compare before
        // and after a compositor change
        if let Some(out) = std::env::var_os("SUMI_BENCH_DUMP") {
            std::fs::write(out, doc.render_rgba8()).unwrap();
        }
        let params = format!(
            "{}x{}, {} layers ({})",
            doc.width,
            doc.height,
            doc.layers.len(),
            std::path::Path::new(&path).display()
        );
        let px = f64::from(doc.width) * f64::from(doc.height);
        b.run(
            "composite.document",
            params,
            px,
            "pixels/s",
            || (),
            |_| {
                black_box(doc.render_rgba8());
            },
        );
    }
    // plain layers only (no folders, clipping or masks): the blend itself
    if b.wants("composite.plain_tile") {
        let e = scene(w, h, 50, false);
        let d = e.document();
        b.run(
            "composite.plain_tile",
            format!("{w}x{h}, 50 Normal raster layers"),
            65536.,
            "pixels/s",
            || vec![[0.; 4]; 65536],
            |buf| d.composite_tile((0, 0), None, buf),
        );
    }
    for n in [1, 10, 50] {
        if ![
            "composite.tile",
            "composite.full_rgba8",
            "composite.tile_rgba8",
        ]
        .iter()
        .any(|c| b.wants(c))
        {
            break;
        }
        let e = scene(w, h, n, true);
        let d = e.document();
        let params = format!("{w}x{h}, {n} raster layers, 2 folders, mask");
        b.run(
            "composite.tile",
            params.clone(),
            65536.,
            "pixels/s",
            || vec![[0.; 4]; 65536],
            |buf| d.composite_tile((0, 0), None, buf),
        );
        b.run(
            "composite.tile_rgba8",
            params.clone(),
            65536.,
            "pixels/s",
            || (),
            |_| {
                black_box(d.render_tile_rgba8((0, 0), None));
            },
        );
        b.run(
            "composite.full_rgba8",
            params,
            (w * h) as f64,
            "pixels/s",
            || (),
            |_| {
                black_box(d.render_rgba8());
            },
        );
    }
    // a stroke being drawn on a layer in the middle of the stack: one
    // screen refresh of 4 tiles, without and with the kept composites of
    // the layers below and above
    for (n, complex) in [(10, true), (50, true), (50, false)] {
        if ![
            "composite.stroke_frame.full",
            "composite.stroke_frame.cached",
            "composite.preview_frame.full",
            "composite.preview_frame.first",
            "composite.preview_frame.cached",
        ]
        .iter()
        .any(|name| b.wants(name))
        {
            break;
        }
        let e = scene(w, h, n, complex);
        let d = e.document();
        // a raster layer in the middle of the whole tree
        let rasters: Vec<LayerId> = d
            .walk()
            .into_iter()
            .filter(|l| l.is_raster())
            .map(|l| l.id)
            .collect();
        let Some(&layer) = rasters.get(rasters.len() / 2) else {
            continue;
        };
        let mut builder = StrokeBuilder::for_document(BrushParams::default(), d).unwrap();
        let l = d.layer(layer).unwrap();
        for i in 0..20 {
            builder
                .push(
                    l,
                    StrokePoint {
                        x: 40.0 + i as f32 * 20.0,
                        y: 40.0 + i as f32 * 15.0,
                        pressure: 1.0,
                        tip_angle: None,
                    },
                )
                .unwrap();
        }
        let preview = builder.preview(layer);
        let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
        let params = if complex {
            format!("{w}x{h}, {n} raster layers, 4 tiles")
        } else {
            format!("{w}x{h}, {n} plain Normal layers, 4 tiles")
        };
        b.run(
            "composite.stroke_frame.full",
            params.clone(),
            4.0 * 65536.,
            "pixels/s",
            || (),
            |_| {
                black_box(d.render_tiles_premul8(&keys, Some(&preview), None));
            },
        );
        let cache = d.stroke_cache(layer).unwrap();
        black_box(d.render_tiles_premul8(&keys, Some(&preview), Some(&cache)));
        b.run(
            "composite.stroke_frame.cached",
            params,
            4.0 * 65536.,
            "pixels/s",
            || (),
            |_| {
                black_box(d.render_tiles_premul8(&keys, Some(&preview), Some(&cache)));
            },
        );
        // a preview on the whole layer (moving its pixels, a filter): every
        // tile again, through the cache the first refresh filled
        if complex
            && n == 50
            && [
                "composite.preview_frame.full",
                "composite.preview_frame.first",
                "composite.preview_frame.cached",
            ]
            .iter()
            .any(|name| b.wants(name))
        {
            let (nx, ny) = d.tile_grid();
            let all: Vec<_> = (0..ny).flat_map(|y| (0..nx).map(move |x| (x, y))).collect();
            let label = format!("{w}x{h}, {n} raster layers, all {} tiles", all.len());
            b.run(
                "composite.preview_frame.full",
                label.clone(),
                (w * h) as f64,
                "pixels/s",
                || (),
                |_| {
                    black_box(d.render_tiles_premul8(&all, Some(&preview), None));
                },
            );
            // the first refresh, which fills the cache
            b.run(
                "composite.preview_frame.first",
                label.clone(),
                (w * h) as f64,
                "pixels/s",
                || d.stroke_cache(layer).unwrap(),
                |cache| {
                    black_box(d.render_tiles_premul8(&all, Some(&preview), Some(cache)));
                },
            );
            let cache = d.stroke_cache(layer).unwrap();
            black_box(d.render_tiles_premul8(&all, Some(&preview), Some(&cache)));
            b.run(
                "composite.preview_frame.cached",
                label,
                (w * h) as f64,
                "pixels/s",
                || (),
                |_| {
                    black_box(d.render_tiles_premul8(&all, Some(&preview), Some(&cache)));
                },
            );
        }
    }
    // pen layers: a layer with many lines; adding one, erasing across
    // lines, drawing the whole layer (opening a file)
    {
        let lines = if b.quick { 300 } else { 1000 };
        let pen_layer = |lines: usize| {
            let mut e = Editor::new(Document::new(w, h, Some(Color::WHITE)).unwrap());
            e.history_limit = 0;
            let layer = added(
                &mut e,
                Command::AddPenLayer {
                    name: None,
                    above: None,
                    parent: None,
                },
            );
            for i in 0..lines {
                let t = i as f64;
                let (x, y) = ((t * 37.0) % f64::from(w), (t * 53.0) % f64::from(h));
                apply(
                    &mut e,
                    Command::PenPath {
                        symmetry: None,
                        layer,
                        nodes: vec![
                            linework::PenNode::at(x, y),
                            linework::PenNode::at(x + 60.0, y + 25.0),
                            linework::PenNode::at(x + 120.0, y - 10.0),
                        ],
                        closed: false,
                        style: linework::PenStyle::default(),
                        curve: linework::PenCurve::Normal,
                    },
                );
            }
            e.history_limit = 200;
            (e, layer)
        };
        let params = format!("{w}x{h}, {lines} lines");
        if ["pen.add_line", "pen.erase", "pen.render_all"]
            .iter()
            .any(|name| b.wants(name))
        {
            b.run(
                "pen.add_line",
                params.clone(),
                1.0,
                "lines/s",
                || pen_layer(lines),
                |(e, layer)| {
                    apply(
                        e,
                        Command::PenPath {
                            symmetry: None,
                            layer: *layer,
                            nodes: vec![
                                linework::PenNode::at(100.0, 100.0),
                                linework::PenNode::at(300.0, 200.0),
                            ],
                            closed: false,
                            style: linework::PenStyle::default(),
                            curve: linework::PenCurve::Normal,
                        },
                    )
                },
            );
            b.run(
                "pen.erase",
                params.clone(),
                1.0,
                "erases/s",
                || pen_layer(lines),
                |(e, layer)| {
                    apply(
                        e,
                        Command::ErasePenLines {
                            layer: *layer,
                            points: vec![[200.0, 150.0], [260.0, 190.0]],
                            radius: 8.0,
                            extent: linework::EraseExtent::Touched,
                        },
                    )
                },
            );
            let (e, layer) = pen_layer(lines);
            let w2 = e.document().layer(layer).unwrap().linework.clone().unwrap();
            b.run(
                "pen.render_all",
                params,
                lines as f64,
                "lines/s",
                || (),
                |_| {
                    black_box(w2.render((w, h), None, None));
                },
            );
        }
    }
    for n in [1, 10, 30] {
        if !b.wants("memory") {
            break;
        }
        let mut values = Vec::new();
        let mut times = Vec::new();
        let mut stored = 0;
        for _ in 0..3 {
            let t = Instant::now();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--memory-child",
                    &w.to_string(),
                    &h.to_string(),
                    &n.to_string(),
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "memory child failed");
            times.push(t.elapsed().as_secs_f64() * 1000.);
            let text = String::from_utf8(out.stdout).unwrap();
            let v: Vec<u64> = text
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect();
            stored = v[0];
            values.push(v[1]);
        }
        values.sort();
        times.sort_by(f64::total_cmp);
        let params = format!(
            "{w}x{h}, {n} layers, stored={stored} bytes, peak={} bytes",
            values[1]
        );
        println!(
            "| memory | {params} | {:.3} | {:.3} | peak {} bytes |",
            times[1], times[0], values[1]
        );
        b.rows.push(Row {
            case: "memory".into(),
            params,
            median: times[1],
            min: times[0],
            rate: values[1] as f64,
            unit: "peak_working_set_bytes".into(),
            bytes: stored,
            samples: times,
        });
    }
    for kind in ["stroke", "fill"] {
        let command = |layer| {
            if kind == "fill" {
                fill(layer)
            } else {
                Command::Stroke {
                    layer,
                    brush: BrushParams {
                        size: 150.,
                        ..ToolKind::Watercolor.preset()
                    },
                    points: points.clone(),
                    target: Target::Pixels,
                    symmetry: None,
                }
            }
        };
        for phase in ["apply", "undo", "redo", "cycle"] {
            b.run(
                &format!("undo.{kind}.{phase}"),
                format!("{w}x{h}"),
                1.,
                "ops/s",
                || {
                    let mut e = scene(w, h, 1, false);
                    let cmd = command(e.document().layers[0].id);
                    if phase == "undo" || phase == "redo" {
                        apply(&mut e, cmd.clone());
                    }
                    if phase == "redo" {
                        e.undo().unwrap();
                    }
                    (e, cmd)
                },
                |s| match phase {
                    "apply" => apply(&mut s.0, s.1.clone()),
                    "undo" => {
                        s.0.undo().unwrap();
                    }
                    "redo" => {
                        s.0.redo().unwrap();
                    }
                    _ => {
                        apply(&mut s.0, s.1.clone());
                        s.0.undo().unwrap();
                        s.0.redo().unwrap();
                    }
                },
            );
        }
    }
    b.run(
        "selection.select_rect",
        format!("{area}x{area}"),
        (area * area) as f64,
        "pixels/s",
        || scene(w, h, 1, false),
        |e| apply(e, rect(area)),
    );
    type Shift = fn(&selection::Tiles, &selection::Mask, i32, i32) -> transform::Moved;
    for (name, shift) in [
        (
            "selection.shift_pixels.reference",
            transform::shift_slow as Shift,
        ),
        ("selection.shift_pixels", transform::shift_pixels),
    ] {
        b.run(
            name,
            "1600x1400, left 800x1400 selected, offset (37,-21)".into(),
            1600.0 * 1400.0,
            "layer pixels/s",
            || {
                let editor = scene(1600, 1400, 1, false);
                let mask = selection::rect(0.0, 0.0, 800.0, 1400.0);
                (editor, mask, None)
            },
            |(editor, mask, moved)| {
                *moved = Some(shift(&editor.document().layers[0].tiles, mask, 37, -21));
            },
        );
    }
    type Transform = fn(&selection::Tiles, &selection::Mask, [f64; 6], Mode) -> transform::Moved;
    let rotation = transform::scale_rotate_matrix((1., 1.), 10., (0., 0.), (800., 700.));
    for (name, transform) in [
        (
            "selection.transform_pixels.reference",
            transform::transform_pixels_reference as Transform,
        ),
        (
            "selection.transform_pixels.optimized",
            transform::transform_pixels,
        ),
    ] {
        b.run(
            name,
            "1600x1400, whole layer, rotate=10 bilinear".into(),
            1600.0 * 1400.0,
            "source pixels/s",
            || (scene(1600, 1400, 1, false), selection::Mask::new(), None),
            |(editor, mask, moved)| {
                *moved = Some(transform(
                    &editor.document().layers[0].tiles,
                    mask,
                    rotation,
                    Mode::Bilinear,
                ));
            },
        );
    }
    // Cutting a small selection from a painted layer also visits the
    // stationary part. Time that setup separately from a cached drag frame.
    b.run(
        "selection.transform_prepare",
        format!("{w}x{h}, 256x256 selection"),
        (w * h) as f64,
        "layer pixels/s",
        || {
            let e = scene(w, h, 1, false);
            let sel = selection::rect(80., 160., 336., 416.);
            (e, sel, None)
        },
        |(editor, sel, prepared)| {
            *prepared = Some(transform::drag::DragSource::new(
                &editor.document().layers[0].tiles,
                sel,
                sel.bounds().unwrap(),
            ));
        },
    );
    // one frame of the transform drag preview (SAI's way: the view's pyramid
    // level, inside the canvas), with the source pyramid already built
    for level in [0u32, 1, 2] {
        b.run(
            &format!("selection.transform_drag.level{level}"),
            "1600x1400, whole layer, rotate=10 bilinear, source cached".into(),
            1600.0 * 1400.0,
            "source pixels/s",
            || {
                use transform::drag::{DragSource, DragTarget, source_bounds};
                let editor = scene(1600, 1400, 1, false);
                let tiles = editor.document().layers[0].tiles.clone();
                let sel = selection::Mask::new();
                let target = DragTarget::Warp(transform::Warp::Affine(rotation));
                let bounds = source_bounds(&tiles, &sel, target).unwrap();
                let mut src = DragSource::new(&tiles, &sel, bounds);
                src.render(target, level, Mode::Bilinear, (1600, 1400));
                (src, None)
            },
            |(src, frame)| {
                let target = transform::drag::DragTarget::Warp(transform::Warp::Affine(rotation));
                *frame = Some(src.render(target, level, Mode::Bilinear, (1600, 1400)));
            },
        );
    }
    b.run(
        "selection.transform_layer",
        format!("{area}x{area}, scale=1.3 rotate=17 bicubic"),
        (area * area) as f64,
        "source pixels/s",
        || {
            let mut e = Editor::new(Document::new(w, h, None).unwrap());
            apply(&mut e, rect(area));
            let layer = e.document().layers[0].id;
            apply(&mut e, fill(layer));
            e
        },
        |e| {
            let layer = e.document().layers[0].id;
            apply(
                e,
                Command::TransformLayer {
                    layer,
                    matrix: None,
                    scale_x: Some(1.3),
                    scale_y: Some(1.3),
                    rotate_degrees: Some(17.),
                    translate_x: None,
                    translate_y: None,
                    center: None,
                    nodes: Vec::new(),
                    keep_line_width: false,
                    mode: Mode::Bicubic,
                },
            )
        },
    );
    b.run(
        "selection.magic_wand",
        format!("{w}x{h}, uniform, flattened, tolerance=0"),
        (w * h) as f64,
        "pixels/s",
        || scene(w, h, 1, false),
        |e| {
            apply(
                e,
                Command::SelectWand {
                    x: 1.,
                    y: 1.,
                    source: SampleSource::Flattened,
                    mode: Default::default(),
                    tolerance: 0,
                    gap: 0,
                    expand: 0,
                    omissions: false,
                    antialias: false,
                    ignore_selected: false,
                    combine: Combine::Replace,
                },
            )
        },
    );
    // Outline work is paid when the selection changes. A pair of small
    // islands has the same bounding box as the solid square.
    for sparse in [false, true] {
        let side = f64::from(area);
        b.run(
            "selection.outline",
            format!("{area}x{area}, sparse={sparse}"),
            (area * area) as f64,
            "bounding pixels/s",
            || {
                if sparse {
                    let mut mask = selection::rect(0., 0., 64., 64.);
                    mask.combine(
                        &selection::rect(side - 64., side - 64., side, side),
                        Combine::Add,
                    );
                    mask
                } else {
                    selection::rect(0., 0., side, side)
                }
            },
            |mask| {
                black_box(mask.outline());
            },
        );
    }
    // Gap closing, unlike the plain flattened wand, must also grow an
    // outline and find the connected region on its far side.
    b.run(
        "selection.wand_gap",
        format!("{area}x{area}, layer, gap=2, expand=1"),
        (area * area) as f64,
        "pixels/s",
        || {
            let mut e = Editor::new(Document::new(area, area, None).unwrap());
            let layer = e.document().layers[0].id;
            e.history_limit = 0;
            apply(&mut e, rect(area / 2));
            apply(&mut e, fill(layer));
            e.history_limit = 200;
            (e, layer)
        },
        |(e, layer)| {
            apply(
                e,
                Command::SelectWand {
                    x: f64::from(area - 1),
                    y: f64::from(area - 1),
                    source: SampleSource::Layer(*layer),
                    mode: Default::default(),
                    tolerance: 0,
                    gap: 2,
                    expand: 1,
                    omissions: false,
                    antialias: false,
                    ignore_selected: false,
                    combine: Combine::Replace,
                },
            );
        },
    );
    b.run(
        "selection.grow",
        format!("{area}x{area}, 20px"),
        (area * area) as f64,
        "source pixels/s",
        || {
            let mut e = scene(w, h, 1, false);
            apply(&mut e, rect(area));
            e
        },
        |e| {
            apply(
                e,
                Command::GrowSelection {
                    pixels: 20,
                    grow: true,
                },
            )
        },
    );
    b.run(
        "canvas.resample",
        format!("{w}x{h} -> {}x{}, bicubic, 1 layer", w * 3 / 2, h * 3 / 2),
        (w * h * 9 / 4) as f64,
        "output pixels/s",
        || scene(w, h, 1, false),
        |e| {
            apply(
                e,
                Command::ResampleCanvas {
                    width: w * 3 / 2,
                    height: h * 3 / 2,
                    mode: Mode::Bicubic,
                },
            )
        },
    );
    b.run(
        "canvas.rotate90",
        format!("{w}x{h}, 1 layer"),
        (w * h) as f64,
        "pixels/s",
        || scene(w, h, 1, false),
        |e| apply(e, Command::RotateCanvas90 { clockwise: true }),
    );
    if ["files.save_bytes", "files.load_bytes", "files.png_export"]
        .iter()
        .any(|name| b.wants(name))
    {
        let e = scene(w, h, 10, true);
        let d = e.document();
        let params = format!("{w}x{h}, 10 layers, mixed tree");
        b.run(
            "files.save_bytes",
            params.clone(),
            (w * h * 10) as f64,
            "layer pixels/s",
            || (),
            |_| {
                black_box(sumi_format::save_bytes(d).unwrap());
            },
        );
        if b.wants("files.load_bytes") {
            let bytes = sumi_format::save_bytes(d).unwrap();
            b.run(
                "files.load_bytes",
                format!("{params}, {} encoded bytes", bytes.len()),
                bytes.len() as f64,
                "bytes/s",
                || (),
                |_| {
                    black_box(sumi_format::load_bytes(&bytes).unwrap());
                },
            );
        }
        b.run(
            "files.png_export",
            params,
            (w * h) as f64,
            "pixels/s",
            || (),
            |_| {
                black_box(sumi_core::io::encode_png(&d.render_rgba8(), w, h).unwrap());
            },
        );
    }
    if let Some(path) = json {
        b.json(&path);
    }
}

/// A 63×63 24-bit BMP with `n` black tuft pixels in a slightly wavy row on
/// white, like SAI's flat bristle pictures.
fn bristle_bmp(n: usize) -> Vec<u8> {
    let row = (63 * 3usize).div_ceil(4) * 4;
    let size = 54 + row * 63;
    let mut d = Vec::with_capacity(size);
    d.extend_from_slice(b"BM");
    d.extend_from_slice(&(size as u32).to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&54u32.to_le_bytes());
    d.extend_from_slice(&40u32.to_le_bytes());
    d.extend_from_slice(&63i32.to_le_bytes());
    d.extend_from_slice(&63i32.to_le_bytes());
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&24u16.to_le_bytes());
    d.extend_from_slice(&[0u8; 24]);
    let mut px = vec![255u8; row * 63];
    for i in 0..n {
        let x = 1 + i * 61 / n.max(1);
        let y = 31 + (i % 3) - 1;
        let o = y * row + x * 3;
        px[o..o + 3].copy_from_slice(&[0, 0, 0]);
    }
    d.extend_from_slice(&px);
    d
}
