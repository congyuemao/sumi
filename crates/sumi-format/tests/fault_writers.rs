//! Saving into places that refuse it. After any failed save the file that was
//! there must be untouched, no temporary file may stay behind, and the error
//! has to reach the caller. Failures *inside* the encoders (a disk that is
//! full after N bytes) are injected in the crate's own `fault_tests`, which
//! can hand the encoders a writer of their own.

mod fault;

use fault::{TempDir, docs};
use std::path::{Path, PathBuf};
use sumi_format::{BitmapFormat, Subsampling};

type Writer = (
    &'static str,
    fn(&sumi_core::Document, &Path) -> Result<(), String>,
);

/// Every way the crate (and the PNG writer in core) puts a picture on disk.
const WRITERS: [Writer; 8] = [
    ("sai2", |d, p| {
        sumi_format::save(d, p).map_err(|e| e.to_string())
    }),
    ("sai2 new", |d, p| {
        sumi_format::save_new(d, p).map_err(|e| e.to_string())
    }),
    ("psd", |d, p| {
        sumi_format::save_psd(d, p, false)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }),
    ("psb", |d, p| {
        sumi_format::save_psd(d, p, true)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }),
    ("bmp", |d, p| {
        BitmapFormat::Bmp
            .export(d, p, None)
            .map_err(|e| e.to_string())
    }),
    ("tga", |d, p| {
        BitmapFormat::Tga
            .export(d, p, None)
            .map_err(|e| e.to_string())
    }),
    ("jpeg", |d, p| {
        sumi_format::export_jpeg(d, p, 90, Subsampling::Yuv420).map_err(|e| e.to_string())
    }),
    ("png", |d, p| {
        sumi_core::io::write_png(d, p).map_err(|e| e.to_string())
    }),
];

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    all.sort();
    all
}

#[test]
fn a_missing_folder_is_reported_and_not_created() {
    let dir = TempDir::new("missing");
    let doc = docs::plain();
    for (name, write) in WRITERS {
        let err = write(&doc, &dir.0.join("no such folder/a.bin")).unwrap_err();
        assert!(err.contains("os error"), "{name}: {err}");
        assert!(names(&dir.0).is_empty(), "{name}");
    }
}

#[test]
fn a_directory_is_never_replaced_by_a_file() {
    let dir = TempDir::new("directory");
    let doc = docs::plain();
    for filled in [false, true] {
        let target = dir.0.join("picture.bin");
        std::fs::create_dir(&target).unwrap();
        if filled {
            std::fs::write(target.join("keep"), b"x").unwrap();
        }
        for (name, write) in WRITERS {
            let result = write(&doc, &target);
            assert!(result.is_err(), "{name}, filled {filled}");
            assert!(target.is_dir(), "{name}, filled {filled}");
            assert_eq!(names(&dir.0), ["picture.bin"], "{name}, filled {filled}");
        }
        std::fs::remove_dir_all(&target).unwrap();
    }
}

#[test]
fn a_read_only_file_is_kept_and_the_failure_is_reported() {
    let dir = TempDir::new("read-only");
    let doc = docs::plain();
    let target = dir.0.join("picture.bin");
    std::fs::write(&target, b"original").unwrap();
    let set = |on: bool| {
        let mut p = std::fs::metadata(&target).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)] // a test file on Windows
        p.set_readonly(on);
        std::fs::set_permissions(&target, p).unwrap();
    };
    set(true);
    let mut wrong = Vec::new();
    for (name, write) in WRITERS {
        let result = write(&doc, &target);
        if result.is_ok() || std::fs::read(&target).unwrap() != b"original" {
            wrong.push(format!("{name}: {result:?}"));
            break;
        }
        assert_eq!(names(&dir.0), ["picture.bin"], "{name}");
    }
    if target.exists() {
        set(false);
    }
    assert!(wrong.is_empty(), "replaced a read-only file: {wrong:?}");
}

/// Another program (a sync client, a viewer) has the file open.
#[cfg(windows)]
#[test]
fn a_file_locked_by_another_program_is_kept() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = TempDir::new("locked");
    let doc = docs::plain();
    let target = dir.0.join("picture.bin");
    std::fs::write(&target, b"original").unwrap();
    // share for reading only: neither writing nor deleting nor renaming over
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&target)
        .unwrap();
    for (name, write) in WRITERS {
        let err = write(&doc, &target).unwrap_err();
        assert!(!err.is_empty(), "{name}");
        assert_eq!(std::fs::read(&target).unwrap(), b"original", "{name}");
        assert_eq!(names(&dir.0), ["picture.bin"], "{name}");
    }
    drop(held);
    for (name, write) in WRITERS {
        if name != "sai2 new" {
            write(&doc, &target).unwrap();
        }
    }
}

#[test]
fn unusual_names_work_and_impossible_ones_fail_cleanly() {
    let dir = TempDir::new("names");
    let doc = docs::plain();
    // names end at 255 UTF-16 units on Windows and at 255 bytes elsewhere:
    // 240 units or 240 bytes
    let long = "é墨".repeat(if cfg!(windows) { 120 } else { 48 });
    let deep: PathBuf = (0..6).fold(dir.0.join("deep"), |p, i| {
        p.join(format!("{i}{}", "d".repeat(60)))
    });
    std::fs::create_dir_all(&deep).unwrap();
    let good = [
        dir.0.join("墨 ✏️ .bin"),
        dir.0.join(format!("{long}.bin")),
        deep.join("beyond the classic 260 character limit.bin"),
    ];
    for path in &good {
        for (name, write) in WRITERS {
            let _ = std::fs::remove_file(path);
            write(&doc, path).unwrap_or_else(|e| panic!("{name} to {path:?}: {e}"));
            assert!(std::fs::metadata(path).unwrap().len() > 0);
        }
        std::fs::remove_file(path).unwrap();
        assert!(names(path.parent().unwrap()).iter().all(|n| n == "deep"));
    }
    let before = names(&dir.0);
    let bad = [
        dir.0.join("n".repeat(256)),
        dir.0.join("a\0b.bin"),
        #[cfg(windows)]
        dir.0.join("what?.bin"),
        dir.0.join("con/a.bin"),
        PathBuf::new(),
        PathBuf::from(".."),
        PathBuf::from("/"),
    ];
    for path in &bad {
        for (name, write) in WRITERS {
            assert!(write(&doc, path).is_err(), "{name} to {path:?}");
        }
    }
    assert_eq!(names(&dir.0), before);
    // with_file_name("..") must not have dropped a file somewhere else
    for outside in [".", "..", "/"] {
        assert!(
            names(Path::new(outside))
                .iter()
                .all(|n| !n.starts_with(".sumi-") || !n.ends_with(".tmp")),
            "a temporary file was left in {outside}"
        );
    }
}

/// Two saves of the same path at the same time: each must publish a complete
/// file, whichever comes last.
#[test]
fn concurrent_saves_never_mix() {
    let dir = TempDir::new("concurrent");
    let target = dir.0.join("picture.sai2");
    let (a, b) = (docs::plain(), sumi_core::Document::new(9, 9, None).unwrap());
    let whole = [&a, &b].map(|d| sumi_format::save_bytes(d).unwrap());
    std::thread::scope(|scope| {
        for doc in [&a, &b, &a, &b] {
            let target = &target;
            scope.spawn(move || {
                for _ in 0..15 {
                    // Windows may refuse a rename while another one runs; a
                    // reported failure is fine, a mixed file is not.
                    let _ = sumi_format::save(doc, target);
                }
            });
        }
    });
    assert!(whole.contains(&std::fs::read(&target).unwrap()));
    assert_eq!(names(&dir.0), ["picture.sai2"]);
}

/// Reading things that are not files or have no content.
#[test]
fn unreadable_paths_give_errors_for_every_reader() {
    let dir = TempDir::new("unreadable");
    let empty = dir.0.join("empty");
    std::fs::write(&empty, b"").unwrap();
    for path in [
        dir.0.clone(),
        dir.0.join("missing"),
        empty,
        PathBuf::new(),
        dir.0.join("a\0b"),
    ] {
        assert!(sumi_format::load(&path).is_err());
        assert!(sumi_format::load_psd(&path).is_err());
        assert!(sumi_format::load_sai1(&path).is_err());
        assert!(sumi_format::read_sai1_thumbnail(&path).is_err());
        assert!(sumi_format::read_sai2_thumbnail(&path).is_err());
        assert!(sumi_format::ssd::read(&path).is_err());
        assert!(BitmapFormat::Bmp.load(&path).is_err());
        assert!(BitmapFormat::Tga.load(&path).is_err());
        assert!(sumi_core::io::read_small_file(&path).map_or(true, |b| b.is_empty()));
    }
}
