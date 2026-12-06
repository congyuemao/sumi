//! Exercise process death and EOF over the actual newline-delimited stdio transport.

use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use sumi_format::history;

struct Root(PathBuf);

impl Root {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "recovery-test-{label}-{}-{stamp}",
                std::process::id()
            ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: u32,
}

impl Server {
    fn start(root: &Root) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sumi-mcp"))
            .env("SUMI_HISTORY_DIR", &root.0)
            .env("SUMI_UI_CONFIG", root.0.join("ui.json"))
            .env("SUMI_MCP_PRESETS", root.0.join("presets.json"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut server = Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            id: 0,
        };
        server.request(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"recovery-test","version":"1"}}),
        );
        server.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        server
    }

    fn send(&mut self, message: Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}));
        loop {
            let mut line = String::new();
            assert_ne!(
                self.output.read_line(&mut line).unwrap(),
                0,
                "unexpected EOF"
            );
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply["id"] == self.id {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply["result"].clone();
            }
        }
    }

    fn raw(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": args}))
    }

    fn blocks(&mut self, name: &str, args: Value) -> Value {
        let reply = self.raw(name, args);
        assert_ne!(reply["isError"], true, "{reply}");
        reply["content"].clone()
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        let blocks = self.blocks(name, args);
        serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap()
    }

    fn sessions(&mut self) -> Vec<Value> {
        self.call("recover_session", json!({}))["sessions"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn picture(&mut self) -> Value {
        self.blocks("get_canvas", json!({}))
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["type"] == "image")
            .unwrap()["data"]
            .clone()
    }

    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    fn close(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn review_scratch_pad_keeps_main_canvas_crash_recording() {
    let root = Root::new("scratch-journal");
    let mut server = Server::start(&root);
    server.call("new_document", json!({"width":32,"height":32}));
    server.blocks("scratch_paint", json!({"clear":true,"size":[32,32]}));
    server.call("add_layer", json!({"name":"after scratch"}));
    let before = server.call("document_info", json!({}));
    assert_eq!(before["layers"].as_array().unwrap().len(), 2);
    server.kill();

    let mut next = Server::start(&root);
    let sessions = next.sessions();
    assert_eq!(sessions.len(), 1);
    let restored = next.call(
        "recover_session",
        json!({"session_id":sessions[0]["session_id"]}),
    );
    assert_eq!(
        restored["layers"].as_array().unwrap().len(),
        2,
        "restored layer count"
    );
    assert_eq!(restored["layers"], before["layers"]);
    next.close();
}

#[test]
fn corrupt_journal_recovers_the_lines_before_it_and_keeps_the_file() {
    let root = Root::new("corrupt-middle");
    let mut crashed = Server::start(&root);
    crashed.call("add_layer", json!({"name":"before crash"}));
    crashed.kill();
    let dir = history::crashed(&root.0.join("mcp")).pop().unwrap().dir;
    let path = dir.join("journal.jsonl");
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend(b"\xff\n{\"e\":\"undo\"}\n");
    fs::write(&path, &bytes).unwrap();
    let mut current = Server::start(&root);
    current.call("add_layer", json!({"name":"current"}));
    let before = current.call("document_info", json!({}));
    assert_eq!(before["recoverable"], 1);
    let result = current.raw(
        "recover_session",
        json!({"session_id":dir.file_name().unwrap().to_str().unwrap()}),
    );
    // What comes before the damaged line comes back; the journal itself is
    // never cut, and the session is no longer offered.
    assert_ne!(result["isError"], true, "{result}");
    let after = current.call("document_info", json!({}));
    let names: Vec<_> = after["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"before crash".to_owned()), "{names:?}");
    assert!(!names.contains(&"current".to_owned()), "{names:?}");
    assert_eq!(after["recoverable"], 0);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    current.close();
}

#[test]
fn killed_server_recovers_pixels_layers_and_both_history_stacks() {
    let root = Root::new("crash");
    let mut before = Server::start(&root);
    before.call("new_document", json!({"width":72,"height":48}));
    let layer = before.call("add_layer", json!({"name":"Ink"}))["layer"].clone();
    let stroke = |y| {
        json!({"op":"stroke","layer":layer,"brush":{"size":5,"color":"#1855aa"},
        "points":[{"x":4,"y":y,"tip_angle":350},{"x":62,"y":y,"tip_angle":10}]})
    };
    before.call("draw_stroke", stroke(8));
    let first = before.picture();
    before.call(
        "apply_commands",
        json!({"commands":[stroke(18),stroke(30)]}),
    );
    let painted = before.picture();
    assert_ne!(first, painted);
    before.call(
        "apply_commands",
        json!({"commands":[stroke(40)], "dry_run":true}),
    );
    before.call("add_layer", json!({"name":"Pending"}));
    before.call("undo", json!({}));
    before.call("redo", json!({}));
    before.call("undo", json!({}));
    let layers = before.call("document_info", json!({}))["layers"].clone();
    before.kill();

    // A real kill above landed between calls. Also model a torn UTF-8 tail
    // and verify that future appends survive a second process death.
    let crashed = history::crashed(&root.0.join("mcp"));
    // Both draw_stroke and the two apply_commands strokes must journal the
    // supplied canvas angles. The dry run must not add a fourth stroke.
    let journal = fs::read_to_string(crashed[0].dir.join("journal.jsonl")).unwrap();
    let angles: Vec<_> = journal
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|entry| {
            let points = entry["cmd"]["points"].as_array()?;
            Some(
                points
                    .iter()
                    .map(|p| p["tip_angle"].as_f64())
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(angles, vec![vec![Some(350.), Some(10.)]; 3]);
    fs::OpenOptions::new()
        .append(true)
        .open(crashed[0].dir.join("journal.jsonl"))
        .unwrap()
        .write_all(b"{\"e\":\"apply\",\"name\":\"\xe7\x94")
        .unwrap();

    let mut after = Server::start(&root);
    assert_eq!(after.call("document_info", json!({}))["recoverable"], 1);
    let list = after.sessions();
    assert_eq!(list.len(), 1);
    let item = &list[0];
    assert_eq!((&item["width"], &item["height"]), (&json!(72), &json!(48)));
    assert_eq!(item["layer_count"], 2);
    assert_eq!(item["steps"], 10);
    assert!(item["thumbnail"]["content_index"].is_number());
    let id = &item["session_id"];
    let recovered = after.call("recover_session", json!({"session_id":id}));
    assert_eq!(recovered["layers"], layers);
    assert_eq!(after.picture(), painted);
    assert_eq!(recovered["can_redo"], true);
    let undo = after.call("undo", json!({}));
    let steps = undo["history"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert!(steps.iter().all(|s| s["author"] == "agent"));
    assert_eq!(after.picture(), first);
    after.kill();

    let mut again = Server::start(&root);
    assert_eq!(again.sessions().len(), 1);
    again.call("recover_session", json!({"session_id":id}));
    assert_eq!(again.picture(), first);
    again.call("redo", json!({}));
    assert_eq!(again.picture(), painted);
    again.call("redo", json!({}));
    assert_eq!(
        again.call("document_info", json!({}))["layers"][2]["name"],
        "Pending"
    );
    again.close();
    let mut clean = Server::start(&root);
    assert!(clean.sessions().is_empty());
    clean.close();
}

#[test]
fn active_servers_and_window_sessions_are_excluded() {
    let root = Root::new("locks");
    let doc = sumi_core::Document::new(24, 24, None).unwrap();
    let mut window = history::Session::start(&root.0, &doc, None).unwrap();
    window.wait();
    window.record(&history::Entry::ClearRedo).unwrap();
    let mut left = Server::start(&root);
    left.call("add_layer", json!({"name":"left"}));
    let mut right = Server::start(&root);
    right.call("add_layer", json!({"name":"right"}));
    assert!(left.sessions().is_empty() && right.sessions().is_empty());
    let mcp = root.0.join("mcp");
    let live = history::list(&mcp);
    assert_eq!(live.len(), 2);
    assert!(live.iter().all(|s| s.alive));
    assert_eq!(
        history::prune_all(
            &root.0,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO
        ),
        0
    );
    assert!(history::crashed(&root.0).is_empty());
    let dir = live[0].dir.file_name().unwrap().to_str().unwrap();
    for id in [dir, "../", window.dir().to_str().unwrap()] {
        assert_eq!(
            left.raw("recover_session", json!({"session_id":id}))["isError"],
            true
        );
    }
    left.kill();
    let id = right.sessions()[0]["session_id"].clone();
    let mut other = Server::start(&root);
    right.call("recover_session", json!({"session_id":id}));
    assert!(other.sessions().is_empty());
    assert_eq!(
        other.raw("recover_session", json!({"session_id":id}))["isError"],
        true
    );
    right.close();
    assert!(other.sessions().is_empty());
    other.close();
    window.close();
}

#[test]
fn long_session_keeps_one_checkpoint_at_a_batch_boundary() {
    let root = Root::new("size");
    let mut server = Server::start(&root);
    let doc = server.call("new_document", json!({"width":1600,"height":1200}));
    let layer = &doc["layers"][0]["id"];
    for batch in 0..50 {
        let commands: Vec<_> = (0..100).map(|i| {
            let n = 100 * batch + i;
            let (x, y) = (16 * (n % 100), 24 * (n / 100));
            json!({"op":"stroke","layer":layer,"brush":{"tool":"pencil","size":3,"color":"#1855aa"},
                "points":[{"x":x,"y":y},{"x":x+9,"y":y+7}]})
        }).collect();
        let reply = server.call("apply_commands", json!({"commands":commands,"undo":"each"}));
        assert_eq!(reply["undo_steps"], 100);
    }
    server.close();
    let info = history::list(&root.0.join("mcp"))
        .into_iter()
        .find(|s| s.entries > 0)
        .unwrap();
    assert!(info.closed);
    assert_eq!(info.entries, 5100);
    let dir = &info.dir;
    let snapshot = fs::read(dir.join("checkpoint.snap")).unwrap();
    let len = u32::from_le_bytes(snapshot[8..12].try_into().unwrap()) as usize;
    let cp: Value = serde_json::from_slice(&snapshot[12..12 + len]).unwrap();
    let through = cp["journal_entries"].as_u64().unwrap() as usize;
    assert!(through >= 200 && through <= info.entries);
    let file = fs::File::open(dir.join("journal.jsonl")).unwrap();
    let line = BufReader::new(file)
        .lines()
        .nth(through - 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["e"],
        "end_batch"
    );
    let mut total = 0;
    let mut snapshots = 0;
    for file in fs::read_dir(dir).unwrap() {
        let file = file.unwrap();
        snapshots += usize::from(file.path().extension().is_some_and(|ext| ext == "snap"));
        let bytes = file.metadata().unwrap().len();
        total += bytes;
        println!("{} {bytes} bytes", file.file_name().to_string_lossy());
    }
    assert_eq!(snapshots, 2);
    println!("1600x1200, 5000 two-point strokes: {total} bytes, checkpoint through {through}");
}

#[test]
fn checkpoint_copy_becomes_a_recoverable_base_before_the_next_edit() {
    let root = Root::new("copy");
    let mut server = Server::start(&root);
    let file = root.0.join("ink.sai2");
    let layer =
        server.call("new_document", json!({"width":32,"height":24}))["layers"][0]["id"].clone();
    server.call("fill_layer", json!({"layer":layer,"color":"#ff0044"}));
    server.call("checkpoint", json!({"action":"save","name":"ink"}));
    let pixels = server.picture();
    server.call("save_file", json!({"path":file}));
    server.call("open_file", json!({"path":file}));
    let restored = server.call("checkpoint", json!({"action":"restore","name":"ink"}));
    assert_eq!(restored["by"], "copy");
    server.kill();
    let mut next = Server::start(&root);
    let available = next.sessions();
    assert_eq!(available.len(), 1);
    assert_eq!(available[0]["steps"], 0);
    let restored = next.call(
        "recover_session",
        json!({"session_id":available[0]["session_id"]}),
    );
    assert_eq!(restored["can_undo"], false);
    assert_eq!(next.picture(), pixels);
    assert_eq!(
        next.call("checkpoint", json!({"action":"list"}))["checkpoints"],
        json!([])
    );
    next.close();
}
