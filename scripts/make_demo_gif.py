"""Turn the frames from a painting script's `--frames` into an animation.

    python -I scripts/make_demo_gif.py <frames folder> <out.gif> [width] [max frames]

Starts on the empty paper, plays the strokes, holds the finished picture and
loops. With more frames than `max frames`, evenly spaced ones are kept (always
the last). All frames share one palette built from the finished picture and a few
frames on the way, so the colors do not flicker between frames.
"""
import sys
from pathlib import Path

from PIL import Image

src, dst = Path(sys.argv[1]), Path(sys.argv[2])
width = int(sys.argv[3]) if len(sys.argv) > 3 else 800
limit = int(sys.argv[4]) if len(sys.argv) > 4 else 0
files = sorted(src.glob("*.png"))
if not files:
    raise SystemExit(f"no frames in {src}")
if limit and len(files) > limit:
    files = [files[round(i * (len(files) - 1) / (limit - 1))] for i in range(limit)]


def load(p):
    im = Image.open(p).convert("RGB")
    return im.resize((width, round(im.height * width / im.width)), Image.LANCZOS)


frames = [load(p) for p in files]
paper = Image.new("RGB", frames[0].size, frames[0].getpixel((2, 2)))  # the bare paper
frames.insert(0, paper)

# One palette for all frames: sample the finished picture plus frames along the way.
picks = [frames[-1]] + frames[1:-1:max(1, len(frames) // 6)]
sheet = Image.new("RGB", (width, frames[0].height * len(picks)))
for i, f in enumerate(picks):
    sheet.paste(f, (0, i * frames[0].height))
pal = sheet.quantize(colors=255, method=Image.Quantize.MEDIANCUT)
q = [f.quantize(palette=pal, dither=Image.Dither.FLOYDSTEINBERG) for f in frames]

durations = [700] + [90] * (len(q) - 2) + [3500]
q[0].save(dst, save_all=True, append_images=q[1:], duration=durations, loop=0,
          optimize=True, disposal=1)
print(f"{dst}: {len(q)} frames, {sum(durations) / 1000:.1f} s, {dst.stat().st_size / 1e6:.2f} MB")
