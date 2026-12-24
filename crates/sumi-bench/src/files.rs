//! File operations on generated data only. Fixture creation, including
//! writing input files, is outside the timed section.

use super::{Bench, apply, black_box, scene};
use std::fs;
use sumi_core::{Command, Document, Editor};
use sumi_format::{BitmapFormat, history};

pub(super) fn run(b: &mut Bench) {
    if b.wants("files.mcp")
        && let Some(server) = std::env::var_os("SUMI_BENCH_MCP")
    {
        mcp(b, server);
    }
    let cases = [
        "files.io.start",
        "files.io.reopen",
        "files.io.prune",
        "files.io.psd_write",
        "files.io.psd_read",
        "files.io.png",
        "files.io.sparse",
        "files.io.texture",
        "files.io.paste",
        "files.io.bmp",
        "files.io.tga",
    ];
    if !cases.iter().any(|name| b.wants(name)) {
        return;
    }
    // create_dir fails closed on a stale or unrelated directory.
    let root = std::env::temp_dir().join(format!("sumi-io-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    if cases[..3].iter().any(|name| b.wants(name)) {
        let doc = Document::new(32, 32, None).unwrap();
        let file = root.join("linked.sai2");
        let other = root.join("other.sai2");
        fs::write(&file, b"saved").unwrap();
        fs::write(&other, b"other").unwrap();
        let n = if b.quick { 8 } else { 32 };
        let edit = history::Entry::Apply {
            cmd: paste(128),
            merge: None,
            author: Default::default(),
            batch: None,
        };
        for _ in 0..n {
            let mut s = history::Session::start(&root, &doc, None).unwrap();
            s.record(&edit).unwrap();
            s.saved(&file).unwrap();
            s.close();
        }
        let params = format!("{n} closed journals with 128x128 pastes");
        b.run(
            cases[0],
            params.clone(),
            n as f64,
            "sessions/s",
            || (),
            |_| {
                black_box(history::crashed_since(&root, 0));
            },
        );
        b.run(
            cases[1],
            params.clone(),
            n as f64,
            "sessions/s",
            || (),
            |_| {
                assert!(history::find_saved_for_reopen(&root, &other).is_none());
            },
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        b.run(
            cases[2],
            params,
            n as f64,
            "sessions/s",
            || (),
            |_| {
                assert_eq!(
                    history::prune(&root, history::retention(30), std::time::Duration::ZERO),
                    0
                );
            },
        );
    }
    let side = if b.quick { 1024 } else { 2048 };
    let area = (side * side) as f64;
    if cases[3..6].iter().any(|name| b.wants(name)) {
        let e = scene(side, side, 6, true);
        let d = e.document();
        let params = format!("{side} square, 6 layers, mixed tree");
        b.run(
            cases[3],
            params.clone(),
            area,
            "px/s",
            || (),
            |_| {
                black_box(sumi_format::psd_bytes(d, false).unwrap());
            },
        );
        if b.wants(cases[4]) {
            let bytes = sumi_format::psd_bytes(d, false).unwrap().0;
            b.run(
                cases[4],
                params.clone(),
                area,
                "px/s",
                || (),
                |_| {
                    black_box(sumi_format::load_psd_bytes(&bytes).unwrap());
                },
            );
        }
        let png = root.join("flat.png");
        b.run(
            cases[5],
            params,
            area,
            "px/s",
            || (),
            |_| {
                sumi_core::io::write_png(d, &png).unwrap();
            },
        );
    }
    if b.wants(cases[6]) {
        let mut e = Editor::new(Document::new(512, 8192, None).unwrap());
        for _ in 0..24 {
            apply(&mut e, paste(32));
        }
        b.run(
            cases[6],
            "512x8192, 24 small patches".into(),
            24.,
            "layers/s",
            || (),
            |_| {
                black_box(sumi_format::save_bytes(e.document()).unwrap());
            },
        );
    }
    if b.wants(cases[7]) {
        let mut e = scene(2048, 2048, 4, true);
        apply(&mut e, paste(2048));
        b.run(
            cases[7],
            "2048 square, noise over 4 layers".into(),
            4194304.,
            "px/s",
            || (),
            |_| {
                black_box(sumi_format::save_bytes(e.document()).unwrap());
            },
        );
    }
    if cases[8..].iter().any(|name| b.wants(name)) {
        let params = format!("{side} square, noise");
        let cmd = paste(side);
        let blank = || Editor::new(Document::new(side, side, None).unwrap());
        b.run(
            cases[8],
            params.clone(),
            area,
            "px/s",
            || (blank(), Some(cmd.clone())),
            |(e, c)| {
                apply(e, c.take().unwrap());
            },
        );
        let mut e = blank();
        apply(&mut e, cmd);
        for (case, fmt) in [
            (cases[9], BitmapFormat::Bmp),
            (cases[10], BitmapFormat::Tga),
        ] {
            if b.wants(case) {
                let path = root.join(format!("flat.{}", fmt.extension()));
                fmt.export(e.document(), &path, Some(true)).unwrap();
                b.run(
                    case,
                    params.clone(),
                    area,
                    "px/s",
                    || (),
                    |_| {
                        black_box(fmt.load(&path).unwrap());
                    },
                );
            }
        }
    }
    fs::remove_dir_all(root).unwrap();
}

/// Opt-in because sumi-bench doesn't link the server. Compare two release
/// executables with the same client. Never attach or use the real profile.
fn mcp(b: &mut Bench, server: std::ffi::OsString) {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let dir = std::env::temp_dir().join(format!("sumi-bench-mcp-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut child = Command::new(server)
        .env_remove("SUMI_MCP_ATTACH")
        .env("SUMI_HISTORY_DIR", &dir)
        .env("APPDATA", &dir)
        .env("LOCALAPPDATA", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    let mut request = |msg: &str| {
        writeln!(input, "{msg}").unwrap();
        input.flush().unwrap();
        line.clear();
        output.read_line(&mut line).unwrap();
        let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert!(
            reply.get("result").is_some() && reply["result"]["isError"] != true,
            "{reply}"
        );
    };
    request(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"sumi-bench","version":"1"}}}"#,
    );
    // Pair the initialized notification with the first request. Exclude
    // negotiation and the first schema construction from repeated timings.
    const INFO: &str = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"document_info","arguments":{}}}"#;
    request(&format!(
        "{}\n{INFO}",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
    ));
    b.run(
        "files.mcp",
        "100 standalone document_info calls".into(),
        100.,
        "calls/s",
        || (),
        |_| {
            for _ in 0..100 {
                request(INFO);
            }
        },
    );
    drop(input);
    assert!(child.wait().unwrap().success());
    fs::remove_dir_all(dir).unwrap();
}

fn paste(side: u32) -> Command {
    let mut seed = 37u32;
    let rgba = (0..side * side * 4)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        })
        .collect();
    Command::PasteImage {
        name: None,
        above: None,
        x: 0,
        y: 0,
        width: side,
        height: side,
        rgba,
    }
}
