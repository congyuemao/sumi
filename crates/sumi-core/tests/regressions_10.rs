use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use sumi_core::{Document, crashlog, texture};

// Each case owns only the files it creates, also when the assertion fails.
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sumi-review-{name}-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn log_report() -> crashlog::Report<'static> {
    crashlog::Report {
        program: "sumi",
        thread: "main",
        message: "fixture",
        location: "src/test.rs:1",
        backtrace: "",
    }
}

#[test]
fn panic_hook_tolerates_closed_stderr() {
    const CHILD: &str = "SUMI_TEST_CLOSED_STDERR";
    if std::env::var_os(CHILD).is_some() {
        std::panic::set_hook(Box::new(|_| {}));
        crashlog::install("sumi-test");
        assert!(std::panic::catch_unwind(|| panic!("caught panic")).is_err());
        return;
    }
    let dir = Fixture::new("closed-stderr");
    let blocker = dir.0.join("file");
    fs::write(&blocker, b"fixture").unwrap();
    for log_dir in [&dir.0, &blocker] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "panic_hook_tolerates_closed_stderr",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("SUMI_LOG_DIR", log_dir)
            .stderr(writer)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "panic hook terminated the child: {status}"
        );
    }
    assert!(crashlog::take_unreported(&dir.0).is_some());
}

#[test]
fn prune_preserves_unrelated_note() {
    let dir = Fixture::new("prune");
    let note = dir.0.join("crash-000-notes.txt");
    fs::write(&note, "user notes").unwrap();
    for second in 0..crashlog::KEEP {
        crashlog::write(
            &dir.0,
            &log_report(),
            UNIX_EPOCH + Duration::from_secs(second as u64),
        )
        .unwrap();
    }
    assert!(note.is_file(), "pruning removed the user's notes");
}

#[test]
fn latest_log_survives_same_second_pruning() {
    let dir = Fixture::new("same-second");
    for _ in 0..crashlog::KEEP + 2 {
        let latest = crashlog::write(&dir.0, &log_report(), UNIX_EPOCH).unwrap();
        assert_eq!(
            crashlog::take_unreported(&dir.0),
            Some(latest),
            "the newest report must still exist"
        );
    }
}

#[test]
fn pruning_orders_numeric_suffixes_and_protects_clock_rollback() {
    let dir = Fixture::new("clock-rollback");
    let later = UNIX_EPOCH + Duration::from_secs(3600);
    let extra = 5;
    let reports: Vec<_> = (0..crashlog::KEEP + extra)
        .map(|_| crashlog::write(&dir.0, &log_report(), later).unwrap())
        .collect();
    assert!(reports[..extra].iter().all(|p| !p.exists()));
    assert!(reports[extra..].iter().all(|p| p.is_file()));
    let newest = crashlog::write(&dir.0, &log_report(), UNIX_EPOCH).unwrap();
    assert_eq!(crashlog::take_unreported(&dir.0), Some(newest));
    assert!(!reports[extra].exists());
    assert!(reports[extra + 1..].iter().all(|p| p.is_file()));
}

#[test]
fn scrub_profile_spellings() {
    // Give the scrubber a synthetic identity without mutating this test binary's environment.
    if std::env::var_os("SUMI_REVIEW_SYNTHETIC_IDENTITY").is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "scrub_profile_spellings", "--nocapture"])
            .env("SUMI_REVIEW_SYNTHETIC_IDENTITY", "1")
            .env("USERPROFILE", r"C:\Users\Abcdefghijk")
            .env("HOME", r"C:\Users\Abcdefghijk")
            .env("USERNAME", "Abcdefghijk")
            .env("USER", "Abcdefghijk")
            .env("COMPUTERNAME", "Étoïle")
            .status()
            .unwrap();
        assert!(
            child.success(),
            "the synthetic identity remained in the report"
        );
        return;
    }
    let cleaned = crashlog::scrub(r"C:\Users\ABCDEF~1\ink.sai2 on \\ÉTOÏLE\share");
    assert!(
        !cleaned.contains("ABCDEF~1") && !cleaned.contains("ÉTOÏLE"),
        "{cleaned}"
    );
}

#[test]
fn builtin_install_repairs_damaged_paper() {
    let dir = Fixture::new("repair");
    texture::builtin::install(&dir.0).unwrap();
    let path = dir.0.join("papertex/画布.bmp");
    let good = fs::read(&path).unwrap();
    fs::write(&path, b"BM").unwrap();
    texture::builtin::install(&dir.0).unwrap();
    assert!(
        fs::read(&path).unwrap() == good,
        "the shipped paper is still truncated"
    );
}

// Keep the process-wide asset cache and the installed files private to this case.
fn in_asset_process(test: &str) -> bool {
    if std::env::var("SUMI_REVIEW_ASSET_CASE").as_deref() == Ok(test) {
        return true;
    }
    let builtin = Fixture::new("builtin-root");
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("SUMI_BUILTIN_ASSETS", &builtin.0)
        .env("SUMI_REVIEW_ASSET_CASE", test)
        .status()
        .unwrap();
    assert!(
        result.success(),
        "{test} failed in its private asset directory"
    );
    false
}

#[test]
fn builtin_lookup_recovers_after_an_install_error() {
    if !in_asset_process("builtin_lookup_recovers_after_an_install_error") {
        return;
    }
    let root = texture::builtin::builtin_root().unwrap();
    let blocker = root.join("papertex");
    fs::write(&blocker, b"fixture").unwrap();
    texture::set_roots(vec![]);
    assert!(texture::roots().is_empty());
    fs::remove_file(blocker).unwrap();
    texture::builtin::install(&root).unwrap();
    assert_eq!(texture::roots(), [root]);
}

#[test]
fn builtin_aliases_are_all_read_only() {
    if !in_asset_process("builtin_aliases_are_all_read_only") {
        return;
    }
    let root = texture::builtin::builtin_root().unwrap();
    texture::builtin::install(&root).unwrap();
    texture::set_roots(vec![root.join("papertex/.."), root.clone()]);
    assert!(texture::write_root().is_err());
    assert_eq!(texture::roots(), [root]);
}

#[test]
fn existing_preset_can_load_a_valid_texture_above_the_picker_size_limit() {
    if !in_asset_process("existing_preset_can_load_a_valid_texture_above_the_picker_size_limit") {
        return;
    }
    let external = Fixture::new("large-texture");
    let folder = external.0.join("brushtex");
    fs::create_dir(&folder).unwrap();
    let original = texture::Texture {
        width: 1025,
        height: 1,
        gray: vec![73; 1025],
    };
    fs::write(folder.join("画布.bmp"), original.to_bmp()).unwrap();
    texture::set_roots(vec![external.0.clone()]);
    let kind = texture::Kind::BrushTexture;
    assert_eq!(texture::texture(kind, "画布").unwrap().gray, original.gray);
    assert!(!texture::names(kind).iter().any(|n| n == "画布"));
    assert_eq!(texture::path(kind, "画布"), Some(folder.join("画布.bmp")));
}

#[test]
fn picker_and_loader_skip_truncated_pixels_and_empty_bristles() {
    if !in_asset_process("picker_and_loader_skip_truncated_pixels_and_empty_bristles") {
        return;
    }
    texture::set_roots(vec![]);
    let root = texture::roots().pop().unwrap();
    let external = Fixture::new("unusable-bitmaps");
    for (kind, name) in [
        (texture::Kind::Paper, "画布"),
        (texture::Kind::Bristle, "圆笔"),
    ] {
        let relative = PathBuf::from(kind.folders()[0]).join(format!("{name}.bmp"));
        let mut bytes = fs::read(root.join(&relative)).unwrap();
        if kind == texture::Kind::Paper {
            bytes.pop();
        } else {
            let offset = u32::from_le_bytes(bytes[10..14].try_into().unwrap()) as usize;
            bytes[offset..].fill(255);
        }
        let damaged = external.0.join(&relative);
        fs::create_dir_all(damaged.parent().unwrap()).unwrap();
        fs::write(damaged, bytes).unwrap();
        texture::set_roots(vec![external.0.clone()]);
        assert!(texture::names(kind).iter().any(|n| n == name));
        assert_eq!(texture::path(kind, name), Some(root.join(relative)));
        if kind == texture::Kind::Bristle {
            assert!(texture::bristle(name).is_some());
        } else {
            assert!(texture::texture(kind, name).is_some());
        }
    }
}

#[test]
fn configured_builtin_stays_last_and_read_only() {
    if !in_asset_process("configured_builtin_stays_last_and_read_only") {
        return;
    }
    let builtin = texture::builtin::builtin_root().unwrap();
    texture::builtin::install(&builtin).unwrap();
    let external = Fixture::new("external");
    let dir = external.0.join("brushtex");
    fs::create_dir(&dir).unwrap();
    let external_file = dir.join("画布.bmp");
    fs::copy(builtin.join("brushtex/图画纸.bmp"), &external_file).unwrap();
    texture::set_roots(vec![builtin.clone(), external.0.clone()]);
    let resolved = texture::path(texture::Kind::BrushTexture, "画布");
    let writable = texture::write_root().unwrap();
    assert_eq!(
        (resolved, writable),
        (Some(external_file), external.0.clone())
    );
}

#[test]
fn broken_external_texture_falls_back_to_builtin() {
    if !in_asset_process("broken_external_texture_falls_back_to_builtin") {
        return;
    }
    texture::set_roots(vec![]);
    assert!(texture::texture(texture::Kind::BrushTexture, "画布").is_some());
    let dir = Fixture::new("fallback");
    let folder = dir.0.join("brushtex");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("画布.bmp"), b"BM").unwrap();
    texture::set_roots(vec![dir.0.clone()]);
    let name = "画布";
    let kind = texture::Kind::BrushTexture;
    let listed = texture::names(kind).iter().any(|n| n == name);
    let loaded = texture::texture(kind, name).is_some();
    assert!(listed && loaded, "listed={listed}, loaded={loaded}");
}

#[test]
#[cfg(target_arch = "x86_64")]
fn normal_strip_matches_scalar_when_effective_alpha_underflows() {
    use sumi_core::{BlendMode, TILE, blend, tile};

    let mut doc = Document::new(1, 1, None).unwrap();
    let stored = [tile::ONE, 0, 0, 1];
    let opacity = f32::from_bits(1);
    let layer = &mut doc.layers[0];
    layer.props.opacity = opacity;
    let mut tile = tile::Tile::transparent();
    tile.raw_mut()[0] = stored;
    layer.tiles.insert((0, 0), tile);
    let scalar = blend::composite(BlendMode::Normal, [0.0; 4], tile::expand(stored), opacity);
    let mut strip = vec![[0.0; 4]; TILE * TILE];
    doc.composite_tile((0, 0), None, &mut strip);
    assert_eq!(strip[0].map(f32::to_bits), scalar.map(f32::to_bits));
}

#[test]
fn concurrent_crash_reports_keep_distinct_files() {
    let folder = Fixture::new("parallel-reports");
    let start = std::sync::Barrier::new(8);
    let results = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let dir = &folder.0;
                let start = &start;
                scope.spawn(move || {
                    let message = format!("report {i}");
                    let report = crashlog::Report {
                        message: &message,
                        ..log_report()
                    };
                    start.wait();
                    crashlog::write(dir, &report, UNIX_EPOCH).unwrap()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<std::collections::HashSet<_>>()
    });
    assert_eq!(
        results.len(),
        8,
        "simultaneous reports were given the same filename"
    );
}

#[test]
fn parallel_first_installs_both_succeed() {
    let folder = Fixture::new("install-race");
    let start = std::sync::Barrier::new(4);
    let results = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    texture::builtin::install(&folder.0)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(
        results.iter().all(Result::is_ok),
        "concurrent install results: {results:?}"
    );
}
