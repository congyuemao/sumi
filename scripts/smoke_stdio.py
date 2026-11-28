"""Smoke-test sumi-mcp over real stdio JSON-RPC, the way an MCP client talks to it.

Usage: python -I scripts/smoke_stdio.py <path-to-sumi-mcp.exe> <output.png>
Draws a small test picture, checks the replies, writes the canvas preview.
"""
import base64
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile

# Keep diagnostic output printable on Windows pipes using a legacy code page.
sys.stdout.reconfigure(errors="backslashreplace")
exe, out_png = str(Path(sys.argv[1]).resolve()), sys.argv[2]
scratch = Path(__file__).resolve().parents[1] / "target"
scratch.mkdir(exist_ok=True)
temp = tempfile.TemporaryDirectory(prefix="smoke-", dir=scratch)
env = os.environ.copy()
env.setdefault("SUMI_HISTORY_DIR", str(Path(temp.name) / "history"))
proc = subprocess.Popen([exe], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
next_id = 0


def send(method, params=None, notify=False):
    global next_id
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None:
        msg["params"] = params
    if not notify:
        next_id += 1
        msg["id"] = next_id
    proc.stdin.write((json.dumps(msg) + "\n").encode())
    proc.stdin.flush()
    if notify:
        return None
    while True:
        line = proc.stdout.readline()
        if not line:
            raise SystemExit("server closed stdout; stderr: " + proc.stderr.read().decode(errors="replace"))
        reply = json.loads(line)
        if reply.get("id") == next_id:
            if "error" in reply:
                raise SystemExit(f"{method} failed: {reply['error']}")
            return reply["result"]


def tool(tool_name, /, **args):
    res = send("tools/call", {"name": tool_name, "arguments": args})
    if res.get("isError"):
        raise SystemExit(f"tool {tool_name} error: {res['content']}")
    return res


init = send("initialize", {
    "protocolVersion": "2025-06-18",
    "capabilities": {},
    "clientInfo": {"name": "smoke", "version": "0"},
})
send("notifications/initialized", notify=True)
print("server:", init["serverInfo"]["name"], init["serverInfo"]["version"], "protocol", init["protocolVersion"])
tools = [t["name"] for t in send("tools/list")["tools"]]
print("tools:", ", ".join(tools))

tool("new_document", width=640, height=400, background="#f4efe6")
sky = json.loads(tool("add_layer", name="wash")["content"][0]["text"])["layer"]
ink = json.loads(tool("add_layer", name="ink")["content"][0]["text"])["layer"]

# A soft airbrush wash band, then a pressure-tapered sine wave and some dots.
tool("draw_stroke", layer=sky, brush={"tool": "airbrush", "size": 120, "color": "#7fa7d9", "density": 0.5},
     points=[{"x": 0, "y": 90}, {"x": 640, "y": 90}])
wave = [{"x": 40 + i * 5.6, "y": 220 + 70 * math.sin(i / 10), "pressure": math.sin(math.pi * i / 100)}
        for i in range(101)]
tool("draw_stroke", layer=ink, brush={"size": 16, "color": "#20202a", "min_size": 0.05}, points=wave)
# (a dot is a tiny stroke: a single SAI dab alone is faint)
cmds = [{"op": "stroke", "layer": ink, "brush": {"size": 10 + 6 * k, "color": "#c0392b"},
         "points": [{"x": 120 + 100 * k, "y": 340}, {"x": 121 + 100 * k, "y": 340}]} for k in range(5)]
tool("apply_commands", commands=cmds)
tool("draw_stroke", layer=ink, brush={"tool": "eraser", "size": 40, "hardness": 1.0},
     points=[{"x": 320, "y": 160}, {"x": 320, "y": 290}])
# A watercolor stroke drags the red dots into a wash.
tool("draw_stroke", layer=ink, brush={"tool": "watercolor", "size": 40, "color": "#3a6ea5"},
     points=[{"x": 80 + i * 5, "y": 345, "pressure": 0.8} for i in range(100)])

info = json.loads(tool("document_info")["content"][0]["text"])
print("layers:", [(l["id"], l["name"], l["tiles"]) for l in info["layers"]])
card = tool("preview_brush", background="#ede4cf", bands=["#385e91", "#da9450"],
            brushes=[{"color": "#853827"}, {"tool": "watercolor", "color": "#355577"}])
assert json.loads(card["content"][0]["text"])["bands_on_all_rows"]
saved = tool("save_file", path=str(Path(temp.name) / "smoke.sai2"), verify=True)
check = json.loads(saved["content"][0]["text"])["verification"]
assert all(check[key] for key in ("count_match", "ids_match", "order_match", "names_match", "properties_match")), check
assert all(layer["pixels"]["native_15"]["max_channel_delta"] <= 1 for layer in check["layers"]), check
print("saved composite:", check["composite"])
grid_view = tool("get_canvas", max_size=640, grid=100)
assert json.loads(grid_view["content"][0]["text"])["grid"] == 100
res = tool("get_canvas", max_size=640)
img = next(c for c in res["content"] if c["type"] == "image")
open(out_png, "wb").write(base64.b64decode(img["data"]))
print("canvas written:", out_png)
proc.stdin.close()
proc.wait(timeout=10)
temp.cleanup()
