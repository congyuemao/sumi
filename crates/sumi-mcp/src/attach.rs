//! Opt-in local MCP transport. The transport never borrows an app editor:
//! tool calls are bounded messages to its UI owner, completed after commit.

use crate::SumiServer;
#[cfg(windows)]
use rmcp::ServiceExt;
use rmcp::{ErrorData, RoleServer, ServerHandler, model::*, service::RequestContext};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

/// AI clients one window serves at once. Calls still run one at a time.
pub const MAX_CLIENTS: usize = 4;

pub type Reply = Result<CallToolResponse, ErrorData>;

pub fn error(message: impl Into<String>) -> Reply {
    Ok(CallToolResult::error(vec![ContentBlock::text(message.into())]).into())
}

pub struct Request {
    /// Which connection sent the call (1, 2, …; never reused while the window listens).
    pub client: u64,
    pub params: CallToolRequestParams,
    pub context: RequestContext<RoleServer>,
    pub reply: oneshot::Sender<Reply>,
}

#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code, reason = "only Windows can attach"))]
struct Bridge {
    client: u64,
    requests: mpsc::Sender<Request>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        let instructions = crate::instructions::INSTRUCTIONS.replace(
            "The server holds one canvas (1024x1024 white at start).",
            "ATTACHED to the running sumi window's active document. The user may switch tabs or edit between calls, and other AI clients may be connected to the same window (calls run one at a time; a call waits while another runs); call document_info before drawing. new_document and open_file open new tabs. The user watches each command live; editing is locked during a call, but view controls stay available. Stop (停止) or Esc keeps completed commands and pauses the connection. When stopped, wait for the user's instructions; new calls are rejected until the user clicks Continue (继续). Agent undo/redo and checkpoint restore stop before user history steps. scratch_paint and scratch_pick share the current scratch page. set_reference can open a reference window or adopt an existing one by its id from window_state.references. window_state lists tools, swatches and references. Use brush.base window, window:<name> or window:#<uid> with window foreground by default. Painting updates foreground. set_window_colors and set_window_swatches edit the window."
        );
        SumiServer::new().get_info().with_instructions(instructions)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut tools = SumiServer::router(true).list_all();
        tools.retain(|tool| tool.name != "recover_session");
        for tool in &mut tools {
            let note = match tool.name.as_ref() {
                "scratch_paint" => {
                    "Paints the window's current scratch page in pad pixels, one local undo step per call. clear, size and background are refused. Returns pad dimensions."
                }
                "scratch_pick" => {
                    "Samples the window's current scratch page in pad pixels and returns its dimensions."
                }
                "set_reference" => {
                    "path opens an AI-owned reference window. window adopts an open reference by index without opening another. clear closes only the AI-owned window."
                }
                "compare_view" | "pick_color" => {
                    "The MCP reference can be an image adopted from a reference window."
                }
                "draw_stroke" | "apply_commands" | "pen_stroke" | "pen_path" => {
                    "The last retained color-painting stroke on the canvas sets window foreground."
                }
                _ => "",
            };
            let brush = crate::window::accepts_brush(tool.name.as_ref());
            if !note.is_empty() || brush {
                let mut desc = tool.description.as_deref().unwrap_or_default().to_owned();
                if !note.is_empty() {
                    desc.push(' ');
                    desc.push_str(note);
                }
                if brush {
                    desc.push_str(" In attach mode brush.base accepts window, window:<name> or window:#<uid>; window foreground supplies the default color. Sibling fields override.");
                    if let Some(props) = Arc::make_mut(&mut tool.input_schema)
                        .get_mut("$defs")
                        .and_then(|defs| defs.get_mut("BrushParams"))
                        .and_then(|b| b.get_mut("properties"))
                        .and_then(|p| p.as_object_mut())
                    {
                        props.insert("base".into(), serde_json::json!({"type":"string","description":"window, window:<name> or window:#<uid>"}));
                    }
                }
                tool.description = Some(desc.into());
            }
            if matches!(tool.name.as_ref(), "new_document" | "open_file") {
                tool.description = tool.description.take().map(|s| {
                    s.replace(
                        "replacing the current one (this cannot be undone)",
                        "opening a new tab in the window",
                    )
                    .replace(
                        "replacing the current canvas (not undoable)",
                        "opening a new tab in the window",
                    )
                    .into()
                });
            }
        }
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        params: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Reply {
        if params.name == crate::intake::TOO_LONG {
            return error(crate::intake::MESSAGE);
        }
        if params.name == "recover_session" {
            return error("Use the window's recovery dialog in attach mode");
        }
        let (reply, receive) = oneshot::channel();
        let ct = context.ct.clone();
        let request = Request {
            client: self.client,
            params,
            context,
            reply,
        };
        // The queue holds a few calls; the ones after them wait here, in
        // order, as the instructions promise. A client that gives up or
        // leaves takes its waiting calls along.
        let sent = tokio::select! {
            biased;
            () = ct.cancelled() => return error("cancelled before it started"),
            sent = self.requests.send(request) => sent,
        };
        if sent.is_err() {
            return error("sumi window is disconnected; retry when it is ready");
        }
        (self.wake)();
        receive
            .await
            .unwrap_or_else(|_| error("sumi AI connection was disabled or the window closed"))
    }
}

/// Why no further client can connect at the moment.
type Problem = Arc<Mutex<Option<String>>>;

pub struct Host {
    pub requests: mpsc::Receiver<Request>,
    clients: Arc<Mutex<Vec<u64>>>,
    problem: Problem,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Host {
    pub fn connected(&self) -> bool {
        !self.clients().is_empty()
    }

    /// Connected clients, oldest first.
    pub fn clients(&self) -> Vec<u64> {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Why no further client can connect just now; the host keeps trying.
    pub fn problem(&self) -> Option<String> {
        self.problem
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The caller supplies a namespace only for isolated self-tests.
    #[cfg(windows)]
    pub fn start(
        namespace: Option<&str>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let endpoint = pipe::endpoint(namespace)?;
        let (requests, receive) = mpsc::channel(8);
        let clients = Arc::new(Mutex::new(Vec::new()));
        let live = clients.clone();
        let problem = Problem::default();
        let trouble = problem.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let bridge = Bridge {
            client: 0,
            requests,
            wake: wake.clone(),
        };
        let (stop, stopped) = oneshot::channel();
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let run = || -> std::io::Result<()> {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                rt.block_on(async {
                    let mut listener = pipe::listen(&endpoint, true)?;
                    let _ = ready.send(Ok(()));
                    let freed = Arc::new(tokio::sync::Notify::new());
                    tokio::select! {
                        _ = stopped => {},
                        _ = async {
                            // An instance stays open, connected or waiting, so a
                            // second window cannot take the endpoint (except for a
                            // moment if every client of a full window leaves at once).
                            let listen = || pipe::listen(&endpoint, false);
                            let mut client = 0u64;
                            loop {
                                client += 1;
                                if listener.connect().await.is_err() {
                                    // A client gave up before it was accepted.
                                    drop(listener);
                                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                                    listener = next_instance(listen, &freed, &trouble).await;
                                    continue;
                                }
                                live.lock().unwrap_or_else(|e| e.into_inner()).push(client);
                                wake();
                                let bridge = Bridge { client, ..bridge.clone() };
                                let (left, free, woke) = (live.clone(), freed.clone(), wake.clone());
                                let conn = crate::intake::Intake::new(pipe::PipeIo(Arc::new(listener)));
                                tokio::spawn(async move {
                                    if let Ok(service) = bridge.serve(conn).await {
                                        let _ = service.waiting().await;
                                    }
                                    left.lock().unwrap_or_else(|e| e.into_inner()).retain(|c| *c != client);
                                    free.notify_one();
                                    woke();
                                });
                                listener = next_instance(listen, &freed, &trouble).await;
                            }
                        } => {},
                    }
                    live.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    wake();
                    Ok(())
                })
            };
            if let Err(e) = run() {
                let _ = ready.send(Err(e));
            }
        });
        match started.recv().map_err(std::io::Error::other)? {
            Ok(()) => Ok(Self {
                requests: receive,
                clients,
                problem,
                stop: Some(stop),
                thread: Some(thread),
            }),
            Err(e) => {
                let _ = thread.join();
                Err(e)
            }
        }
    }

    #[cfg(not(windows))]
    pub fn start(_: Option<&str>, _: impl Fn() + Send + Sync + 'static) -> std::io::Result<Self> {
        Err(std::io::Error::other(
            "MCP attachment currently requires Windows",
        ))
    }
}

/// How long to wait before trying again to listen.
#[cfg(windows)]
const RETRY: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 5 } else { 1000 });

/// The next waiting instance; while every slot is connected, waits for one to
/// free. Any other failure is noted in `problem` and tried again: returning
/// it would end the host's runtime and with it every connected client.
#[cfg(windows)]
async fn next_instance<T>(
    mut listen: impl FnMut() -> std::io::Result<T>,
    freed: &tokio::sync::Notify,
    problem: &Problem,
) -> T {
    let note = |text| *problem.lock().unwrap_or_else(|e| e.into_inner()) = text;
    loop {
        match listen() {
            Ok(instance) => {
                note(None);
                return instance;
            }
            Err(e) if pipe::busy(&e) => freed.notified().await,
            Err(e) => {
                note(Some(e.to_string()));
                tokio::time::sleep(RETRY).await;
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Bidirectional byte relay; protocol parsing stays in rmcp in the window.
pub async fn relay<A, B>(mut client: A, mut window: B) -> std::io::Result<()>
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{copy, split};
    let (mut cr, mut cw) = split(&mut client);
    let (mut wr, mut ww) = split(&mut window);
    // Either EOF ends the session, including stdin closing while the app
    // is idle. Waiting for both directions would leave the pipe occupied.
    tokio::select! {
        result = copy(&mut cr, &mut ww) => result.map(|_| ()),
        result = copy(&mut wr, &mut cw) => result.map(|_| ()),
    }
}

#[cfg(windows)]
mod pipe;
#[cfg(windows)]
pub use pipe::{connect, connect_waiting};

pub async fn stdio() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let window = connect_waiting(None).await.map_err(|e| {
            if pipe::busy(&e) {
                anyhow::anyhow!("cannot attach to sumi: {MAX_CLIENTS} AI clients are already connected to the window. Close one of them and retry; no private canvas was started.")
            } else {
                anyhow::anyhow!("cannot attach to sumi: {e}. Open sumi and enable Others → Allow AI Connections (MCP) (Chinese interface: 其他 → 允许 AI 连接（MCP）). Only one sumi window per user accepts AI connections; no private canvas was started.")
            }
        })?;
        eprintln!("sumi-mcp attached to the running sumi window");
        // Tokio's stdio halves are separate handles.
        let (relay_io, stdio_io) = tokio::io::duplex(64 * 1024);
        let (mut read, mut write) = tokio::io::split(stdio_io);
        let mut stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        tokio::select! {
            r = relay(relay_io, window) => r?,
            r = tokio::io::copy(&mut stdin, &mut write) => { r?; },
            r = tokio::io::copy(&mut read, &mut stdout) => { r?; },
        }
        Ok(())
    }
    #[cfg(not(windows))]
    anyhow::bail!("--attach currently requires Windows; no private canvas was started")
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// UC-11: failing to listen once must not end the connections there are,
    /// and the window can say what is wrong until it works again.
    #[tokio::test]
    async fn a_failed_listener_is_noted_and_tried_again() {
        let problem = Problem::default();
        let freed = tokio::sync::Notify::new();
        let mut seen = Vec::new();
        let mut tries = 0;
        let got = next_instance(
            || {
                seen.push(problem.lock().unwrap().is_some());
                tries += 1;
                if tries < 4 {
                    Err(std::io::Error::other("access denied"))
                } else {
                    Ok(tries)
                }
            },
            &freed,
            &problem,
        )
        .await;
        assert_eq!(got, 4);
        assert_eq!(seen, [false, true, true, true]);
        assert_eq!(*problem.lock().unwrap(), None);
    }
}
