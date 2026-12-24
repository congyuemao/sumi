"""Start sumi-mcp and talk to it over stdio, for the scripts in this folder.

It exists so that every script gets three things right, each of which was wrong
somewhere when they all had their own copy:

- The server always runs on its own canvas. With SUMI_MCP_ATTACH in the
  environment it would connect to an open sumi window and draw into the user's
  document.
- It always keeps its recovery journal and settings in a throwaway folder.
  Starting a server also tidies the journal folder, so with the real one a mere
  smoke test could remove the user's old recovery sessions.
- No exchange waits for ever. Replies come through a reader thread with a time
  limit, and a second thread empties stderr: a child that fills that pipe while
  nobody reads it stops, and then both sides wait for each other.

The scripts run with `python -I`, which leaves their own folder out of the
import path; they add it themselves before importing this file.
"""
import json
import os
from pathlib import Path
import queue
import subprocess
import threading


class Server:
    """A running server; use it as a context manager so it is always ended."""

    def __init__(self, exe, profile, client="script", timeout=300):
        """`profile` is the folder for settings and journal; `timeout` is the
        longest wait for one reply, in seconds (a large watercolor stroke can
        take many seconds on a slow machine)."""
        profile = Path(profile)
        env = os.environ.copy()
        env.pop("SUMI_MCP_ATTACH", None)
        for name, sub in (("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local"),
                          ("SUMI_HISTORY_DIR", "history")):
            folder = profile / sub
            folder.mkdir(parents=True, exist_ok=True)
            env[name] = str(folder)
        self.timeout = timeout
        self.next_id = 0
        self.stderr = []
        self.lines = queue.Queue()
        self.proc = subprocess.Popen([str(exe)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE, env=env)
        self.readers = [threading.Thread(target=self._read_replies, daemon=True),
                        threading.Thread(target=self._read_stderr, daemon=True)]
        for reader in self.readers:
            reader.start()
        self.info = self.request("initialize", {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": client, "version": "0"},
        })
        self.notify("notifications/initialized")

    def _read_replies(self):
        for line in self.proc.stdout:
            self.lines.put(line)
        self.lines.put(None)  # the server closed its output

    def _read_stderr(self):
        for line in self.proc.stderr:
            self.stderr.append(line.decode(errors="replace"))
            del self.stderr[:-200]  # the end is what explains a failure

    def _fail(self, what):
        self.proc.kill()
        self.readers[1].join(timeout=5)
        raise SystemExit(f"{what}\n{''.join(self.stderr)}".rstrip())

    def _write(self, message):
        try:
            self.proc.stdin.write((json.dumps(message) + "\n").encode())
            self.proc.stdin.flush()
        except OSError as error:
            self._fail(f"sumi-mcp is gone: {error}")

    def notify(self, method):
        self._write({"jsonrpc": "2.0", "method": method})

    def request(self, method, params=None):
        self.next_id += 1
        message = {"jsonrpc": "2.0", "method": method, "id": self.next_id}
        if params is not None:
            message["params"] = params
        self._write(message)
        while True:
            try:
                line = self.lines.get(timeout=self.timeout)
            except queue.Empty:
                self._fail(f"{method}: no reply within {self.timeout} s")
            if line is None:
                self._fail(f"{method}: sumi-mcp closed its output")
            reply = json.loads(line)
            if reply.get("id") == self.next_id:  # skip notifications
                if "error" in reply:
                    self._fail(f"{method} failed: {reply['error']}")
                return reply["result"]

    def tool(self, tool_name, /, **args):
        """Call a tool; the script ends with its message when it fails."""
        result = self.request("tools/call", {"name": tool_name, "arguments": args})
        if result.get("isError"):
            self._fail(f"tool {tool_name}: {result['content'][0].get('text', '')[:500]}")
        return result

    def close(self, timeout=20):
        """End the server the way a client does, and require a clean exit."""
        self.proc.stdin.close()
        try:
            code = self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self._fail(f"sumi-mcp did not exit within {timeout} s after its input closed")
        if code != 0:
            self._fail(f"sumi-mcp ended with exit code {code}")

    def __enter__(self):
        return self

    def __exit__(self, kind, value, trace):
        if kind is None:
            self.close()
        elif self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=10)
