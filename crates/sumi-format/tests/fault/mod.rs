//! A small deterministic fault-injection harness for the file readers and
//! writers.
//!
//! How it is used: a test takes a *valid* file, asks [`Rng`]-driven
//! [`damage`] for a broken copy, and hands that copy to a reader through
//! [`sweep`]. A reader may return an error or a sane document; it must not
//! panic, hang or allocate far more than its limits. [`exercise`] then checks
//! what "sane" means: a document that was read successfully must also survive
//! being composited, edited, undone and saved.
//!
//! Everything derives from one `u64` seed per case, so a failure prints the
//! seed and can be repeated alone:
//!
//! ```text
//! SUMI_FAULT_SEED=0x1234 cargo test --offline -p sumi-format --test fault_readers sai2
//! SUMI_FAULT_CASES=200000 cargo test ... -- --ignored     # a longer sweep
//! ```
//!
//! The file is also included by unit tests inside the crate (`#[path]`),
//! where the encrypted containers have their encoders. It therefore only
//! uses the public API and must not assume a particular test binary.
#![allow(dead_code)] // every test binary uses a different part of it

pub mod docs;
pub mod meter;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// SplitMix64: tiny, no dependency, and every seed (also 0) is usable.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `0..n`; 0 when `n` is 0.
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// Values that length, count, offset and coordinate checks tend to get wrong.
pub const EDGES: [u32; 16] = [
    0,
    1,
    2,
    3,
    0x7f,
    0xff,
    0x7fff,
    0x8000,
    0xffff,
    0x1_0000,
    100_000,
    0x7fff_fffe,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_fffe,
    0xffff_ffff,
];

/// What is known about a format's layout. Fields are where structured damage
/// is aimed; blind damage ignores them.
#[derive(Clone, Default)]
pub struct Layout {
    /// Offsets of numbers and tags worth overwriting.
    pub fields: Vec<usize>,
    pub big_endian: bool,
}

fn put(bytes: &mut [u8], at: usize, width: usize, value: u32, big: bool) {
    let all = value.to_le_bytes();
    for (i, b) in all[..width].iter().enumerate() {
        let i = if big { width - 1 - i } else { i };
        if let Some(slot) = bytes.get_mut(at + i) {
            *slot = *b;
        }
    }
}

/// One to three random faults. Returns what was done, for the failure report.
pub fn damage(rng: &mut Rng, valid: &[u8], layout: &Layout) -> (String, Vec<u8>) {
    let mut bytes = valid.to_vec();
    let mut done = Vec::new();
    for _ in 0..1 + rng.below(3) {
        let n = bytes.len();
        // Structured faults get most of the weight: blind bit flips mostly
        // land in pixel data, which only changes colours.
        match rng.below(16) {
            0 => {
                let at = rng.below(n + 1);
                bytes.truncate(at);
                done.push(format!("cut at {at}"));
            }
            1 if !layout.fields.is_empty() => {
                let at = rng.pick(&layout.fields).min(n);
                bytes.truncate(at);
                done.push(format!("cut at field {at}"));
            }
            2 if n > 0 => {
                let (at, bit) = (rng.below(n), rng.below(8));
                bytes[at] ^= 1 << bit;
                done.push(format!("flip bit {bit} of {at}"));
            }
            3 if n > 0 => {
                let (at, value) = (rng.below(n), rng.next() as u8);
                bytes[at] = value;
                done.push(format!("byte {at} = {value:#x}"));
            }
            4 => {
                let from = rng.below(n + 1);
                let to = (from + rng.below(64)).min(n);
                bytes.drain(from..to);
                done.push(format!("remove {from}..{to}"));
            }
            5 => {
                let from = rng.below(n + 1);
                let to = (from + rng.below(64)).min(n);
                let copy = bytes[from..to].to_vec();
                bytes.splice(to..to, copy);
                done.push(format!("double {from}..{to}"));
            }
            6 => {
                let extra = rng.below(40);
                bytes.extend((0..extra).map(|_| rng.next() as u8));
                done.push(format!("{extra} bytes of trailing garbage"));
            }
            7 if n > 8 => {
                let (a, b) = (rng.below(n - 8), rng.below(n - 8));
                for i in 0..8 {
                    bytes.swap(a + i, b + i);
                }
                done.push(format!("swap 8 bytes at {a} and {b}"));
            }
            8 if layout.fields.len() > 1 => {
                // Copying one field over another makes duplicate and dangling
                // ids, aliased offsets and self references.
                let (a, b) = (rng.pick(&layout.fields), rng.pick(&layout.fields));
                if a + 4 <= n && b + 4 <= n {
                    bytes.copy_within(a..a + 4, b);
                    done.push(format!("copy field {a} over {b}"));
                }
            }
            _ => {
                let at = if layout.fields.is_empty() {
                    rng.below(n + 1)
                } else {
                    rng.pick(&layout.fields)
                };
                let width = rng.pick(&[1, 2, 4, 4, 4]);
                let value = match rng.below(6) {
                    0 => rng.below(24) as u32,
                    1 => rng.next() as u32,
                    2 => {
                        // off by a little from what was there
                        let mut old = [0; 4];
                        for (i, b) in old.iter_mut().enumerate() {
                            *b = bytes.get(at + i).copied().unwrap_or(0);
                        }
                        let old = if layout.big_endian {
                            u32::from_be_bytes(old)
                        } else {
                            u32::from_le_bytes(old)
                        };
                        old.wrapping_add(rng.pick(&[1, 2, 4, 32, u32::MAX, u32::MAX - 1]))
                    }
                    _ => rng.pick(&EDGES),
                };
                put(&mut bytes, at, width, value, layout.big_endian);
                done.push(format!("{width} bytes at {at} = {value:#x}"));
            }
        }
    }
    (done.join(", "), bytes)
}

/// Milliseconds since the start of the run at which the current case began;
/// 0 = no case running.
static CASE_STARTED: AtomicU64 = AtomicU64::new(0);

/// No single small damaged file may take this long, even in a debug build on
/// a busy machine. It is a hang detector, not a performance test.
const HANG: Duration = Duration::from_secs(60);

/// Ends the process if a case never returns; a panic cannot interrupt a loop.
fn start_watchdog(epoch: Instant) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let began = CASE_STARTED.load(Ordering::Relaxed);
                let now = epoch.elapsed().as_millis() as u64 + 1;
                if began != 0 && now.saturating_sub(began) > HANG.as_millis() as u64 {
                    eprintln!("a damaged file kept a reader busy for over {HANG:?}: giving up");
                    std::process::exit(99);
                }
            }
        });
    });
}

fn env_number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// Runs `cases` damaged inputs. `case` gets a generator seeded for that case
/// alone and returns a description of the fault before anything can fail, by
/// writing it into the string. All failures of a sweep are collected so one
/// run shows every distinct problem, then reported together.
pub fn sweep(name: &str, cases: u64, mut case: impl FnMut(&mut Rng, &mut String)) {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let epoch = *EPOCH.get_or_init(Instant::now);
    start_watchdog(epoch);
    // A different stream per test, but the same on every run and machine.
    let salt = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let only = env_number("SUMI_FAULT_SEED");
    let cases = env_number("SUMI_FAULT_CASES").unwrap_or(cases);
    let mut failures: Vec<(String, u64, String)> = Vec::new();
    let mut slowest = (Duration::ZERO, 0, String::new());
    for i in 0..if only.is_some() { 1 } else { cases } {
        let seed = only.unwrap_or_else(|| Rng(salt ^ i).next());
        let mut what = String::new();
        CASE_STARTED.store(epoch.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
        let began = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(|| case(&mut Rng(seed), &mut what)));
        let took = began.elapsed();
        CASE_STARTED.store(0, Ordering::Relaxed);
        if took > slowest.0 {
            slowest = (took, seed, what.clone());
        }
        if let Err(cause) = result {
            let text = cause
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| cause.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_else(|| "panic without a message".into());
            failures.push((text, seed, what));
            if failures.len() >= 200 {
                break;
            }
        }
    }
    println!(
        "{name}: {cases} cases, slowest {:?} (seed {:#x}: {})",
        slowest.0, slowest.1, slowest.2
    );
    if !failures.is_empty() {
        for (text, seed, what) in failures.iter().take(12) {
            eprintln!("{name}: SUMI_FAULT_SEED={seed:#x}: {what}\n    -> {text}");
        }
        panic!("{name}: {} damaged inputs broke a rule", failures.len());
    }
}

/// Everything that must hold for a document any reader returned.
///
/// The tree is checked and a small preview composited every time. `full` adds
/// everything that costs more: edits and undo, recovery, and saving in every
/// format. Sweeps ask for it for a part of their cases (chosen by the case's
/// own generator, so a repeated seed does the same) and never for canvases
/// that a damaged header blew up.
pub fn exercise(doc: &sumi_core::Document, full: bool) {
    use sumi_core::document::{MAX_DEPTH, MAX_LAYER_ID, MAX_LAYERS, MAX_SIDE};
    assert!((1..=MAX_SIDE).contains(&doc.width) && (1..=MAX_SIDE).contains(&doc.height));
    let layers = doc.walk();
    assert!(!layers.is_empty(), "a document without layers");
    assert!(layers.len() <= MAX_LAYERS, "{} layers", layers.len());
    let mut ids = std::collections::HashSet::new();
    for l in &layers {
        assert!((2..=MAX_LAYER_ID).contains(&l.id), "layer id {}", l.id);
        assert!(ids.insert(l.id), "layer id {} is used twice", l.id);
        assert!(doc.location(l.id).unwrap().depth <= MAX_DEPTH);
        assert!(
            (0.0..=1.0).contains(&l.props.opacity),
            "opacity {}",
            l.props.opacity
        );
    }
    sumi_core::io::preview_png(doc, 48).unwrap();
    if !full {
        return;
    }
    edit(doc);
    let snapshot = sumi_format::snapshot::encode(doc).expect("no recovery snapshot");
    let recovered = sumi_format::snapshot::decode(&snapshot).expect("unreadable snapshot");
    assert_eq!(recovered.walk().len(), layers.len());
    let picture = doc.render_rgba8();
    assert!(
        recovered.render_rgba8() == picture,
        "recovery changes the picture"
    );
    let saved = sumi_format::save_bytes(doc).expect("cannot be saved as .sai2");
    let back = sumi_format::load_bytes(&saved).expect("saved .sai2 does not open");
    assert_eq!(back.doc.walk().len(), layers.len(), "saving loses layers");
    // From here on the file is sumi's own, so saving again must be stable.
    let again = sumi_format::save_bytes(&back.doc).expect("cannot be saved twice");
    let third = sumi_format::load_bytes(&again).unwrap();
    assert!(
        sumi_format::save_bytes(&third.doc).unwrap() == again,
        "saving is not stable"
    );
    for big in [false, true] {
        let (bytes, _) = sumi_format::psd_bytes(doc, big).expect("cannot be exported as PSD");
        sumi_format::load_psd_bytes(&bytes).expect("exported PSD does not open");
    }
}

/// Paints on, restructures and undoes edits of a document from a reader.
/// Commands may be refused (locked layers and so on); they must not panic,
/// and undoing everything must give the same picture back.
fn edit(doc: &sumi_core::Document) {
    use sumi_core::{BrushParams, Command, Editor, StrokePoint, Target};
    let mut editor = Editor::new(doc.clone());
    let before =
        sumi_core::io::preview_region(doc, [0, 0, doc.width.min(300), doc.height.min(300)], 64)
            .unwrap()
            .0;
    let walk = doc.walk();
    let targets = [walk[0].id, walk[walk.len() / 2].id, walk[walk.len() - 1].id];
    for layer in targets {
        for command in [
            Command::Stroke {
                layer,
                brush: BrushParams::default(),
                points: [(2.0, 3.0), (20.0, 9.0)]
                    .map(|(x, y)| StrokePoint {
                        x,
                        y,
                        pressure: 1.0,
                        tip_angle: None,
                    })
                    .to_vec(),
                target: Target::Pixels,
                symmetry: None,
            },
            Command::InvertMask { layer },
            Command::DuplicateLayer { layer },
            Command::RasterizeLayer { layer },
            Command::DeleteLayer { layer },
        ] {
            let _ = editor.apply(command);
        }
    }
    while editor.undo_label().is_some() {
        editor.undo().expect("an edit cannot be undone");
    }
    let after = editor.document();
    assert_eq!(after.walk().len(), walk.len(), "undo loses layers");
    let after =
        sumi_core::io::preview_region(after, [0, 0, doc.width.min(300), doc.height.min(300)], 64)
            .unwrap()
            .0;
    assert!(before == after, "undo does not restore the picture");
}

/// A test's own directory, removed when the test ends (also by a panic).
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sumi-fault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
