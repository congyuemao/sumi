"""Smoke-test sumi-mcp over real stdio JSON-RPC, the way an MCP client talks to it.

Usage: python -I scripts/smoke_stdio.py <path-to-sumi-mcp.exe> <output.png>
Draws a small test picture, checks the replies, writes the canvas preview.
"""
import base64
import json
import math
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))  # left out by python -I
from mcp_stdio import Server  # noqa: E402

# Keep diagnostic output printable on Windows pipes using a legacy code page.
sys.stdout.reconfigure(errors="backslashreplace")
exe, out_png = str(Path(sys.argv[1]).resolve()), sys.argv[2]
scratch = Path(__file__).resolve().parents[1] / "target"
scratch.mkdir(exist_ok=True)
temp = tempfile.TemporaryDirectory(prefix="smoke-", dir=scratch)
server = Server(exe, temp.name, client="smoke", timeout=120)


def tool(tool_name, /, **args):
    return server.tool(tool_name, **args)


init = server.info
print("server:", init["serverInfo"]["name"], init["serverInfo"]["version"], "protocol", init["protocolVersion"])
tools = [t["name"] for t in server.request("tools/list")["tools"]]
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
server.close(timeout=10)
temp.cleanup()
