//! Fault injection below the public API: encoders writing to a destination
//! that fails at a chosen byte, and publishing steps that fail one by one.
//! Damaged input is tested in `tests/fault_readers.rs` and, for the encrypted
//! containers, in `sai1/fault_tests.rs` and `ssd/tests.rs`.

use std::io::{self, Cursor, Seek, SeekFrom, Write};

use crate::fault::{TempDir, docs};
use crate::{BitmapFormat, Error, Subsampling};
use sumi_core::Document;

/// A destination that behaves badly in one way at a time.
#[derive(Default)]
struct Faulty {
    inner: Cursor<Vec<u8>>,
    /// Bytes accepted before writing fails as on a full disk.
    room: Option<usize>,
    /// Seeks accepted before seeking fails.
    seeks: Option<usize>,
    /// Accept at most this many bytes per call, as `Write` permits.
    short: Option<usize>,
    /// Report `Interrupted` before every successful call, as `Write` permits.
    interrupt: bool,
    interrupted: bool,
}

impl Write for Faulty {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.interrupt && !std::mem::replace(&mut self.interrupted, true) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.interrupted = false;
        let mut n = buf.len().min(self.short.unwrap_or(usize::MAX));
        if let Some(room) = &mut self.room {
            if *room == 0 && n > 0 {
                return Err(io::Error::other("injected: disk full"));
            }
            n = n.min(*room);
            *room -= n;
        }
        self.inner.write(&buf[..n])
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Faulty {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if let Some(left) = &mut self.seeks {
            *left = left
                .checked_sub(1)
                .ok_or_else(|| io::Error::other("injected: seek refused"))?;
        }
        self.inner.seek(to)
    }
}

type Encoder = (
    &'static str,
    fn(&Document, &mut Faulty) -> crate::Result<()>,
);

const ENCODERS: [Encoder; 7] = [
    ("sai2", |d, out| crate::write::save(d, out)),
    ("psd", |d, out| {
        crate::psd_doc::write_document(d, false, out).map(|_| ())
    }),
    ("psb", |d, out| {
        crate::psd_doc::write_document(d, true, out).map(|_| ())
    }),
    ("bmp", |d, out| Ok(BitmapFormat::Bmp.write(d, true, out)?)),
    ("bmp 24", |d, out| {
        Ok(BitmapFormat::Bmp.write(d, false, out)?)
    }),
    ("tga", |d, out| Ok(BitmapFormat::Tga.write(d, true, out)?)),
    ("jpeg", |d, out| {
        crate::jpeg::write(d, out, 90, Subsampling::Yuv444)
    }),
];

/// Wide enough for a thumbnail block, few enough pixels to stay fast.
fn doc() -> Document {
    let mut doc = Document::new(530, 9, None).unwrap();
    doc.layers = docs::everything().layers;
    doc
}

#[test]
fn an_encoder_reports_the_failure_whatever_byte_it_happens_at() {
    let doc = doc();
    for (name, encode) in ENCODERS {
        let mut whole = Faulty::default();
        encode(&doc, &mut whole).unwrap();
        // Bytes written, which seeking back makes more than the file length.
        let mut counted = Faulty {
            room: Some(usize::MAX),
            ..Faulty::default()
        };
        encode(&doc, &mut counted).unwrap();
        let total = usize::MAX - counted.room.unwrap();
        assert!(total >= whole.inner.get_ref().len(), "{name}");
        // all of the start and the end (headers, back-patching), then samples
        let step = (total / 12).max(1);
        let points = (0..total.min(8))
            .chain((0..total).step_by(step))
            .chain(total.saturating_sub(8)..total);
        for room in points {
            let mut out = Faulty {
                room: Some(room),
                ..Faulty::default()
            };
            let err = encode(&doc, &mut out).expect_err(name);
            assert!(
                matches!(&err, Error::Io(e) if e.to_string().contains("injected")),
                "{name} after {room} bytes: {err:?}"
            );
        }
    }
}

#[test]
fn an_encoder_reports_a_failing_seek() {
    let doc = doc();
    for (name, encode) in ENCODERS {
        let mut counted = Faulty {
            seeks: Some(usize::MAX),
            ..Faulty::default()
        };
        encode(&doc, &mut counted).unwrap();
        let total = usize::MAX - counted.seeks.unwrap();
        for seeks in (0..total).step_by((total / 12).max(1)) {
            let mut out = Faulty {
                seeks: Some(seeks),
                ..Faulty::default()
            };
            let err = encode(&doc, &mut out).expect_err(name);
            assert!(err.to_string().contains("injected"), "{name}: {err}");
        }
    }
}

/// `Write::write` may take part of the buffer or be interrupted; neither may
/// change the file.
#[test]
fn short_and_interrupted_writes_give_the_same_file() {
    let doc = doc();
    for (name, encode) in ENCODERS {
        let mut whole = Faulty::default();
        encode(&doc, &mut whole).unwrap();
        for short in [1, 7] {
            let mut out = Faulty {
                short: Some(short),
                interrupt: true,
                ..Faulty::default()
            };
            encode(&doc, &mut out).unwrap();
            assert!(
                out.inner.get_ref() == whole.inner.get_ref(),
                "{name}, {short} bytes at a time"
            );
        }
    }
}

fn original_is_alone(dir: &TempDir) {
    let left: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["a.sai2"]);
    assert_eq!(std::fs::read(dir.0.join("a.sai2")).unwrap(), b"original");
}

/// FF-12: a bug in an encoder left its unfinished file in the user's folder.
#[test]
fn a_panicking_encoder_leaves_no_temporary_file() {
    let dir = TempDir::new("panic");
    let path = dir.0.join("a.sai2");
    std::fs::write(&path, b"original").unwrap();
    let result = std::panic::catch_unwind(|| {
        crate::write_atomic_result(&path, |file| {
            file.write_all(b"half")?;
            panic!("injected: encoder bug");
        })
    });
    assert!(result.is_err());
    original_is_alone(&dir);
}

/// FF-09 (review UC-03): `thread::scope` panics itself when a worker did, so
/// a panic in a layer decoder ended the program instead of failing the load.
#[test]
fn a_panicking_layer_decoder_becomes_a_read_error() {
    let mut doc = docs::plain();
    doc.layers[0].props.name = crate::read::PANIC_LAYER.into();
    let bytes = crate::save_bytes(&doc).unwrap();
    let result = std::panic::catch_unwind(|| crate::load_bytes(&bytes).map(|_| ()));
    let err = result
        .expect("the panic got out of the reader")
        .unwrap_err();
    assert!(err.to_string().contains(crate::read::PANIC_LAYER), "{err}");
}

/// FF-10: the way out for volumes without hard links (FAT, some network
/// shares) handed the path to Windows as it is, which fails beyond 260
/// characters; every other step of a save handles such paths.
#[cfg(windows)]
#[test]
fn moving_without_hard_links_handles_long_paths() {
    let dir = TempDir::new("long-move");
    let deep = (0..6).fold(dir.0.clone(), |p, i| {
        p.join(format!("{i}{}", "d".repeat(60)))
    });
    std::fs::create_dir_all(&deep).unwrap();
    let (tmp, path) = (deep.join("a.tmp"), deep.join("画.sai2"));
    std::fs::write(&tmp, b"new").unwrap();
    crate::move_new(&tmp, &path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    std::fs::write(&tmp, b"second").unwrap();
    let err = crate::move_new(&tmp, &path).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

/// FF-08: a save was renamed into place without being forced to disk.
/// That step can fail too, as can the rename.
#[test]
fn a_failing_sync_or_rename_keeps_the_old_file() {
    let dir = TempDir::new("steps");
    let path = dir.0.join("a.sai2");
    std::fs::write(&path, b"original").unwrap();
    let fail = || io::Error::other("injected: device removed");
    for failing in ["sync", "rename"] {
        let result = crate::write_atomic_steps(
            &path,
            |file| Ok(file.write_all(b"complete")?),
            |_| {
                if failing == "sync" {
                    Err(fail())
                } else {
                    Ok(())
                }
            },
            |_, _| Err(fail()),
        );
        let err = result.unwrap_err().to_string();
        assert!(err.contains("device removed"), "{failing}: {err}");
        original_is_alone(&dir);
    }
}

/// FF-11 (review UC-18): `Scope::spawn` panics when the system cannot make a
/// thread. A stack of a petabyte is refused like that everywhere.
#[test]
fn work_is_finished_without_the_threads_that_cannot_be_made() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let impossible = || std::thread::Builder::new().stack_size(1 << 50);
    assert!(impossible().spawn(|| ()).is_err());
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    crate::share_work_with(8, impossible, || {
        while next.fetch_add(1, Ordering::Relaxed) < 100 {
            done.fetch_add(1, Ordering::Relaxed);
        }
    });
    assert_eq!(done.into_inner(), 100);
}

#[test]
fn a_panic_in_parallel_work_keeps_its_message() {
    let result = std::panic::catch_unwind(|| {
        crate::par_map(64, |i| assert!(i != 40, "injected: item {i}"));
    });
    let cause = result.unwrap_err();
    assert_eq!(cause.downcast_ref::<String>().unwrap(), "injected: item 40");
}
