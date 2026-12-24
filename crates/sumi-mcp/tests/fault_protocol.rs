//! Faults on the wire, against the real `sumi-mcp` program: requests that
//! are not JSON, too long, cancelled or abandoned, and calls sent together.
//! Every process gets its own temporary profile, so nothing here reads or
//! writes the user's settings, recovery files or brush presets.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
    /// While set, nothing more is read from the program.
    deaf: Arc<AtomicBool>,
    dir: std::path::PathBuf,
}

impl Server {
    fn start() -> Server {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sumi-fault-wire-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_sumi-mcp"))
            .env("SUMI_HISTORY_DIR", dir.join("history"))
            .env("APPDATA", dir.join("roaming"))
            .env("LOCALAPPDATA", dir.join("local"))
            .env("SUMI_MCP_PRESETS", dir.join("presets.json"))
            .env_remove("SUMI_MCP_ATTACH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        let deaf = Arc::new(AtomicBool::new(false));
        let ears = deaf.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    return;
                }
                while ears.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        let mut s = Server {
            stdin: child.stdin.take(),
            child,
            lines,
            deaf,
            dir,
        };
        s.send(&json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fault","version":"1"}}}));
        assert_eq!(s.reply(30)["id"], "init");
        s.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        s
    }

    fn write(&mut self, bytes: &[u8]) {
        let pipe = self.stdin.as_mut().unwrap();
        pipe.write_all(bytes).unwrap();
        pipe.flush().unwrap();
    }

    fn send(&mut self, v: &Value) {
        self.write(format!("{v}\n").as_bytes());
    }

    fn call(&mut self, id: u64, tool: &str, args: Value) {
        self.send(&request(id, tool, args));
    }

    fn reply(&self, seconds: u64) -> Value {
        self.lines
            .recv_timeout(Duration::from_secs(seconds))
            .expect("an answer")
    }

    /// Close the pipe as a vanished client does; how long the program lived on.
    fn hang_up(&mut self, limit: Duration) -> Duration {
        self.stdin = None;
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < limit,
                "still running after its client left"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        start.elapsed()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Seconds to wait where one heavy command has to end first; far less than
/// [`long_call`] takes as a whole.
const PATIENCE: u64 = 120;

fn request(id: u64, tool: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":args}})
}

fn body(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"].as_str();
    serde_json::from_str(text.unwrap_or_else(|| panic!("{reply}"))).unwrap()
}

/// Commands that together take several minutes on any machine.
fn long_call(layer: &Value) -> Value {
    let blur = json!({"op":"gaussian_blur","layer":layer,"radius":60});
    json!({"commands": vec![blur; 5000]})
}

fn big_canvas(s: &mut Server) -> Value {
    s.call(1, "new_document", json!({"width":1500,"height":1500}));
    let layer = body(&s.reply(30))["layers"][0]["id"].clone();
    s.call(2, "fill_layer", json!({"layer":layer,"color":"#204060"}));
    s.reply(30);
    layer
}

#[test]
fn broken_lines_do_not_stop_the_server() {
    let mut s = Server::start();
    for line in [
        &b"\n"[..],
        b"{\n",
        b"\xff\xfe\x00\n",
        b"[]\n",
        b"{}\n",
        b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"no/such\"}\n",
        b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":99}}\n",
    ] {
        s.write(line);
    }
    let split = format!("{}\r\n", request(50, "document_info", json!({})));
    let (a, b) = split.split_at(40);
    s.write(a.as_bytes());
    std::thread::sleep(Duration::from_millis(50));
    s.write(b.as_bytes());
    while s.reply(20)["id"] != 50 {}
    s.write(b"{\"jsonrpc\":\"2.0\",\"id\":8,\"meth");
    s.hang_up(Duration::from_secs(20));
}

/// FM-06: the transport drops lines over 16 MiB without a word, so a client
/// that sent a large picture inline waited for ever.
#[test]
fn a_request_that_is_too_long_is_answered() {
    let mut s = Server::start();
    let data = "A".repeat(17 << 20);
    // the id may come before or after the arguments, and look-alikes inside
    // them are not the id
    s.write(b"{\"jsonrpc\":\"2.0\",\"id\":31,\"method\":\"tools/call\",\"params\":{\"name\":\"place_image\",\"arguments\":{\"id\":9,\"png_base64\":\"");
    s.write(data.as_bytes());
    s.write(b"\"}}}\n");
    let r = s.reply(20);
    assert_eq!(
        (&r["id"], &r["result"]["isError"]),
        (&json!(31), &json!(true)),
        "{r}"
    );
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("path"), "{text}");
    s.write(b"{\"method\":\"tools/call\",\"params\":{\"name\":\"\\\"id\\\":5,\",\"arguments\":{\"png_base64\":\"");
    s.write(data.as_bytes());
    s.write(b"\"}},\"jsonrpc\":\"2.0\",\"id\":\"x-1\"}\n");
    assert_eq!(s.reply(20)["id"], "x-1");
    s.call(32, "document_info", json!({}));
    assert_eq!(s.reply(20)["id"], 32);
}

/// UC-05: the calls of one client run in the order they were sent, also
/// when it does not wait for the replies. The replies themselves carry ids
/// and may overtake each other.
#[test]
fn calls_sent_together_run_in_order() {
    let mut s = Server::start();
    for round in 0..8u64 {
        s.call(1, "new_document", json!({"width":64,"height":64}));
        s.reply(30);
        let names: Vec<_> = (0..40).map(|i| format!("{round}-{i}")).collect();
        let all: String = names
            .iter()
            .zip(100..)
            .map(|(name, id)| format!("{}\n", request(id, "add_layer", json!({"name":name}))))
            .collect();
        s.write(all.as_bytes());
        names.iter().for_each(|_| drop(s.reply(30)));
        s.call(9, "document_info", json!({}));
        let info = body(&s.reply(30));
        let layers = info["layers"].as_array().unwrap();
        let got: Vec<_> = layers[1..]
            .iter()
            .map(|l| l["name"].as_str().unwrap())
            .collect();
        assert_eq!(got, names);
    }
}

/// UC-12: a cancelled call stops after the command it is at, keeps what it
/// did as one undo step, and the server answers other requests meanwhile.
#[test]
fn a_cancelled_call_stops() {
    let mut s = Server::start();
    let layer = big_canvas(&mut s);
    s.call(3, "apply_commands", long_call(&layer));
    std::thread::sleep(Duration::from_millis(600));
    s.send(&json!({"jsonrpc":"2.0","id":4,"method":"ping"}));
    assert_eq!(s.reply(5)["id"], 4, "ping during a call");
    // a call waiting behind it can be cancelled too
    s.call(5, "add_layer", json!({}));
    for id in [5, 3] {
        s.send(
            &json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}),
        );
    }
    s.call(6, "document_info", json!({}));
    // Waits for the blur that is running. Its worker threads have a low
    // priority: on a machine busy with builds one blur can take very long.
    let info = s.reply(PATIENCE);
    assert_eq!(info["id"], 6);
    let info = body(&info);
    assert_eq!(info["layers"].as_array().unwrap().len(), 1);
    s.call(7, "undo", json!({}));
    let undone = body(&s.reply(PATIENCE))["history"]
        .as_array()
        .unwrap()
        .len();
    assert!((1..5000).contains(&undone), "{undone} commands ran");
}

/// UC-12: the program ends soon after its client is gone.
#[test]
fn a_vanished_client_ends_the_program() {
    let mut s = Server::start();
    let layer = big_canvas(&mut s);
    s.call(3, "apply_commands", long_call(&layer));
    std::thread::sleep(Duration::from_millis(300));
    // rmcp gives running calls 5 s to finish before it cancels them
    s.hang_up(Duration::from_secs(PATIENCE));
}

/// FM-08: a client that ends by closing the pipe to the program, and does not
/// empty the one from it, must not keep the program alive.
#[test]
fn a_client_that_stopped_reading_can_leave() {
    let mut s = Server::start();
    s.deaf.store(true, Ordering::Relaxed);
    // about 130 KiB each, more than any pipe buffer
    for id in 10..20 {
        s.send(&json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}));
    }
    s.hang_up(Duration::from_secs(20));
}
