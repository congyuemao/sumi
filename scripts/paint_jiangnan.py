"""A water town at dusk, painted stroke by stroke through sumi's MCP server
(standalone mode, over stdio).

    python -I scripts/paint_jiangnan.py <sumi-mcp.exe> <output folder> [stage] [--frames]

The scene is laid out in 3-D (a canal running away from the viewer, houses
on both banks, a stone bridge, a boat) and projected with one-point
perspective, the way a painter sets up a perspective grid. The painting goes
the way a painter works: a construction sketch, a toned ground, the sky and
the water, then far to near, details, and last the light; at the end the
sketch is hidden. Every area of color is laid with brush strokes that follow
its form, each a little different, the way an oil or gouache painter covers a
canvas, and the edges are cut in by hand; straight lines get a little wobble
and pressure. Selections are used only to keep reflections on the water and
details behind the nearer houses. Only sumi's own round brushes are used
(pencil, airbrush, brush, watercolor); no texture, paper or picture. The
server runs with a fresh, throw-away profile in the output folder.
`stage` N stops after part N and writes stageN.png; without it the
result is stage99.png plus jiangnan.sai2. `--frames` also exports
frames/NNNN.png as the strokes go down; scripts/make_demo_gif.py turns them
into an animation.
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


def frame():
    global frame_no
    if frames:
        frame_no += 1
        (out / "frames").mkdir(exist_ok=True)
        tool("export_png", path=str(out / "frames" / f"{frame_no:04d}.png"))


def apply(cmds, per_frame=None):
    """Send commands; with --frames, a frame after every few of them."""
    if not cmds:
        return
    if frames:
        step = per_frame or max(1, math.ceil(len(cmds) / min(8, len(cmds))))
    else:
        step = 200
    for i in range(0, len(cmds), step):
        tool("apply_commands", commands=cmds[i:i + step], brushes=BRUSHES)
        frame()


def done(n):
    """Stop after part n when only that much was asked for."""
    if stage == n:
        tool("export_png", path=str(out / f"stage{n}.png"))
        proc.terminate()
        sys.exit(0)


send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "jiangnan-painter", "version": "0"}})
send("notifications/initialized", notify=True)

rnd = random.Random(20261202)
W, H = 1600, 900
tool("new_document", width=W, height=H, background="#f4efe6")
base = tool("document_info")["layers"][0]["id"]

# ------------------------------------------------------------- the camera
# World metres: X to the right, Y up from the water, Z away from the viewer.
CX, CY, F, EYE = 800, 500, 900, 3.5


def P(X, Y, Z):
    return (CX + F * X / Z, CY - F * (Y - EYE) / Z)


def R(X, Y, Z):
    """The reflection of a point in the water."""
    return P(X, -Y, Z)


def scr(pts3, proj=P):
    return [[round(x, 1), round(y, 1)] for x, y in (proj(*p) for p in pts3)]


sketch = None


def layer(name, above=None, own=False, **props):
    """Paint goes on the one painting layer, so the brush mixes with the colors
    already there. Sketch, glow and haze get layers of their own; the sketch
    stays on top while it is shown."""
    if not own:
        return base
    args = {"name": name} if above is None else {"name": name, "above": above}
    lid = tool("add_layer", **args)["layer"]
    if props:
        tool("set_layer", layer=lid, **props)
    if sketch is not None and above is None:
        tool("move_layer", layer=sketch, to="top")
    return lid


def pts(seq):
    return [{"x": round(x, 1), "y": round(y, 1), "pressure": round(p, 3)} for x, y, p in seq]


def stroke(L, seq, **brush):
    return {"op": "stroke", "layer": L, "points": pts(seq), "brush": brush}


def line(L, a, b, n=2, p=(1, 1), **brush):
    """A stroke from a to b drawn by hand: it wobbles a little, and unless a
    pressure is given it swells in the middle and lightens at the ends."""
    dx, dy = b[0] - a[0], b[1] - a[1]
    ln = math.hypot(dx, dy)
    n = max(n, 3 if ln > 12 else 2)
    nx, ny = (-dy / ln, dx / ln) if ln else (0, 0)
    seq = []
    for i in range(n):
        t = i / (n - 1)
        w = rnd.gauss(0, 0.004 * ln + 0.25) if 0 < i < n - 1 else 0
        pr = 0.72 + 0.28 * math.sin(math.pi * t) if p == (1, 1) else p[0] + (p[1] - p[0]) * t
        seq.append((a[0] + dx * t + nx * w, a[1] + dy * t + ny * w, pr))
    return stroke(L, seq, **brush)


def clipped_area(points):
    """Area of the polygon inside the canvas (Sutherland-Hodgman clipping)."""
    poly_ = [tuple(p) for p in points]
    for axis, lim, keep_less in ((0, 0, False), (0, W, True), (1, 0, False), (1, H, True)):
        res = []
        for i, cur in enumerate(poly_):
            prev = poly_[i - 1]
            cin = (cur[axis] <= lim) if keep_less else (cur[axis] >= lim)
            pin = (prev[axis] <= lim) if keep_less else (prev[axis] >= lim)
            if cin != pin:
                t = (lim - prev[axis]) / (cur[axis] - prev[axis])
                res.append(tuple(prev[k] + (cur[k] - prev[k]) * t for k in (0, 1)))
            if cin:
                res.append(cur)
        poly_ = res
        if not poly_:
            return 0.0
    return abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(poly_, poly_[1:] + poly_[:1]))) / 2


def vary(c, amt=0.05):
    """The same color as mixed again on the palette: a little lighter or darker,
    a little warmer or cooler."""
    r, g, b = (int(c[i:i + 2], 16) for i in (1, 3, 5))
    f, warm = 1 + rnd.uniform(-amt, amt), rnd.uniform(-amt, amt) * 0.6
    return "#" + "".join(f"{max(0, min(255, round(v))):02x}"
                         for v in (r * f * (1 + warm), g * f, b * f * (1 - warm)))


def painted(L, points, color, opacity=1.0, angle=None, size=None, edge=True, broken=0.0,
            amt=0.05):
    """Cover a shape with brush strokes laid side by side along `angle` (by
    default its longest edge), each a little different in length, pressure and
    color, then cut in the edges with a few strokes along them. `color` may be
    a function of the screen point, for skies and water. `broken` leaves gaps,
    as a reflection broken by ripples."""
    if clipped_area(points) < 1:
        return []
    pp = [(float(x), float(y)) for x, y in points]
    if angle is None:
        best = -1
        for a, b in zip(pp, pp[1:] + pp[:1]):
            d = math.hypot(b[0] - a[0], b[1] - a[1])
            if d > best:
                best, angle = d, math.atan2(b[1] - a[1], b[0] - a[0])
    ca, sa = math.cos(angle), math.sin(angle)
    rot = [(x * ca + y * sa, -x * sa + y * ca) for x, y in pp]
    corners = [(x * ca + y * sa, -x * sa + y * ca) for x, y in ((0, 0), (W, 0), (0, H), (W, H))]
    vs = [v for _, v in rot]
    if size is None:
        size = max(1.6, min(42.0, (max(vs) - min(vs)) / 3.2))
    col = color if callable(color) else (lambda x, y: color)
    step = size * 0.42
    v0 = max(min(vs), min(v for _, v in corners) - size)
    v1 = min(max(vs), max(v for _, v in corners) + size)
    umin = min(u for u, _ in corners) - size
    umax = max(u for u, _ in corners) + size
    cmds = []
    v = v0 + min(step * 0.5, (v1 - v0) / 2)
    while v < v1:
        xs = []
        for (ua, va), (ub, vb) in zip(rot, rot[1:] + rot[:1]):
            if (va <= v < vb) or (vb <= v < va):
                xs.append(ua + (ub - ua) * (v - va) / (vb - va))
        xs.sort()
        for i in range(0, len(xs) - 1, 2):
            a, b = max(xs[i], umin) + size * 0.3, min(xs[i + 1], umax) - size * 0.3
            if b - a < size * 0.2:
                m = (a + b) / 2
                a, b = m - size * 0.1, m + size * 0.1
            u = a
            while u < b:
                e = min(b, u + size * rnd.uniform(4, 9))
                if broken and rnd.random() < broken:
                    u = e + size * rnd.uniform(0.5, 2)
                    continue
                vv = v + rnd.uniform(-0.15, 0.15) * size
                seq = []
                for k, pr in enumerate((0.65, 1.0, 0.7)):
                    t = k / 2
                    uu = u + (e - u) * t + rnd.uniform(-0.15, 0.15) * size
                    vk = vv + (rnd.uniform(-0.08, 0.08) * size if k == 1 else 0)
                    seq.append((uu * ca - vk * sa, uu * sa + vk * ca, pr * rnd.uniform(0.85, 1)))
                if any(-size < x < W + size and -size < y < H + size for x, y, _ in seq):
                    cmds.append(stroke(L, seq, base="oil", size=size, density=opacity,
                                       color=vary(col(seq[1][0], seq[1][1]), amt)))
                if e >= b:
                    break
                u = e - size * rnd.uniform(0.3, 0.8)   # the next stroke overlaps a little
        v += step
    if edge:
        es = max(1.2, size * 0.4)
        for a, b in zip(pp, pp[1:] + pp[:1]):
            if max(a[0], b[0]) < -10 or min(a[0], b[0]) > W + 10 or \
                    max(a[1], b[1]) < -10 or min(a[1], b[1]) > H + 10:
                continue
            ln = math.hypot(b[0] - a[0], b[1] - a[1])
            parts = max(1, int(ln / 220))
            for j in range(parts):
                t0, t1 = j / parts, (j + 1) / parts
                pa = (a[0] + (b[0] - a[0]) * t0, a[1] + (b[1] - a[1]) * t0)
                pb = (a[0] + (b[0] - a[0]) * t1, a[1] + (b[1] - a[1]) * t1)
                mx, my = (pa[0] + pb[0]) / 2, (pa[1] + pb[1]) / 2
                cmds.append(line(L, pa, pb, base="oil", size=es, density=opacity,
                                 color=vary(col(mx, my), amt)))
    return cmds


def poly(L, points, color, opacity=1.0, **kw):
    return painted(L, points, color, opacity, **kw)


def ellipse(cx, cy, rx, ry, n=24):
    return [[cx + rx * math.cos(a), cy + ry * math.sin(a)] for a in (math.tau * i / n for i in range(n))]


def oval(L, x0, y0, x1, y1, color):
    """A round shape painted with strokes."""
    return painted(L, ellipse((x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2), color,
                   size=max(1.2, min(x1 - x0, y1 - y0) / 3))


def mix(a, b, t):
    a = [int(a[i:i + 2], 16) for i in (1, 3, 5)]
    b = [int(b[i:i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(x + (y - x) * t):02x}" for x, y in zip(a, b))


HAZE = "#f1b27a"


def sky_col(x, y):
    if y < 300:
        return mix("#2a3262", "#7b4f7e", max(0, y) / 300)
    return mix("#7b4f7e", "#f5a45f", min(1, (y - 300) / (CY - 300)))


def water_col(x, y):
    return mix("#f0a868", "#2b3460", max(0, min(1, (y - CY) / (H - CY))) ** 0.9)


def ground_col(x, y):
    return mix("#d99e78", "#857a80", max(0, min(1, (y - CY) / 220)))


def haze(color, Z, near=25, far=170):
    """Colors fade into the evening haze with distance."""
    t = max(0.0, min(1.0, (Z - near) / (far - near))) ** 0.8
    return mix(color, HAZE, 0.85 * t)


BRUSHES = {
    "sketch": {"tool": "pencil", "size": 2, "color": "#4a6fa5", "density": 0.7,
               "hardness": 0.75, "size_by_pressure": True, "min_size": 0.4},
    "wash": {"tool": "watercolor", "size": 60, "density": 0.45, "blending": 0.3,
             "dilution": 0.2, "persistence": 0.5, "hardness": 0, "size_by_pressure": True,
             "min_size": 0.5, "density_by_pressure": True, "min_density": 0.3,
             "blend_by_pressure": False},
    "paint": {"tool": "brush", "size": 12, "density": 0.8, "blending": 0.25,
              "dilution": 0.0, "persistence": 0.3, "hardness": 0.75,
              "size_by_pressure": True, "min_size": 0.3, "density_by_pressure": False,
              "blend_by_pressure": False},
    "oil": {"tool": "brush", "size": 20, "density": 1.0, "blending": 0.25, "dilution": 0.0,
            "persistence": 0.35, "hardness": 0.9, "size_by_pressure": True, "min_size": 0.35,
            "density_by_pressure": True, "min_density": 0.6, "blend_by_pressure": False},
    "pen": {"tool": "pencil", "size": 2, "density": 1.0, "hardness": 0.9,
            "size_by_pressure": True, "min_size": 0.3},
    "solid": {"tool": "pencil", "size": 20, "density": 1.0, "hardness": 0.75,
              "size_by_pressure": True, "min_size": 0.3},
    "glow": {"tool": "airbrush", "size": 120, "density": 0.4, "hardness": 0,
             "size_by_pressure": False, "density_by_pressure": True, "min_density": 0.2},
}

# The scene. Left bank: facades on the plane X = LX; right bank: X = RX.
LX, RX = -8.0, 6.5
BANK = 1.2        # top of the stone embankment
EAVE, RIDGE = 6.3, 8.6
SUN = (800, 408, 27)
BRIDGE_Z = 40.0
ARCH_C, ARCH_R = -0.75, 4.3


def house_spans(z0, z1, first, growth):
    spans, z, w = [], z0, first
    while z < z1:
        spans.append((z, min(z1, z + w)))
        z += w
        w *= growth
    return spans


LEFT = house_spans(8.0, 230, 8.5, 1.12)
RIGHT = house_spans(21.0, 230, 7.5, 1.12)

# ------------------------------------------------------------- 1 sketch
sketch = layer("sketch", own=True, opacity=0.5)
cmds = [line(sketch, (0, CY), (W, CY), base="sketch", size=1.5)]
for X, Y in ((LX, 0), (LX, BANK), (LX, EAVE), (RX, 0), (RX, BANK), (RX, EAVE), (LX - 4, RIDGE)):
    a, b = P(X, Y, 8.5), P(X, Y, 400)
    cmds.append(line(sketch, a, b, base="sketch", size=1.2, density=0.5))
for z0, _ in LEFT[:8]:
    cmds.append(line(sketch, P(LX, 0, z0), P(LX, RIDGE + 0.4, z0), base="sketch"))
for z0, _ in RIGHT[:7]:
    cmds.append(line(sketch, P(RX, 0, z0), P(RX, RIDGE + 0.4, z0), base="sketch"))
# the bridge: deck line and the arch circle
cmds.append(line(sketch, P(LX, 2.2, BRIDGE_Z), P(RX, 2.2, BRIDGE_Z), base="sketch"))
circ = [P(ARCH_C + ARCH_R * math.cos(a), ARCH_R * math.sin(a), BRIDGE_Z)
        for a in (math.tau * i / 48 for i in range(49))]
cmds.append(stroke(sketch, [(x, y, 1) for x, y in circ], base="sketch"))
# the boat and the sun
cmds.append(stroke(sketch, [(x, y, 1) for x, y in scr(
    [(-3.4, 0.4, 14), (-1.6, 0.4, 14), (-1.4, 0.4, 22), (-3.1, 0.4, 22), (-3.4, 0.4, 14)])],
    base="sketch"))
cmds.append(stroke(sketch, [(SUN[0] + SUN[2] * math.cos(a), SUN[1] + SUN[2] * math.sin(a), 1)
                            for a in (math.tau * i / 24 for i in range(25))], base="sketch"))
apply(cmds, per_frame=3)
done(1)

# ------------------------------------------------------------- 2 sky
tool("set_layer", layer=base, name="painting")
# a toned ground first, so the brush has paint to mix with everywhere
apply([{"op": "fill", "layer": base, "color": "#b49c8c"}])
apply(painted(base, [[-30, -30], [W + 30, -30], [W + 30, CY + 8], [-30, CY + 8]], sky_col,
              angle=0.02, size=46, edge=False, amt=0.03), per_frame=40)
glow = layer("sun glow")
apply([stroke(glow, [(SUN[0] - 2, SUN[1], 1), (SUN[0] + 2, SUN[1], 1)], base="glow", size=900,
              color="#ffcf96", density=0.5),
       stroke(glow, [(SUN[0] - 2, SUN[1], 1), (SUN[0] + 2, SUN[1], 1)], base="glow", size=420,
              color="#ffe2b0", density=0.6),
       stroke(glow, [(-100, CY - 30, 0.6), (SUN[0], CY - 40, 1), (W + 100, CY - 30, 0.6)],
              base="glow", size=200, color="#ffcf8c", density=0.5)])
clouds = layer("clouds")
cmds = []
for i in range(16):
    y = rnd.uniform(70, 330)
    x = rnd.uniform(-150, W - 100)
    ln = rnd.uniform(260, 620) * (0.6 + y / 500)
    lit = min(1.0, max(0.0, (y - 80) / 260))
    body = mix("#5d4374", "#c0647a", lit)
    seq = [(x + ln * t, y + 10 * math.sin(t * 3 + i) - 6 * t, 0.2 + 0.8 * math.sin(math.pi * t) ** 0.6)
           for t in (k / 12 for k in range(13))]
    # a soft body first, then short strokes building the cloud, then its lit underside
    cmds.append(stroke(clouds, [(sx, sy - 8, p) for sx, sy, p in seq], base="glow",
                       size=rnd.uniform(50, 90) * (0.6 + y / 500), color=body, density=0.3))
    thick = rnd.uniform(14, 26) * (0.6 + y / 500)
    for j in range(len(seq) - 2):
        sx, sy, pr = seq[j + 1]
        ln2 = ln / 12 * rnd.uniform(1.2, 2.2)
        oy = rnd.uniform(-0.5, 0.3) * thick * pr
        cmds.append(line(clouds, (sx - ln2 / 2, sy + oy), (sx + ln2 / 2, sy + oy - 2), base="oil",
                         size=thick * (0.4 + 0.6 * pr), color=vary(body, 0.06)))
    for _ in range(rnd.randint(1, 3)):
        a = rnd.randint(1, 6)
        b = min(len(seq) - 2, a + rnd.randint(3, 6))
        edge_ = [(sx + rnd.uniform(-3, 3), sy + thick * 0.32 * pr + rnd.uniform(-2, 2), 0.3 + 0.7 * pr)
                 for sx, sy, pr in seq[a:b]]
        cmds.append(stroke(clouds, edge_, base="oil", size=max(2, thick * 0.22),
                           color=vary(mix("#ff9a6a", "#ffd08a", lit), 0.05), density=0.85))
apply(cmds)
sun = layer("sun")
apply(painted(sun, ellipse(SUN[0], SUN[1], SUN[2], SUN[2], 32), "#fff3d6", size=8, amt=0.02) + [
       stroke(sun, [(SUN[0] - 60, SUN[1], 1), (SUN[0] + 60, SUN[1], 1)], base="glow",
              size=110, color="#fff0c8", density=0.45)])
done(2)

# ------------------------------------------------------------- 3 water
water = layer("water")
apply(painted(water, [[-30, CY - 2], [W + 30, CY - 2], [W + 30, H + 30], [-30, H + 30]], water_col,
              angle=0.0, size=30, edge=False, amt=0.03), per_frame=40)
cmds = []
# the sun's path on the water: broken dashes, wider and sparser near the viewer
y = CY + 3
while y < H:
    t = (y - CY) / (H - CY)
    w = 14 + 160 * t ** 1.2
    for _ in range(1 + int(3 * t)):
        cx = SUN[0] + rnd.gauss(0, w * 0.35)
        hw = rnd.uniform(0.3, 1.0) * w * 0.5
        cmds.append(line(water, (cx - hw, y), (cx + hw, y), n=5, p=(0.3, 0.3),
                         base="paint", size=2 + 5 * t, color=mix("#fff1c4", "#ffb860", t),
                         density=0.9 - 0.4 * t, min_size=0.4))
    y += 3 + 14 * t
# sky-colored ripples across the canal
for i in range(70):
    yy = CY + (H - CY) * rnd.random() ** 1.5
    t = (yy - CY) / (H - CY)
    xx = rnd.uniform(0, W)
    hw = 20 + 120 * t
    cmds.append(line(water, (xx - hw, yy), (xx + hw, yy), n=5, p=(0.2, 0.2), base="paint",
                     size=1.5 + 4 * t, color=mix("#f6b07a", "#6a5a8a", t), density=0.5,
                     min_size=0.5))
apply(cmds)
done(3)

# ------------------------------------------------------------- 4 far houses
GABLE = [(0.0, EAVE + 0.6), (1.6, EAVE + 1.4), (3.2, RIDGE + 0.5), (4.8, EAVE + 1.4),
         (6.4, EAVE + 0.6)]   # stepped tops of a gable: (distance from the water, height)
WALL, ROOF, CAP, SHADE, STONE = "#e6d2bc", "#3a3442", "#2a2631", "#a99db0", "#7d7684"


def gable_steps(side, X):
    """(x0, x1, top) of every step of a gable, outward from the water."""
    out = []
    for k, (dx, top) in enumerate(GABLE):
        nx = GABLE[k + 1][0] if k + 1 < len(GABLE) else dx + 1.2
        out.append((X + side * dx, X + side * nx, top))
    return out


def house_parts(side, z0, z1, proj=P):
    """The outlines of one house, back to front: (screen polygon, color, depth)."""
    X = LX if side < 0 else RX
    eave_x, ridge_x = X - side * 0.4, X + side * 4.0
    zm = (z0 + z1) / 2
    parts = [(scr([(X, 0, z0), (X, BANK, z0), (X, BANK, z1), (X, 0, z1)], proj), STONE, zm),
             (scr([(X, BANK, z0), (X, EAVE - 0.3, z0), (X, EAVE - 0.3, z1), (X, BANK, z1)], proj),
              WALL, zm),
             (scr([(eave_x, EAVE, z0), (ridge_x, RIDGE, z0), (ridge_x, RIDGE, z1),
                   (eave_x, EAVE, z1)], proj), ROOF, zm)]
    steps = gable_steps(side, X)
    g = [(X, BANK, z0)]
    for x0, x1, top in steps:
        g += [(x0, top, z0), (x1, top, z0)]
    g.append((g[-1][0], BANK, z0))
    parts.append((scr(g, proj), SHADE, z0))
    for x0, x1, top in steps:
        a, b = x0 - side * 0.15, x1 + side * 0.15
        parts.append((scr([(a, top, z0 - 0.2), (a, top + 0.35, z0 - 0.2),
                           (b, top + 0.35, z0 - 0.2), (b, top, z0 - 0.2)], proj), CAP, z0))
    return parts


def house(cur, side, z0, z1, proj=P, tint=lambda c, z: haze(c, z)):
    """Flats of one house: embankment, facade, roof slope, gable at the near end."""
    c = []
    for points, color, z in house_parts(side, z0, z1, proj):
        c += poly(cur, points, tint(color, z))
    return c


land = layer("land and trees")
cmds = []
for side in (-1, 1):
    X = LX if side < 0 else RX
    ground = scr([(X, BANK, 7), (X + side * 150, BANK, 7), (X + side * 150, BANK, 900),
                  (X, BANK, 900)])
    cmds += painted(land, ground, ground_col, size=24, edge=False)


def tree(L, X, Z, height, crown, color, lit):
    """A round-crowned tree: trunk, then the crown in clusters of dabs."""
    c = []
    bx, by = P(X, BANK, Z)
    tx, ty = P(X, BANK + height - crown, Z)      # the trunk reaches into the crown
    c.append(line(L, (bx, by), (tx, ty), base="solid", size=max(1.5, F * 0.35 / Z),
                  color=color, min_size=0.6))
    r = F * crown * 1.3 / Z
    cy = P(X, BANK + height - crown, Z)[1]
    for _ in range(24):
        a = rnd.uniform(0, math.tau)
        d = rnd.uniform(0, 0.85) * r
        x, y = tx + d * math.cos(a) * 1.15, cy + d * math.sin(a) * 0.75
        c.append(stroke(L, [(x - r * 0.1, y, 1), (x + r * 0.1, y - r * 0.04, 1)], base="solid",
                        size=r * rnd.uniform(0.5, 0.75), color=vary(color, 0.06), hardness=0.75,
                        density=0.95))
    # warm light on the side toward the sun
    sx = -1 if tx > SUN[0] else 1
    for _ in range(4):
        x = tx + sx * r * rnd.uniform(0.3, 0.7)
        y = cy - r * rnd.uniform(0.1, 0.6)
        c.append(stroke(L, [(x, y, 0.6), (x + sx * r * 0.2, y + r * 0.1, 0.3)], base="solid",
                        size=r * 0.35, color=lit, hardness=0.5, density=0.5))
    return c


# a far tree line closing the canal, a pagoda in the haze, nearer trees behind the roofs
for X in range(-140, 141, 7):
    Z = rnd.uniform(240, 330)
    cmds += tree(land, X + rnd.uniform(-3, 3), Z, rnd.uniform(8, 13), rnd.uniform(2.5, 4),
                 haze("#4d4652", Z, 20, 400), "#f5b27a")
px, pz = -27.0, 260.0
pagoda = haze("#5a4f5e", pz, 20, 400)
eaves = haze("#3f3745", pz, 20, 400)
for k in range(7):
    y0, y1 = BANK + k * 4.0, BANK + (k + 1) * 4.0
    hw = 3.0 - k * 0.3
    cmds += poly(land, scr([(px - hw, y0, pz), (px - hw * 0.9, y1 - 0.8, pz),
                            (px + hw * 0.9, y1 - 0.8, pz), (px + hw, y0, pz)]), pagoda)
    cmds += poly(land, scr([(px - hw - 1.2, y1 - 1.0, pz), (px, y1 - 0.4, pz),
                            (px + hw + 1.2, y1 - 1.0, pz), (px + hw + 0.9, y1 - 0.6, pz),
                            (px - hw - 0.9, y1 - 0.6, pz)]), eaves)
cmds.append(line(land, P(px, 29, pz), P(px, 33, pz), base="pen", size=1.5, color=eaves))
for side in (-1, 1):
    X0 = (LX - 13) if side < 0 else (RX + 11)
    for _ in range(10):
        Z = rnd.uniform(38, 110)
        X = X0 + side * rnd.uniform(0, 14)
        cmds += tree(land, X, Z, rnd.uniform(10, 15), rnd.uniform(2.5, 3.5),
                     haze("#33332f", Z, 20, 200), haze("#d9925a", Z, 20, 200))
apply(cmds)

far = layer("far houses")
cmds = []
for side, spans in ((-1, LEFT), (1, RIGHT)):
    for z0, z1 in reversed(spans):
        if z0 >= BRIDGE_Z:
            cmds += house(far, side, z0, z1)
apply(cmds, per_frame=12)
# evening haze over the far end of the canal, before anything nearer is painted
apply([stroke(far, [(420, CY - 6, 0.6), (SUN[0], CY - 12, 1), (1180, CY - 6, 0.6)], base="glow",
              size=170, color=HAZE, density=0.45),
       stroke(far, [(560, CY + 8, 0.6), (SUN[0], CY + 6, 1), (1040, CY + 8, 0.6)], base="glow",
              size=90, color="#ffd2a0", density=0.4)])
done(4)

# ------------------------------------------------------------- 5 bridge
Zb, Zb2 = BRIDGE_Z, BRIDGE_Z + 3.0
DECK_END, DECK_TOP, PARAPET = 2.0, 5.1, 0.7


def deck_y(X):
    """The bridge deck rises in a gentle hump over the arch."""
    t = (X - ARCH_C) / (RX - ARCH_C if X > ARCH_C else ARCH_C - LX)
    return DECK_END + (DECK_TOP - DECK_END) * (1 - abs(t) ** 1.7)


def arch(Z, r=ARCH_R, n=40, proj=P):
    return scr([(ARCH_C + r * math.cos(a), r * math.sin(a), Z)
                for a in (math.pi * i / n for i in range(n + 1))], proj)


xs = [LX - 0.6 + (RX - LX + 1.2) * i / 30 for i in range(31)]
bridge = layer("bridge")


def bridge_face(proj=P):
    """The front of the bridge with the arch left open: along the deck, down the
    right end, along the water to the arch, round the arch, back to the left."""
    return (scr([(LX - 0.6, 0, Zb)] + [(x, deck_y(x) + PARAPET, Zb) for x in xs]
                + [(RX + 0.6, 0, Zb)], proj) + arch(Zb, proj=proj))


cmds = poly(bridge, bridge_face(), "#6c6273", angle=0.0)
# the vault seen through the arch, between its near and far rims
cmds += poly(bridge, arch(Zb) + arch(Zb2, ARCH_R - 0.05)[::-1], "#3f3946")
# parapet band and its light top edge
top = [P(x, deck_y(x) + PARAPET, Zb) for x in xs]
cmds.append(stroke(bridge, [(x, y + 1, 1) for x, y in top], base="paint", size=3,
                   color="#f7b37a", density=0.9))
deck = [P(x, deck_y(x), Zb) for x in xs]
cmds.append(stroke(bridge, [(x, y, 1) for x, y in deck], base="pen", size=2, color="#3c3542"))
for x in xs[1:-1:3]:
    a, b = P(x, deck_y(x), Zb), P(x, deck_y(x) + PARAPET, Zb)
    cmds.append(line(bridge, a, b, base="pen", size=2, color="#3c3542"))
# voussoirs around the arch and stone courses
for i in range(1, 22):
    a = math.pi * i / 22
    p0 = P(ARCH_C + ARCH_R * math.cos(a), ARCH_R * math.sin(a), Zb)
    p1 = P(ARCH_C + (ARCH_R + 0.9) * math.cos(a), (ARCH_R + 0.9) * math.sin(a), Zb)
    cmds.append(line(bridge, p0, p1, base="pen", size=1.2, color="#4a4250", density=0.8))
cmds.append(stroke(bridge, [(x, y, 1) for x, y in arch(Zb, ARCH_R + 0.9)], base="pen",
                   size=1.4, color="#4a4250", density=0.8))
for Y in (0.8, 1.6, 2.4):
    for x0, x1 in ((LX - 0.6, ARCH_C - ARCH_R - 0.95), (ARCH_C + ARCH_R + 0.95, RX + 0.6)):
        if Y < deck_y(x1 if x0 < ARCH_C else x0):
            cmds.append(line(bridge, P(x0, Y, Zb), P(x1, Y, Zb), base="pen", size=1,
                             color="#554c5c", density=0.6))
# warm light along the arch rim from the sun behind
cmds.append(stroke(bridge, [(x, y, 1) for x, y in arch(Zb2, ARCH_R - 0.05)], base="pen",
                   size=2, color="#ffcf93", density=0.8))
apply(cmds)
done(5)

# ------------------------------------------------------------- 6 near houses
houses = layer("houses")
cmds = []
for side, spans in ((-1, LEFT), (1, RIGHT)):
    for z0, z1 in reversed(spans):
        if z0 < BRIDGE_Z:
            cmds += house(houses, side, z0, min(z1, BRIDGE_Z))
# the near right bank: embankment and paving where the houses have not started
cmds += poly(houses, scr([(RX, 0, 7), (RX, BANK, 7), (RX, BANK, RIGHT[0][0]), (RX, 0, RIGHT[0][0])]),
             STONE)
cmds += poly(houses, scr([(RX, BANK, 7), (RX + 9, BANK, 7), (RX + 9, BANK, RIGHT[0][0]),
                          (RX, BANK, RIGHT[0][0])]), "#8e8486")
apply(cmds, per_frame=10)
# paving slabs on the near right bank, stone courses, and steps down to the water
cmds = []
Z0, Z1 = 7.0, RIGHT[0][0]
for i in range(1, 12):
    X = RX + 0.8 * i
    cmds.append(line(houses, P(X, BANK, Z0), P(X, BANK, Z1), base="pen", size=1.2,
                     color="#6e6569", density=0.8))
z = Z0 + 0.5
while z < Z1:
    o = 0.4 if int(z) % 2 else 0
    cmds.append(line(houses, P(RX, BANK, z), P(RX + 9, BANK, z), base="pen", size=1.2,
                     color="#6e6569", density=0.8))
    cmds.append(line(houses, P(RX + 0.02, BANK - 0.02, z), P(RX + 9, BANK - 0.02, z), base="pen",
                     size=1, color="#a69a96", density=0.5))
    z += 0.9 + o
cmds += poly(houses, scr([(RX - 0.03, 0, Z0), (RX - 0.03, 0.25, Z0), (RX - 0.03, 0.25, Z1),
                          (RX - 0.03, 0, Z1)]), "#3c463f")
for yy in (0.45, 0.85):
    cmds.append(line(houses, P(RX - 0.04, yy, Z0), P(RX - 0.04, yy, Z1), base="pen", size=1.2,
                     color="#5d5763", density=0.8))
for j in range(4):           # steps cut into the embankment, each one lower
    za, zb = 11.0, 13.2
    y = BANK - 0.3 * (j + 1)
    xo = RX - 0.35 * j
    cmds += poly(houses, scr([(xo, y, za), (xo - 0.35, y, za), (xo - 0.35, y, zb), (xo, y, zb)]),
                 "#a09496")
    cmds += poly(houses, scr([(xo, y, za), (xo - 0.35, y, za), (xo - 0.35, 0, za), (xo, 0, za)]),
                 "#7a7080")
    cmds += poly(houses, scr([(xo - 0.35, y, za), (xo - 0.35, 0, za), (xo - 0.35, 0, zb),
                              (xo - 0.35, y, zb)]), "#5f5766")
apply(cmds)
done(6)

# ------------------------------------------------------------- 7 reflections


def dim(c, z):
    return mix(haze(c, z), "#1f2546", 0.62)


refl = layer("reflections")
# Reflections are painted only on the water: select the canal first.
apply([{"op": "select_polygon", "points": scr([(LX, 0, 7), (LX, 0, 3000), (RX, 0, 3000), (RX, 0, 7)])}])
cmds = []
for side, spans in ((-1, LEFT), (1, RIGHT)):
    for z0, z1 in reversed(spans):
        for points, color, z in house_parts(side, z0, z1, R):
            cmds += painted(refl, points, dim(color, z), 0.8, angle=0.0, broken=0.18)
cmds += painted(refl, bridge_face(R), "#3e3850", 0.8, angle=0.0, broken=0.15)
apply(cmds, per_frame=40)
# the water breaks the reflections into horizontal bands
cmds = []
for _ in range(260):
    y = CY + (H - CY) * rnd.random() ** 1.3
    t = (y - CY) / (H - CY)
    x = rnd.uniform(-50, W + 50)
    hw = 30 + 220 * t
    cmds.append(line(refl, (x - hw, y), (x + hw, y), n=4, p=(0.6, 0.6), base="oil",
                     size=1.5 + 5 * t, color=vary(water_col(x, y)), density=0.6))
apply(cmds + [{"op": "deselect"}])
done(7)

# ------------------------------------------------------------- 8 details
tool("set_layer", layer=sketch, visible=False)
frame()
detail = layer("details")
lanterns = []
glows = []          # lit windows: light without a lantern


def on_wall(side, za, zb, ya, yb):
    X = (LX if side < 0 else RX) - side * 0.03
    return scr([(X, ya, za), (X, yb, za), (X, yb, zb), (X, ya, zb)])


def wall_line(side, ya, za, yb, zb, **brush):
    X = (LX if side < 0 else RX) - side * 0.05
    return line(detail, P(X, ya, za), P(X, yb, zb), **brush)


def mask_house(side, spans, n):
    """Select what can be seen of house n: its outline minus the nearer houses."""
    z0, z1 = spans[n][0], min(spans[n][1], BRIDGE_Z)
    sel, first = [], True
    for points, _, _ in house_parts(side, z0, z1):
        if clipped_area(points) >= 1:
            sel.append({"op": "select_polygon", "points": points,
                        "combine": "replace" if first else "add"})
            first = False
    for m in range(n):
        for points, _, _ in house_parts(side, spans[m][0], spans[m][1]):
            if clipped_area(points) >= 1:
                sel.append({"op": "select_polygon", "points": points, "combine": "subtract"})
    if not sel:
        return False
    tool("apply_commands", commands=sel)
    return tool("get_selection")["selected"]


details = detail
for side, spans in ((-1, LEFT), (1, RIGHT)):
    X = LX if side < 0 else RX
    for n, (z0, z1) in enumerate(spans):
        if z0 >= BRIDGE_Z:
            break
        cmds = []
        z1 = min(z1, BRIDGE_Z)
        L = z1 - z0
        k = F / ((z0 + z1) / 2)          # pixels per metre here
        thin = max(0.7, 0.04 * k)
        # roof tiles: rows from the eave up to the ridge; the eave and a lit ridge
        z = z0 + 0.15
        while z < z1:
            cmds.append(line(detail, P(X - side * 0.4, EAVE, z), P(X + side * 4.0, RIDGE, z),
                             base="pen", size=max(0.8, 0.07 * F / z), color="#55495a",
                             density=0.7))
            z += 0.32
        cmds.append(line(detail, P(X - side * 0.4, EAVE, z0), P(X - side * 0.4, EAVE, z1),
                         base="pen", size=max(1, 0.12 * k), color="#1d1a22"))
        cmds.append(line(detail, P(X + side * 4.0, RIDGE, z0), P(X + side * 4.0, RIDGE, z1),
                         base="pen", size=max(1, 0.1 * k), color="#e9a072", density=0.8))
        # shadow under the eave, the floor beam
        cmds += poly(detail, on_wall(side, z0, z1, EAVE - 0.9, EAVE - 0.3), "#8c7c80", 0.45)
        cmds += poly(detail, on_wall(side, z0, z1, 3.55, 3.8), haze("#4b3a32", z0))
        # ground floor: wooden boards with a lit doorway, or a white wall with a door
        if n % 2 == 0:
            cmds += poly(detail, on_wall(side, z0 + 0.3, z1, BANK, 3.55), haze("#6b4d3c", z0))
            zb = z0 + 0.3
            while zb < z1:
                cmds.append(wall_line(side, BANK, zb, 3.55, zb, base="pen", size=thin,
                                      color="#3e2c24", density=0.8))
                zb += 0.55
            dz = z0 + L * rnd.uniform(0.35, 0.6)
            cmds += poly(detail, on_wall(side, dz, dz + 1.1, BANK, 3.1), haze("#ffc06c", z0))
        else:
            dz = z0 + L * rnd.uniform(0.25, 0.5)
            cmds += poly(detail, on_wall(side, dz, dz + 1.0, BANK, 3.0), haze("#3d302b", z0))
            cmds += poly(detail, on_wall(side, dz + 2.0, dz + 3.0, 2.0, 3.0), haze("#4a3a33", z0))
        # upper floor windows: wooden frames, paper lit from inside or dark
        nw = max(1, int(L / 3.0))
        for w in range(nw):
            wz = z0 + (w + 0.5) * L / nw - 0.7
            lit = rnd.random() < 0.55
            cmds += poly(detail, on_wall(side, wz, wz + 1.4, 4.15, 5.45), haze("#3f312b", z0))
            cmds += poly(detail, on_wall(side, wz + 0.1, wz + 1.3, 4.25, 5.35),
                         haze("#ffcc7e" if lit else "#5b4a45", z0))
            for yy in (4.6, 5.0):
                cmds.append(wall_line(side, yy, wz, yy, wz + 1.4, base="pen", size=thin,
                                      color="#3f312b"))
            for zz in (wz + 0.47, wz + 0.93):
                cmds.append(wall_line(side, 4.15, zz, 5.45, zz, base="pen", size=thin,
                                      color="#3f312b"))
        # weathering streaks running down from the eave
        for _ in range(3):
            zz = rnd.uniform(z0 + 0.3, z1 - 0.3)
            cmds.append(wall_line(side, EAVE - 0.4, zz, rnd.uniform(4.4, 5.2), zz, n=4,
                                  p=(1, 0.2), base="wash", size=0.35 * k, color="#8d817f",
                                  density=0.25))
        # stones of the embankment and the dark waterline
        cmds += poly(detail, on_wall(side, z0, z1, 0, 0.25), haze("#3c463f", z0))
        for yy in (0.45, 0.85):
            cmds.append(wall_line(side, yy, z0, yy, z1, base="pen", size=thin, color="#5d5763",
                                  density=0.8))
        zz = z0 + 0.4
        while zz < z1:
            for y0, y1, o in ((0.25, 0.45, 0), (0.45, 0.85, 0.5), (0.85, BANK, 0)):
                cmds.append(wall_line(side, y0, zz + o, y1, zz + o, base="pen",
                                      size=max(0.6, 0.03 * k), color="#5d5763", density=0.7))
            zz += 1.1
        # the gable: a small window, lit tops of the caps, upturned outer ends
        steps = gable_steps(side, X)
        gx = X + side * 1.0
        cmds += poly(detail, scr([(gx, 4.6, z0 - 0.02), (gx + side * 0.8, 4.6, z0 - 0.02),
                                  (gx + side * 0.8, 5.3, z0 - 0.02), (gx, 5.3, z0 - 0.02)]),
                     haze("#3f312b", z0))
        gw = [(X + side * 3.0, 1.9, z0 - 0.02), (X + side * 4.3, 1.9, z0 - 0.02),
              (X + side * 4.3, 3.0, z0 - 0.02), (X + side * 3.0, 3.0, z0 - 0.02)]
        cmds += poly(detail, scr(gw), haze("#3f312b", z0))
        cmds += poly(detail, scr([(x - side * 0.08 * (1 if i in (1, 2) else -1), y + (0.08 if i < 2 else -0.08), z)
                                  for i, (x, y, z) in enumerate(gw)]), haze("#ffc778", z0))
        for i in (1, 2):
            xx = X + side * (3.0 + 1.3 * i / 3)
            cmds.append(line(detail, P(xx, 1.9, z0 - 0.03), P(xx, 3.0, z0 - 0.03), base="pen",
                             size=max(0.7, 0.04 * k), color="#3f312b"))
        cmds.append(line(detail, P(X + side * 3.0, 2.45, z0 - 0.03), P(X + side * 4.3, 2.45, z0 - 0.03),
                         base="pen", size=max(0.7, 0.04 * k), color="#3f312b"))
        glows.append((X + side * 3.65, 2.45, z0 - 0.5))
        for x0, x1, top in steps:
            cmds.append(line(detail, P(x0 - side * 0.15, top + 0.36, z0 - 0.2),
                             P(x1 + side * 0.15, top + 0.36, z0 - 0.2), base="pen",
                             size=max(0.8, 0.06 * k), color="#f0a675", density=0.85))
        # weathering on the gable, darker toward the damp foot of the wall
        for _ in range(4):
            gxx = X + side * rnd.uniform(0.3, 6.0)
            cmds.append(line(detail, P(gxx, EAVE + 0.4, z0 - 0.03),
                             P(gxx, rnd.uniform(4.0, 5.5), z0 - 0.03), n=4, p=(1, 0.2),
                             base="wash", size=0.45 * F / z0, color="#7f7584", density=0.22))
        cmds += poly(detail, scr([(X, BANK, z0 - 0.03), (X + side * 7.6, BANK, z0 - 0.03),
                                  (X + side * 7.6, BANK + 0.9, z0 - 0.03),
                                  (X, BANK + 0.9, z0 - 0.03)]), haze("#6f6878", z0), 0.5)
        # a lantern under the eave
        if n % 3 != 2:
            lanterns.append((X - side * 0.75, 5.1, z0 + min(1.3, L * 0.3)))
        # paint the details only where this house shows past the nearer ones
        if mask_house(side, spans, n):
            apply(cmds, per_frame=40)
        apply([{"op": "deselect"}])
detail = details


def lantern(L, X, Y, Z):
    k = F / Z
    x, y = P(X, Y, Z)
    return [line(L, P(X, Y + 0.6, Z), (x, y - 0.25 * k), base="pen", size=max(0.6, 0.03 * k),
                 color="#2a2026"),
            *oval(L, x - 0.22 * k, y - 0.28 * k, x + 0.22 * k, y + 0.28 * k, "#d8372b"),
            # ribs, a highlight, and the dark caps at top and bottom
            stroke(L, [(x + 0.1 * k * math.sin(a), y + 0.27 * k * math.cos(a), 1)
                       for a in (math.pi * i / 8 for i in range(9))], base="pen",
                   size=max(0.6, 0.025 * k), color="#9e231c", density=0.8),
            stroke(L, [(x - 0.1 * k * math.sin(a), y + 0.27 * k * math.cos(a), 1)
                       for a in (math.pi * i / 8 for i in range(9))], base="pen",
                   size=max(0.6, 0.025 * k), color="#9e231c", density=0.8),
            line(L, (x - 0.14 * k, y - 0.06 * k), (x - 0.06 * k, y - 0.18 * k), base="pen",
                 size=max(1, 0.06 * k), color="#ffb36b"),
            line(L, (x - 0.11 * k, y - 0.28 * k), (x + 0.11 * k, y - 0.28 * k), base="pen",
                 size=max(1, 0.07 * k), color="#2a2026"),
            line(L, (x - 0.11 * k, y + 0.28 * k), (x + 0.11 * k, y + 0.28 * k), base="pen",
                 size=max(1, 0.07 * k), color="#2a2026"),
            line(L, (x, y + 0.28 * k), (x, y + 0.55 * k), n=3, p=(1, 0.3), base="pen",
                 size=max(0.8, 0.05 * k), color="#b02a22")]


cmds = []
for X, Y, Z in lanterns:
    cmds += lantern(detail, X, Y, Z)
apply(cmds)
done(8)

# ------------------------------------------------------------- 9 boat
boat = layer("boat")
# A covered boat turned across the canal so its side shows: local u runs from the
# stern to the bow, v across the boat; heading is the angle of the bow from +Z.
BCX, BCZ, HEAD = -1.4, 17.5, -0.75


def bw(u, v, y):
    return (BCX + u * math.sin(HEAD) + v * math.cos(HEAD), y,
            BCZ + u * math.cos(HEAD) - v * math.sin(HEAD))


def half_width(u):
    return 0.85 * math.sqrt(max(0.0, 1 - (u / 4.1) ** 4)) if u > 0 else \
        0.85 * math.sqrt(max(0.0, 1 - (u / 4.6) ** 6))


def gunwale(u):
    return 0.62 + 0.4 * (u / 4.0) ** 2


def hull_of(points):
    """Convex hull of screen points: the outline of a rounded form."""
    pts_ = sorted(set((round(x, 1), round(y, 1)) for x, y in points))
    if len(pts_) < 3:
        return [list(p) for p in pts_]

    def half(seq):
        h = []
        for p in seq:
            while len(h) >= 2 and ((h[-1][0] - h[-2][0]) * (p[1] - h[-2][1])
                                   - (h[-1][1] - h[-2][1]) * (p[0] - h[-2][0])) <= 0:
                h.pop()
            h.append(p)
        return h
    lower, upper = half(pts_), half(reversed(pts_))
    return [list(p) for p in lower[:-1] + upper[:-1]]


# which side of the boat faces the viewer
nx, nz = math.cos(HEAD), -math.sin(HEAD)
near = 1 if (nx * -BCX + nz * -BCZ) > 0 else -1
us = [-3.9 + 8.0 * i / 24 for i in range(25)]
top = [bw(u, half_width(u), gunwale(u)) for u in us] + \
      [bw(u, -half_width(u), gunwale(u)) for u in reversed(us)]
side = [bw(u, near * half_width(u), gunwale(u)) for u in us] + \
       [bw(u, near * half_width(u) * 0.88, 0.0) for u in reversed(us[1:-1])]
cmds = []
cmds += poly(boat, scr(side, R), "#1a1a2a", 0.85)
cmds += poly(boat, scr(top), "#3b2d27")
cmds += poly(boat, scr(side), "#2a2325")
cmds.append(stroke(boat, [(x, y, 1) for x, y in scr([bw(u, near * half_width(u), gunwale(u))
                                                      for u in us])],
                   base="pen", size=2.5, color="#d68a57", density=0.85))
cmds.append(stroke(boat, [(x, y, 1) for x, y in scr([bw(u, near * half_width(u) * 0.94, 0.25)
                                                      for u in us[2:-2]])],
                   base="pen", size=1.5, color="#4a3a33", density=0.8))


def awning(u0, u1):
    arcs = []
    for u in (u0, (u0 + u1) / 2, u1):
        w = half_width(u) + 0.05
        arcs.append([bw(u, w * math.cos(a), gunwale(u) + 0.9 * math.sin(a))
                     for a in (math.pi * i / 14 for i in range(15))])
    return arcs


for u0, u1 in ((-1.7, -0.1), (0.1, 1.9)):
    arcs = awning(u0, u1)
    cmds += poly(boat, hull_of(scr(arcs[0] + arcs[2], R)), "#141320", 0.85)
    cmds += poly(boat, hull_of(scr(arcs[0] + arcs[2])), "#1b181d")
    for arc in arcs:
        cmds.append(stroke(boat, [(x, y, 1) for x, y in scr(arc)], base="pen", size=1.4,
                           color="#3a3338", density=0.9))
    far_arc = max(arcs[0], arcs[2], key=lambda a: a[7][2])
    cmds.append(stroke(boat, [(x, y, 1) for x, y in scr(far_arc[3:12])], base="pen", size=2,
                       color="#e8a066", density=0.85))
# the boatman at the stern with a conical hat, working the long oar
bx, by, bz = bw(-3.2, 0.0, gunwale(-3.2) - 0.1)
sx, sy = P(bx, by, bz)
k = F / bz
fig = [(-0.15, 0), (-0.17, 0.95), (-0.2, 1.3), (-0.12, 1.42), (0.12, 1.42), (0.2, 1.3),
       (0.52, 0.95), (0.55, 0.86), (0.18, 1.02), (0.15, 0.55), (0.04, 0.55), (0.02, 0),
       (-0.02, 0), (-0.04, 0.5)]
cmds += poly(boat, [[sx + dx * k, sy - dy * k] for dx, dy in fig], "#1e1a1f")
cmds += poly(boat, [[sx + dx * k, sy + dy * k * 0.9] for dx, dy in fig], "#151424", 0.7)
hx, hy = sx, sy - 1.57 * k
cmds += oval(boat, hx - 0.11 * k, hy - 0.13 * k, hx + 0.11 * k, hy + 0.13 * k, "#1e1a1f")
cmds += poly(boat, [[sx - 0.45 * k, sy - 1.62 * k], [sx, sy - 1.95 * k], [sx + 0.45 * k, sy - 1.62 * k]],
             "#3a3030")
cmds.append(line(boat, (sx - 0.45 * k, sy - 1.62 * k), (sx + 0.45 * k, sy - 1.62 * k), base="pen",
                 size=2, color="#f0a56a"))
ox, oy = P(*bw(-5.4, 0.5, -0.05))
cmds.append(line(boat, (sx + 0.56 * k, sy - 0.85 * k), (ox, oy), base="pen", size=3,
                 color="#2a2224", min_size=0.6))
# a lantern on a pole at the bow
pole = bw(3.3, near * 0.2, gunwale(3.3))
pa, pb = P(*pole), P(pole[0], pole[1] + 1.5, pole[2])
cmds.append(line(boat, pa, pb, base="pen", size=2, color="#2a2224"))
lanterns.append((pole[0] + 0.15, pole[1] + 1.1, pole[2]))
cmds += lantern(boat, pole[0] + 0.15, pole[1] + 1.1, pole[2])
# the wake from the bow and ripples along the hull
bow = bw(4.1, 0.0, 0.0)
for sgn in (-1, 1):
    for j in range(2):
        a = bw(4.0 - j * 0.8, sgn * (0.35 + j * 0.2), 0.0)
        b = bw(1.5 - j * 1.2, sgn * (1.8 + j * 0.6), 0.0)
        cmds.append(line(boat, P(*a), P(*b), n=6, p=(0.8, 0.1), base="paint", size=3,
                         color="#f2b98a", density=0.45 - 0.15 * j))
for _ in range(6):
    u = rnd.uniform(-3.5, 3.5)
    a = bw(u, near * (half_width(u) * 0.9 + 0.1), 0.0)
    b = bw(u + rnd.uniform(-0.8, 0.8), near * (half_width(u) + rnd.uniform(0.5, 1.4)), 0.0)
    cmds.append(line(boat, P(*a), P(*b), n=4, p=(0.8, 0.2), base="pen", size=2,
                     color="#f5c08a", density=0.6))
# two people on the bridge, dark against the light, and birds going home
for bxx, h, lean in ((-2.6, 1.68, 0.03), (-1.9, 1.58, -0.02)):
    yb = deck_y(bxx)
    sx, sy = P(bxx, yb, Zb)
    k = F / Zb
    body = [(-0.2, 0), (-0.22, 1.0), (-0.17, h - 0.32), (0.17, h - 0.32), (0.22, 1.0), (0.2, 0)]
    cmds += poly(boat, [[sx + (dx + lean * dy) * k, sy - dy * k] for dx, dy in body], "#2d2530")
    hx, hy = sx + lean * h * k, sy - (h - 0.15) * k
    cmds += oval(boat, hx - 0.12 * k, hy - 0.14 * k, hx + 0.12 * k, hy + 0.14 * k, "#2d2530")
for bx_, by_, s_ in ((990, 300, 1.0), (1030, 286, 0.8), (1062, 318, 0.7), (940, 330, 0.6)):
    for d in (-1, 1):
        cmds.append(stroke(boat, [(bx_ + d * 13 * s_, by_ - 5 * s_, 0.2), (bx_ + d * 6 * s_, by_ - 7 * s_, 0.8),
                                  (bx_, by_, 1)], base="pen", size=2.6 * s_ + 0.6, color="#3a2c3a"))
apply(cmds)
done(9)

# ------------------------------------------------------------- 10 willow
willow = layer("willow")
cmds = []
trunk = [(1452, 700, 1.0), (1440, 600, 0.95), (1415, 470, 0.85), (1392, 340, 0.75),
         (1380, 220, 0.62), (1392, 100, 0.5), (1420, -20, 0.42)]
cmds.append(stroke(willow, trunk, base="solid", size=46, color="#2a2321", min_size=0.3))
cmds.append(stroke(willow, [(x - 12 * p, y, p * 0.7) for x, y, p in trunk], base="solid",
                   size=10, color="#c88a58", density=0.6, min_size=0.3))
branches = [((1390, 260), (1180, 60), (1000, 10)), ((1385, 180), (1260, 40), (1150, -20)),
            ((1400, 120), (1520, 30), (1620, 10)), ((1395, 330), (1250, 220), (1120, 170))]
for a, b, c in branches:
    seq = [((1 - t) ** 2 * a[0] + 2 * t * (1 - t) * b[0] + t * t * c[0],
            (1 - t) ** 2 * a[1] + 2 * t * (1 - t) * b[1] + t * t * c[1], 1 - 0.8 * t)
           for t in (i / 10 for i in range(11))]
    cmds.append(stroke(willow, seq, base="solid", size=12, color="#2a2321", min_size=0.2))
apply(cmds)
cmds = []
for i in range(52):
    x0 = rnd.uniform(1010, 1620)
    y0 = rnd.uniform(-10, 160 - 80 * abs(x0 - 1300) / 300)
    ln = rnd.uniform(160, 470)
    sway = rnd.uniform(-30, 10)
    seq = [(x0 + sway * t * t + 6 * math.sin(t * 5 + i), y0 + ln * t, 1 - 0.7 * t)
           for t in (j / 13 for j in range(14))]
    cmds.append(stroke(willow, seq, base="pen", size=2.2, color="#2f3426", min_size=0.4))
    lit = abs(x0 - SUN[0]) < 400
    for x, y, _ in seq[2:]:
        for sgn in (-1, 1):
            if rnd.random() < 0.8:
                ll = rnd.uniform(9, 16)
                ang = math.pi / 2 + sgn * rnd.uniform(0.35, 0.7)
                col = ("#c99a55" if lit and rnd.random() < 0.35
                       else rnd.choice(["#3c4630", "#4a5536", "#33402c"]))
                cmds.append(line(willow, (x, y), (x + ll * math.cos(ang), y + ll * math.sin(ang)),
                                 n=3, p=(0.9, 0.2), base="pen", size=3.2, color=col, min_size=0.2))
apply(cmds, per_frame=80)
done(10)

# ------------------------------------------------------------- 11 light and air
lamp = layer("lamp glow", own=True, blend="screen")
cmds = []
for X, Y, Z in lanterns + glows:
    k = F / Z
    x, y = P(X, Y, Z)
    cmds.append(stroke(lamp, [(x - 1, y, 1), (x + 1, y, 1)], base="glow", size=3.2 * k,
                       color="#ff8a3a", density=0.75))
    rx, ry = R(X, Y, Z)
    if (X, Y, Z) in glows or not (0 <= x <= W and 0 <= y <= H):
        continue
    cmds.append(line(lamp, (rx, ry - 0.3 * k), (rx, ry + 0.9 * k), n=5, p=(0.8, 0.3), base="paint",
                     size=0.25 * k, color="#c8502e", density=0.6))
cmds.append(stroke(lamp, [(SUN[0], 470, 1), (SUN[0], 640, 0.6)], base="glow", size=170,
                   color="#a8582a", density=0.6))
apply(cmds)
rip = layer("ripples", above=refl)
cmds = []
for _ in range(140):
    y = CY + (H - CY) * rnd.random() ** 1.4
    t = (y - CY) / (H - CY)
    x = rnd.uniform(0, W)
    hw = 10 + 90 * t
    cmds.append(line(rip, (x - hw, y), (x + hw, y), n=4, p=(0.3, 0.3), base="paint",
                     size=1 + 3 * t, color=mix("#ffc890", "#8a7aa8", t), density=0.55,
                     min_size=0.5))
apply(cmds)
# darken the corners so the eye goes down the canal to the light
shade = layer("vignette", own=True, blend="multiply", opacity=0.55)
apply([stroke(shade, [(-80, -80, 1), (W + 80, -80, 1)], base="glow", size=360, color="#6b5f86",
              density=0.6),
       stroke(shade, [(-80, H + 80, 1), (W + 80, H + 80, 1)], base="glow", size=420,
              color="#5d5a86", density=0.65),
       stroke(shade, [(-90, -60, 1), (-90, H + 60, 1)], base="glow", size=360, color="#6b5f86",
              density=0.5),
       stroke(shade, [(W + 90, -60, 1), (W + 90, H + 60, 1)], base="glow", size=360,
              color="#6b5f86", density=0.5)])
done(11)

tool("export_png", path=str(out / f"stage{stage}.png"))
frame()
if stage >= 99:
    tool("save_file", path=str(out / "jiangnan.sai2"))

proc.terminate()
