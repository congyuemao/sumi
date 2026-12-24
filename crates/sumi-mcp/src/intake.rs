//! Answers requests that are too long to be read.
//!
//! rmcp drops a line over [`DEFAULT_MAX_LINE_LENGTH`] (16 MiB) and goes on
//! with the next one. Nothing is sent back, so a client that put a large
//! picture into `png_base64` waits until its own timeout, if it has one.
//!
//! [`Intake`] sits in front of rmcp's reader and passes every byte through
//! unchanged. It only counts the bytes of each line and remembers the
//! request's `id`. After a line that rmcp is about to drop it slips in a short
//! request with the same `id` for the tool [`TOO_LONG`], which does not exist;
//! the servers answer that name with [`MESSAGE`].

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};

use rmcp::transport::async_rw::DEFAULT_MAX_LINE_LENGTH;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Not a listed tool. A client that calls it by name gets the same answer.
pub(crate) const TOO_LONG: &str = "request-too-long";
pub(crate) const MESSAGE: &str = "the request is longer than 16 MiB and was not read. Send large pictures as a file: give `path` instead of `png_base64`, and split long lists of commands or points into several calls.";

/// Longest `id` remembered; a longer one is not worth answering.
const MAX_ID: usize = 256;

pub struct Intake<T> {
    inner: T,
    /// Bytes to hand on, from `at`.
    out: Vec<u8>,
    at: usize,
    chunk: Box<[u8]>,
    /// Bytes of the current line so far, its line feed included.
    len: usize,
    scan: IdScan,
    ended: Arc<AtomicBool>,
}

impl<T> Intake<T> {
    pub fn new(inner: T) -> Self {
        Intake {
            inner,
            out: Vec::new(),
            at: 0,
            chunk: vec![0; 64 * 1024].into(),
            len: 0,
            scan: IdScan::default(),
            ended: Default::default(),
        }
    }

    /// Set once the client has closed its end.
    pub fn ended(&self) -> Arc<AtomicBool> {
        self.ended.clone()
    }
}

/// Copy `bytes` to `out`, adding the stand-in request after a dropped line.
fn pass(bytes: &[u8], out: &mut Vec<u8>, len: &mut usize, scan: &mut IdScan) {
    for part in bytes.split_inclusive(|b| *b == b'\n') {
        out.extend_from_slice(part);
        *len += part.len();
        scan.feed(part);
        if part.ends_with(b"\n") {
            // the comparison rmcp makes
            if *len > DEFAULT_MAX_LINE_LENGTH
                && let Some(id) = scan.id()
            {
                let request = serde_json::json!({
                    "jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": { "name": TOO_LONG, "arguments": {} },
                });
                out.extend_from_slice(request.to_string().as_bytes());
                out.push(b'\n');
            }
            *len = 0;
            *scan = IdScan::default();
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Intake<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let me = self.get_mut();
        if me.at == me.out.len() {
            let mut read = ReadBuf::new(&mut me.chunk);
            ready!(Pin::new(&mut me.inner).poll_read(cx, &mut read))?;
            if read.filled().is_empty() {
                me.ended.store(true, Ordering::Relaxed);
            }
            me.out.clear();
            me.at = 0;
            // nothing read is the end of the stream; so is nothing to give
            pass(read.filled(), &mut me.out, &mut me.len, &mut me.scan);
        }
        let n = buf.remaining().min(me.out.len() - me.at);
        buf.put_slice(&me.out[me.at..me.at + n]);
        me.at += n;
        Poll::Ready(Ok(()))
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Intake<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Finds the value of the top-level key `id` in one line of JSON without
/// keeping the line. The key may stand before or after the arguments, and
/// `id` also occurs inside them, so nesting and strings must be followed. On
/// anything that is not a JSON object it simply finds nothing.
#[derive(Default)]
struct IdScan {
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// Between the colon and the comma of a top-level member.
    in_value: bool,
    /// The top-level key or plain value being read, cut off at [`MAX_ID`].
    token: Vec<u8>,
    key_is_id: bool,
    id: Option<serde_json::Value>,
}

impl IdScan {
    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == b'"' {
                    self.in_string = false;
                }
                self.keep(b);
                continue;
            }
            match b {
                b'"' => {
                    self.in_string = true;
                    self.keep(b);
                }
                b'{' | b'[' => self.depth += 1,
                b'}' | b']' => {
                    if self.depth == 1 {
                        self.end_member();
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
                b':' if self.depth == 1 => {
                    self.key_is_id = self.token == b"\"id\"";
                    self.token.clear();
                    self.in_value = true;
                }
                b',' if self.depth == 1 => self.end_member(),
                b' ' | b'\t' | b'\r' | b'\n' => {}
                _ => self.keep(b),
            }
        }
    }

    fn keep(&mut self, b: u8) {
        if self.depth == 1 && self.token.len() <= MAX_ID {
            self.token.push(b);
        }
    }

    fn end_member(&mut self) {
        if self.in_value && self.key_is_id && self.token.len() <= MAX_ID {
            // a string or a number; JSON-RPC allows nothing else
            self.id = serde_json::from_slice(&self.token)
                .ok()
                .filter(|v: &serde_json::Value| v.is_string() || v.is_number());
        }
        self.in_value = false;
        self.token.clear();
    }

    fn id(&self) -> Option<&serde_json::Value> {
        self.id.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id_of(line: &str) -> Option<serde_json::Value> {
        // in pieces of every size: the scan must not depend on how the
        // stream was cut
        let found: Vec<_> = [1, 3, 1000]
            .map(|n| {
                let mut scan = IdScan::default();
                line.as_bytes().chunks(n).for_each(|c| scan.feed(c));
                scan.id
            })
            .into();
        assert!(found.windows(2).all(|w| w[0] == w[1]));
        found[0].clone()
    }

    #[test]
    fn finds_only_the_request_id() {
        for (line, id) in [
            (r#"{"id":7,"method":"x"}"#, json!(7)),
            (r#"{ "method" : "x" , "id" : "a\"b" }"#, json!("a\"b")),
            (r#"{"params":{"id":1,"b":[{"id":2}]},"id":-3}"#, json!(-3)),
            (r#"{"id":4,"params":{"text":"},\"id\":5,{"}}"#, json!(4)),
        ] {
            assert_eq!(id_of(line), Some(id), "{line}");
        }
        for line in [
            r#"{"method":"id","params":{"id":1}}"#,
            r#"[{"id":1}]"#,
            r#"{"id":null}"#,
            r#"{"id":{"id":1}}"#,
            r#""id":1"#,
            "}}}}",
            "",
        ] {
            assert_eq!(id_of(line), None, "{line}");
        }
    }

    #[test]
    fn short_lines_pass_unchanged() {
        let text = b"{\"id\":1}\n\n{\"id\":2}\npartial";
        let (mut out, mut len, mut scan) = (Vec::new(), 0, IdScan::default());
        for chunk in text.chunks(5) {
            pass(chunk, &mut out, &mut len, &mut scan);
        }
        assert_eq!(out, text);
    }
}
