"""The picture at the top of the README, painted stroke by stroke through
sumi's MCP server (standalone mode, over stdio).

    python -I scripts/paint_readme.py <sumi-mcp.exe> <output folder> [stage] [--frames]

Every mark is a real brush stroke from sumi's engine (watercolor, brush,
pencil, airbrush and eraser with round tips); no picture is pasted in. The
server runs with a fresh, throw-away profile in the output folder, so only
sumi's own materials could be used, and this picture uses none of them.
`stage` 3 paints only the sun and the hills, 6 everything; both write
stage<N>.png. Without it the result is stage99.png plus sumi-ink.sai2.
`--frames` also exports frames/NNNN.png as the strokes go down (a few per
batch, so big washes show one by one); scripts/make_demo_gif.py turns them
into the README animation. The finished picture is the same either way.
"""
import json
import math
import os
import random
import subprocess
import sys
from pathlib import Path

frames = "--frames" in sys.argv
argv = [a for a in sys.argv if a != "--frames"]
exe, out = str(Path(argv[1]).resolve()), Path(argv[2]).resolve()
stage = int(argv[3]) if len(argv) > 3 else 99
out.mkdir(parents=True, exist_ok=True)
env = os.environ.copy()
for k, sub in (("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local")):
    env[k] = str(out / "profile" / sub)
    Path(env[k]).mkdir(parents=True, exist_ok=True)
env["SUMI_HISTORY_DIR"] = str(out / "profile" / "history")
proc = subprocess.Popen([exe], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                        stderr=subprocess.DEVNULL, env=env)
nid = 0


def send(method, params=None, notify=False):
    global nid
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None:
        msg["params"] = params
    if not notify:
        nid += 1
        msg["id"] = nid
    proc.stdin.write((json.dumps(msg) + "\n").encode())
    proc.stdin.flush()
    if notify:
        return None
    while True:
        line = proc.stdout.readline()
        if not line:
            raise SystemExit("server closed")
        r = json.loads(line)
        if r.get("id") == nid:
            if "error" in r:
                raise SystemExit(f"{method}: {r['error']}")
            return r["result"]


def tool(tool_name, /, **args):
    r = send("tools/call", {"name": tool_name, "arguments": args})
    if r.get("isError"):
        raise SystemExit(f"{tool_name}: {r['content'][0].get('text', '')[:500]}")
    txt = r["content"][0].get("text", "{}")
    try:
        return json.loads(txt)
    except ValueError:
        return txt


frame_no = 0


def apply(cmds, brushes=None):
    global frame_no
    # Every command is one stroke; how they are batched does not change the picture.
    step = 150 if not frames else max(1, math.ceil(len(cmds) / min(8, len(cmds))))
    for i in range(0, len(cmds), step):
        tool("apply_commands", commands=cmds[i:i + step], brushes=brushes or {})
        if frames:
            frame_no += 1
            (out / "frames").mkdir(exist_ok=True)
            tool("export_png", path=str(out / "frames" / f"{frame_no:04d}.png"))


send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "readme-painter", "version": "0"}})
send("notifications/initialized", notify=True)

rnd = random.Random(20261129)
W, H = 1600, 900
tool("new_document", width=W, height=H, background="#f3eee2")
info = tool("document_info")
base = info["layers"][0]["id"]


def layer(name):
    return tool("add_layer", name=name)["layer"]


def pts(seq):
    return [{"x": round(x, 1), "y": round(y, 1), "pressure": round(p, 3)} for x, y, p in seq]


def ridge_y(ridge, x):
    for (x0, y0), (x1, y1) in zip(ridge, ridge[1:]):
        if x0 <= x <= x1:
            return y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    return None


def smooth(ridge, step=12):
    """Points along a ridge every `step` px with a little wobble."""
    xs = range(int(ridge[0][0]), int(ridge[-1][0]) + 1, step)
    return [(x, ridge_y(ridge, x) + rnd.uniform(-2, 2)) for x in xs]


def ridge_strokes(L, ridge, color, size, density, passes, drop, brush="wash"):
    """Wash strokes along a ridge, each pass lower, wider and paler."""
    cmds = []
    for k in range(passes):
        line = [(x, y + k * drop) for x, y in smooth(ridge)]
        n = len(line)
        seq = []
        for i, (x, y) in enumerate(line):
            t = i / max(1, n - 1)
            p = (0.08 + 0.92 * math.sin(math.pi * t) ** 0.45) * (0.85 + 0.15 * math.sin(i * 0.7))
            seq.append((x, y, p))
        cmds.append({"op": "stroke", "layer": L, "points": pts(seq),
                     "brush": {"base": brush, "color": color, "size": size * (1 + 0.35 * k),
                               "density": density * (0.75 ** k)}})
    return cmds


def slope_strokes(L, ridge, peaks, color, size, density, every=(10, 18), length=(90, 180), drop=(4, 4)):
    """Dry strokes running down the slopes from the ridge, fading out."""
    cmds = []
    x = ridge[0][0]
    while x < ridge[-1][0]:
        y = ridge_y(ridge, x)
        peak = min(peaks, key=lambda p: abs(p - x))
        lean = -1 if x < peak else 1
        ln = rnd.uniform(*length)
        d0 = rnd.uniform(*drop)
        seq = []
        for i in range(6):
            t = i / 5
            seq.append((x + lean * t * ln * rnd.uniform(0.25, 0.45) + rnd.uniform(-3, 3),
                        y + d0 + t * ln, max(0.04, (1 - t) ** 1.4)))
        cmds.append({"op": "stroke", "layer": L, "points": pts(seq),
                     "brush": {"base": "dry", "color": color, "size": size * rnd.uniform(0.7, 1.2),
                               "density": density * rnd.uniform(0.6, 1.0)}})
        x += rnd.uniform(*every)
    return cmds


BRUSHES = {
    "wash": {"tool": "watercolor", "size": 60, "color": "#9aa2a6", "density": 0.5,
             "blending": 0.25, "dilution": 0.15, "persistence": 0.6, "hardness": 0,
             "size_by_pressure": True, "min_size": 0.45, "density_by_pressure": True,
             "min_density": 0.3, "blend_by_pressure": False},
    "dry": {"tool": "brush", "size": 14, "color": "#555c60", "density": 0.35,
            "blending": 0.2, "dilution": 0.0, "persistence": 0.3, "hardness": 0.5,
            "size_by_pressure": True, "min_size": 0.15, "density_by_pressure": True,
            "min_density": 0.2, "blend_by_pressure": False},
    "ink": {"tool": "brush", "size": 10, "color": "#1d2224", "density": 0.9,
            "blending": 0.1, "dilution": 0.0, "persistence": 0.2, "hardness": 0.75,
            "size_by_pressure": True, "min_size": 0.05, "density_by_pressure": True,
            "min_density": 0.5, "blend_by_pressure": False},
    "soft": {"tool": "airbrush", "size": 120, "color": "#c8473b", "density": 0.5,
             "hardness": 0, "size_by_pressure": False, "density_by_pressure": True,
             "min_density": 0.2},
    "mist": {"tool": "eraser", "size": 200, "density": 0.35, "hardness": 0,
             "size_by_pressure": False, "density_by_pressure": True, "min_density": 0.1},
}

# ---------------------------------------------------------------- 1 sun
tool("set_layer", layer=base, name="sun")
sun_c, sun_r = (1205, 185), 74
cmds = []
for ring in range(7):
    r = sun_r * (1 - ring / 7.5)
    seq = []
    a0 = rnd.uniform(0, math.tau)
    for i in range(37):
        a = a0 + math.tau * i / 36
        rr = r + rnd.uniform(-2, 2)
        seq.append((sun_c[0] + rr * math.cos(a), sun_c[1] + rr * math.sin(a), 0.8))
    cmds.append({"op": "stroke", "layer": base, "points": pts(seq),
                 "brush": {"base": "wash", "tool": "brush", "color": "#c9463a", "size": 30,
                           "density": 0.85, "hardness": 0.5, "blending": 0.15}})
# the middle the rings leave light
for i in range(3):
    a = rnd.uniform(0, math.tau)
    cmds.append({"op": "stroke", "layer": base,
                 "points": pts([(sun_c[0] + 14 * math.cos(a), sun_c[1] + 14 * math.sin(a), 1),
                                (sun_c[0] - 14 * math.cos(a), sun_c[1] - 14 * math.sin(a), 1)]),
                 "brush": {"tool": "pencil", "color": "#c9463a", "size": 34, "density": 0.35,
                           "hardness": 0, "size_by_pressure": False}})
apply(cmds, BRUSHES)

# ---------------------------------------------------------------- 2 far hills
if stage >= 2:
    far = layer("far hills")
    far_ridge = [(-30, 470), (80, 440), (160, 448), (250, 405), (330, 418), (420, 372), (500, 392),
                 (580, 385), (660, 425), (760, 418), (850, 395), (950, 352), (1030, 338), (1110, 370),
                 (1200, 362), (1290, 398), (1380, 388), (1480, 418), (1630, 405)]
    apply(ridge_strokes(far, far_ridge, "#a3aaad", 64, 0.5, 4, 28), BRUSHES)
    apply(slope_strokes(far, far_ridge, [420, 1030, 1380], "#a9afb1", 22, 0.18,
                        every=(14, 24), length=(60, 120)), BRUSHES)

# ---------------------------------------------------------------- 3 middle hills
if stage >= 3:
    mid = layer("middle hills")
    left = [(-30, 565), (70, 522), (150, 470), (210, 410), (250, 352), (275, 336), (305, 360),
            (345, 415), (385, 440), (435, 418), (480, 386), (520, 398), (575, 450), (660, 505),
            (780, 548), (900, 578)]
    right = [(1060, 612), (1180, 575), (1270, 535), (1340, 490), (1395, 448), (1425, 432),
             (1460, 455), (1510, 490), (1570, 520), (1630, 536)]
    for ridge, peaks, col in ((left, [275, 480], "#5b6468"), (right, [1425], "#677074")):
        apply(ridge_strokes(mid, ridge, col, 46, 0.65, 6, 26), BRUSHES)
        apply(slope_strokes(mid, ridge, peaks, col, 18, 0.28, length=(60, 130)), BRUSHES)
        apply(slope_strokes(mid, ridge, peaks, "#3f474b", 8, 0.3, every=(18, 34),
                            length=(22, 60)), BRUSHES)
    # mist at the feet of the middle hills
    mist = []
    for y in (700, 740, 780):
        seq = [(x, y + 18 * math.sin(x / 170 + y), 0.4 + 0.6 * math.sin(math.pi * x / W) ** 2)
               for x in range(-60, W + 80, 40)]
        mist.append({"op": "stroke", "layer": mid, "points": pts(seq), "brush": {"base": "mist"}})
    # where the two ranges end in the middle, let them dissolve
    for line in (((900, 540, 0.5), (905, 640, 1.0), (915, 760, 1.0)),
                 ((870, 600, 0.6), (930, 700, 1.0)),
                 ((1058, 560, 0.5), (1052, 660, 1.0), (1040, 780, 1.0)),
                 ((1090, 620, 0.6), (1030, 720, 1.0))):
        mist.append({"op": "stroke", "layer": mid, "points": pts(line),
                     "brush": {"base": "mist", "size": 150, "density": 0.85}})
    apply(mist, BRUSHES)

if stage < 4:
    tool("export_png", path=str(out / f"stage{stage}.png"))
    proc.terminate()
    sys.exit(0)

# ---------------------------------------------------------------- 4 near hill
near = layer("near hill")
near_ridge = [(-30, 705), (60, 668), (140, 646), (220, 650), (300, 676), (380, 712), (470, 748),
              (570, 786), (680, 826), (790, 868), (880, 920)]
cmds = []
for k in range(12):
    line = [(x, y + k * 26) for x, y in smooth(near_ridge, 10)]
    seq = [(x, y, 0.6 + 0.4 * math.sin(math.pi * i / max(1, len(line) - 1)))
           for i, (x, y) in enumerate(line)]
    cmds.append({"op": "stroke", "layer": near, "points": pts(seq),
                 "brush": {"base": "wash", "color": "#2c3134" if k < 3 else "#3a4044",
                           "size": 60, "density": 0.85 if k < 3 else 0.7}})
apply(cmds, BRUSHES)
outline = [(x, y - 4, 0.35 + 0.65 * abs(math.sin(x / 90))) for x, y in smooth(near_ridge, 8)]
apply([{"op": "stroke", "layer": near, "points": pts(outline),
        "brush": {"base": "dry", "color": "#16191b", "size": 16, "density": 0.75}}], BRUSHES)
apply(slope_strokes(near, near_ridge, [160], "#15191b", 9, 0.4, every=(24, 48),
                    length=(30, 80), drop=(6, 90)), BRUSHES)
apply(slope_strokes(near, near_ridge, [160], "#23292b", 22, 0.25, every=(30, 60),
                    length=(60, 140), drop=(20, 160)), BRUSHES)

# ---------------------------------------------------------------- 5 pine
if stage >= 5:
    pine = layer("pine")
    root = (250, 660)
    top = (395, 330)
    trunk = []
    for i in range(26):
        t = i / 25
        x = root[0] + (top[0] - root[0]) * t + 38 * math.sin(t * 3.6)
        y = root[1] + (top[1] - root[1]) * t
        trunk.append((x, y, 1 - 0.85 * t))
    cmds = [{"op": "stroke", "layer": pine, "points": pts(trunk),
             "brush": {"base": "ink", "size": 38, "min_size": 0.2}},
            {"op": "stroke", "layer": pine, "points": pts([(x + 7, y, p * 0.8) for x, y, p in trunk]),
             "brush": {"base": "dry", "color": "#3a4245", "size": 16, "density": 0.5}}]
    # bark marks
    for i in range(14):
        t = rnd.uniform(0.05, 0.8)
        x, y, _ = trunk[int(t * 25)]
        cmds.append({"op": "stroke", "layer": pine,
                     "points": pts([(x - 6, y - 4, 0.6), (x + 5, y + 3, 0.2)]),
                     "brush": {"base": "ink", "size": 6, "color": "#0e1112"}})
    # branches with needle clusters
    branches = [(0.45, 1, 150, -0.25), (0.6, -1, 120, -0.35), (0.72, 1, 170, -0.15),
                (0.84, -1, 100, -0.3), (0.95, 1, 120, -0.1), (0.35, -1, 90, -0.2)]
    clusters = []
    for t, side, ln, rise in branches:
        x0, y0, _ = trunk[int(t * 25)]
        seq = []
        for i in range(8):
            u = i / 7
            seq.append((x0 + side * ln * u, y0 + rise * ln * u - 18 * math.sin(math.pi * u), 0.8 * (1 - u) + 0.1))
        cmds.append({"op": "stroke", "layer": pine, "points": pts(seq),
                     "brush": {"base": "ink", "size": 16, "min_size": 0.15}})
        for u in (0.45, 0.75, 1.0):
            clusters.append((x0 + side * ln * u, y0 + rise * ln * u - 18 * math.sin(math.pi * u) - 6))
    clusters.append((top[0] + 5, top[1] - 8))
    apply(cmds, BRUSHES)
    needles = []
    for cx, cy in clusters:
        # a dark wash cushion first, then radiating needles
        needles.append({"op": "stroke", "layer": pine,
                        "points": pts([(cx - 38, cy + 6, 0.5), (cx, cy - 4, 1), (cx + 38, cy + 6, 0.5)]),
                        "brush": {"base": "wash", "color": "#2b3a35", "size": 34, "density": 0.55}})
        for j in range(26):
            a = math.pi + math.pi * j / 25 + rnd.uniform(-0.08, 0.08)
            ln = rnd.uniform(18, 34)
            sx, sy = cx + rnd.uniform(-10, 10), cy + rnd.uniform(-3, 5)
            needles.append({"op": "stroke", "layer": pine,
                            "points": pts([(sx, sy, 0.9), (sx + ln * math.cos(a), sy + ln * math.sin(a) * 0.55, 0.05)]),
                            "brush": {"base": "ink", "size": 4, "color": "#121816"}})
    apply(needles, BRUSHES)

# ---------------------------------------------------------------- 6 birds and seal
if stage >= 6:
    birds = layer("birds")
    cmds = []
    for bx, by, s in ((880, 250, 1.0), (930, 228, 0.8), (965, 262, 0.65)):
        wing_l = [(bx - 26 * s, by - 6 * s, 0.1), (bx - 12 * s, by - 10 * s, 0.7), (bx, by, 1)]
        wing_r = [(bx, by, 1), (bx + 10 * s, by - 12 * s, 0.7), (bx + 24 * s, by - 9 * s, 0.1)]
        for w in (wing_l, wing_r):
            cmds.append({"op": "stroke", "layer": birds, "points": pts(w),
                         "brush": {"base": "ink", "size": 6 * s + 1}})
    apply(cmds, BRUSHES)
    seal = layer("seal")
    sx, sy, sz = 1436, 700, 74
    cmds = []
    for i in range(12):
        y = sy + 7 + i * (sz - 14) / 11
        cmds.append({"op": "stroke", "layer": seal,
                     "points": pts([(sx + 6, y, 1), (sx + sz - 6, y + rnd.uniform(-1.5, 1.5), 1)]),
                     "brush": {"tool": "pencil", "color": "#b8352b", "size": 14, "density": 0.95,
                               "size_by_pressure": False, "hardness": 0.75}})
    apply(cmds, BRUSHES)
    tool("add_text", text="墨", x=sx + 9, y=sy + 5, size=56, color="#f3eee2", font="KaiTi")

tool("export_png", path=str(out / f"stage{stage}.png"))
if frames:
    tool("export_png", path=str(out / "frames" / f"{frame_no + 1:04d}.png"))
if stage >= 99:
    tool("save_file", path=str(out / "sumi-ink.sai2"))
proc.terminate()
