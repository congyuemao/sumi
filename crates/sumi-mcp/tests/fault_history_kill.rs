//! Kill the real `sumi-mcp.exe` at random moments and recover.
//!
//! The server is driven over stdio like a client does. The test sends the last
//! request before a kill without waiting for its reply. (Only the last: the
//! server handles requests at the same time, so with two of them open their
//! order would be anybody's guess.) The kill comes a random time later, so it can hit a journal line, a snapshot, a rename, a `.sai2` file
//! being saved, or nothing. What comes back must be a state that some prefix
//! of the calls leads to, and not one from before the last reply the client
//! saw.
//!
//! The states are known without a second program: each edit adds or removes
//! one layer named after its number, so the list of names tells which edits
//! are in it. Painting is mixed in, to have files of some size.
//!
//! The long run is ignored by default:
//! `SUMI_KILLS=200 cargo test --offline --release -p sumi-mcp --test fault_history_kill -- --ignored --nocapture`

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sumi_format::history;

/// A folder for everything the server may touch.
struct Root(PathBuf);

impl Root {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("fault-kill-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn sessions(&self) -> PathBuf {
        history::mcp_root(&self.0.join("history"))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Server {
    child: Child,
    input: ChildStdin,
    replies: mpsc::Receiver<Value>,
    id: u64,
}

impl Server {
    fn start(root: &Root) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sumi-mcp"))
            .env("SUMI_HISTORY_DIR", root.0.join("history"))
            .env("APPDATA", root.0.join("roaming"))
            .env("LOCALAPPDATA", root.0.join("local"))
            .env("SUMI_UI_CONFIG", root.0.join("ui.json"))
            .env("SUMI_MCP_PRESETS", root.0.join("presets.json"))
            .env_remove("SUMI_MCP_ATTACH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (send, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let Ok(reply) = serde_json::from_str(&line) else {
                    break;
                };
                if send.send(reply).is_err() {
                    break;
                }
            }
        });
        let mut server = Self {
            input: child.stdin.take().unwrap(),
            child,
            replies,
            id: 0,
        };
        server.send(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
                "clientInfo":{"name":"kill-test","version":"1"}}),
        );
        server.reply();
        let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        writeln!(server.input, "{ready}").unwrap();
        server
    }

    fn send(&mut self, method: &str, params: Value) {
        self.id += 1;
        let message = json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params});
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }

    /// The reply to the last request.
    fn reply(&mut self) -> Value {
        loop {
            let reply = self
                .replies
                .recv_timeout(Duration::from_secs(120))
                .expect("the server does not answer");
            if reply["id"] == self.id {
                return reply["result"].clone();
            }
        }
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        self.send("tools/call", json!({"name": name, "arguments": args}));
        let reply = self.reply();
        assert_ne!(reply["isError"], true, "{name}: {reply}");
        serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn names(&mut self) -> Vec<String> {
        names(&self.call("document_info", json!({})))
    }

    /// Recover the only crashed session.
    fn recover(&mut self) -> Value {
        let listed = self.call("recover_session", json!({}));
        let sessions = listed["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1, "{listed}");
        assert!(sessions[0]["error"].is_null(), "{listed}");
        let id = sessions[0]["session_id"].clone();
        self.call("recover_session", json!({"session_id": id}))
    }
}

impl Drop for Server {
    /// A kill, not an exit: the server gets no chance to close its session.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn names(info: &Value) -> Vec<String> {
    info["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Repeatable choices; the moment of the kill still varies with the machine.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) % n
    }
}

/// Kill the server `kills` times, recovering each time and going on.
fn torture(kills: usize, seed: u64) {
    let root = Root::new("random");
    let file = root.0.join("picture.sai2");
    let mut random = Random(seed);
    let mut number = 0;
    let mut server = Server::start(&root);
    let info = server.call("new_document", json!({"width":300,"height":200}));
    let paper = info["layers"][0]["id"].clone();
    let mut now = server.names();
    let bottom = now.len();
    for round in 0..kills {
        let mut edit = |random: &mut Random, now: &[String]| {
            let mut next = now.to_vec();
            let (tool, args) = match random.below(10) {
                // Each edit is one command, so that one undo takes it back.
                0..=4 => {
                    number += 1;
                    let name = format!("n{number}");
                    next.push(name.clone());
                    ("add_layer", json!({"name": name}))
                }
                5 | 6 if now.len() > bottom => {
                    next.pop();
                    ("undo", json!({}))
                }
                7 => ("save_file", json!({"path": file})),
                8 => ("checkpoint", json!({"action":"save","name":"x"})),
                _ => ("document_info", json!({})),
            };
            (tool, args, next)
        };
        // An edit the client got a reply to must survive.
        for _ in 0..random.below(6) {
            let (tool, args, next) = edit(&mut random, &now);
            server.call(tool, args);
            now = next;
        }
        // The last one, and the states the document may be in when killed.
        let mut possible = vec![now.clone()];
        if random.below(2) == 0 {
            let (tool, args, next) = edit(&mut random, &now);
            server.send("tools/call", json!({"name": tool, "arguments": args}));
            possible.push(next);
        } else {
            // Paint that takes a while, killed in the middle.
            let points: Vec<_> = (0..40)
                .map(|i| json!({"x": i * 7, "y": 20 + (i * 37) % 160}))
                .collect();
            let stroke = json!({"op":"stroke","layer":paper,"brush":{"size":60},"points":points});
            let commands = vec![stroke; 1 + random.below(8) as usize];
            server.send(
                "tools/call",
                json!({"name":"apply_commands","arguments":{"commands":commands}}),
            );
        }
        std::thread::sleep(Duration::from_micros(random.below(60_000)));
        drop(server);

        if file.exists() {
            sumi_format::load(&file).expect("a killed save left a damaged file");
        }
        server = Server::start(&root);
        let info = server.recover();
        assert!(info["recovery_incomplete"].is_null(), "{info}");
        now = names(&info);
        assert!(
            possible.contains(&now),
            "round {round}, seed {seed}: {now:?} is none of {possible:?}"
        );
        // Take the paint back, so that the next undo finds a layer again.
        while server.call("document_info", json!({}))["undo_step"]["label"] == "stroke" {
            server.call("undo", json!({}));
        }
        assert_eq!(server.names(), now);
        // The empty session the new server started with must not pile up.
        assert_eq!(history::crashed_count(&root.sessions()), 0);
    }
}

#[test]
fn a_killed_server_comes_back_where_it_was() {
    torture(5, 0x5eed_0001);
}

#[test]
#[ignore = "minutes; SUMI_KILLS sets how many times"]
fn a_server_killed_many_times_always_comes_back() {
    let kills = std::env::var("SUMI_KILLS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    for seed in 1..=4u64 {
        torture(kills / 4, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        println!("seed {seed}: {} kills", kills / 4);
    }
}

/// A damaged session is recorded anew, with the undo steps of the old one.
/// Undoing them and crashing again must not make the new one unrecoverable.
#[test]
fn undoing_after_recovering_a_damaged_session_survives_the_next_crash() {
    let root = Root::new("damaged");
    let mut server = Server::start(&root);
    for name in ["a", "b", "c"] {
        server.call("add_layer", json!({"name": name}));
    }
    drop(server);
    let dir = history::crashed(&root.sessions()).pop().unwrap().dir;
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(dir.join("journal.jsonl"))
        .unwrap();
    journal.write_all(b"\xff\n{\"e\":\"undo\"}\n").unwrap();
    drop(journal);

    let mut server = Server::start(&root);
    let info = server.recover();
    assert!(info["recovery_incomplete"].is_string(), "{info}");
    let recovered = names(&info).len();
    server.call("undo", json!({}));
    server.call("undo", json!({}));
    server.call("add_layer", json!({"name": "d"}));
    let want = server.names();
    assert_eq!(want.last().unwrap(), "d");
    assert_eq!(want.len(), recovered - 1);
    // The checkpoint that makes this replayable is written in the background,
    // and the lines waiting for it follow within a second.
    std::thread::sleep(Duration::from_millis(3000));
    drop(server);
    let mut server = Server::start(&root);
    assert_eq!(names(&server.recover()), want);
}
