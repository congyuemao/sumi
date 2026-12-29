"""Draw with a virtual tablet and check that pressure reaches the canvas.

  sudo python3 scripts/linux/virtual_pen.py <folder for the pictures>

Run it beside a running sumi with a blank white canvas in front, in an X
session that reads its input devices from the kernel (Xorg, not Xvfb). The
pen is a uinput device with the axes of a real one, so its events take the
whole way: kernel, libinput, X server, sumi. It moves the real pointer of
that session; .github/workflows/linux.yml runs it on a throw-away machine.

Three strokes: light, heavy, and one that gets heavier. The heavy one has to
come out clearly thicker than the light one, and the last has to widen.
"""
import os
import subprocess
import sys
import time

from evdev import AbsInfo, UInput, ecodes as e
from PIL import Image, ImageChops

X_MAX, Y_MAX, P_MAX = 52700, 29600, 8191
OUT = sys.argv[1]


def device():
    axes = [
        (e.ABS_X, AbsInfo(0, 0, X_MAX, 0, 0, 100)),
        (e.ABS_Y, AbsInfo(0, 0, Y_MAX, 0, 0, 100)),
        (e.ABS_PRESSURE, AbsInfo(0, 0, P_MAX, 0, 0, 0)),
        (e.ABS_TILT_X, AbsInfo(0, -60, 60, 0, 0, 57)),
        (e.ABS_TILT_Y, AbsInfo(0, -60, 60, 0, 0, 57)),
    ]
    keys = [e.BTN_TOOL_PEN, e.BTN_TOOL_RUBBER, e.BTN_TOUCH, e.BTN_STYLUS, e.BTN_STYLUS2]
    return UInput({e.EV_KEY: keys, e.EV_ABS: axes}, name="sumi virtual pen",
                  vendor=0x28BD, product=0x0F0F, version=1, input_props=[e.INPUT_PROP_DIRECT])


def at(pen, x, y, pressure):
    pen.write(e.EV_ABS, e.ABS_X, round(x * X_MAX))
    pen.write(e.EV_ABS, e.ABS_Y, round(y * Y_MAX))
    pen.write(e.EV_ABS, e.ABS_PRESSURE, round(pressure * P_MAX))


def stroke(pen, y, pressure, x0=0.45, x1=0.75, steps=120):
    """Hover in, press, move, lift, leave."""
    pen.write(e.EV_KEY, e.BTN_TOOL_PEN, 1)
    for i in range(10):
        at(pen, x0 - 0.01 + i * 0.001, y, 0)
        pen.syn()
        time.sleep(0.01)
    for i in range(steps + 1):
        t = i / steps
        at(pen, x0 + (x1 - x0) * t, y, pressure(t))
        if i == 0:
            pen.write(e.EV_KEY, e.BTN_TOUCH, 1)
        pen.syn()
        time.sleep(0.01)
    at(pen, x1, y, 0)
    pen.write(e.EV_KEY, e.BTN_TOUCH, 0)
    pen.syn()
    time.sleep(0.1)
    pen.write(e.EV_KEY, e.BTN_TOOL_PEN, 0)
    pen.syn()
    time.sleep(0.5)


def picture(name):
    path = os.path.join(OUT, name)
    subprocess.run(["import", "-window", "root", path], check=True)
    return Image.open(path).convert("L")


def thickness(changed, y, t):
    """Changed pixels of the column at `t` along the stroke at height `y`."""
    w, h = changed.size
    x = round((0.45 + 0.3 * t) * w)
    band = range(round((y - 0.06) * h), round((y + 0.06) * h))
    return sum(changed.getpixel((x, row)) > 40 for row in band)


def main():
    pen = device()
    time.sleep(3)  # until the X server has taken it up
    print(subprocess.run(["xinput", "list"], capture_output=True, text=True).stdout)
    # libinput lists the pen once it has come near
    pen.write(e.EV_KEY, e.BTN_TOOL_PEN, 1)
    at(pen, 0.6, 0.2, 0)
    pen.syn()
    time.sleep(0.5)
    pen.write(e.EV_KEY, e.BTN_TOOL_PEN, 0)
    pen.syn()
    time.sleep(1)
    print(subprocess.run(["xinput", "list"], capture_output=True, text=True).stdout)
    before = picture("pen-before.png")
    stroke(pen, 0.35, lambda t: 0.15)
    stroke(pen, 0.50, lambda t: 1.0)
    stroke(pen, 0.65, lambda t: 0.05 + 0.95 * t)
    time.sleep(1)
    changed = ImageChops.difference(before, picture("pen-after.png"))
    light, heavy = thickness(changed, 0.35, 0.5), thickness(changed, 0.50, 0.5)
    start, end = thickness(changed, 0.65, 0.15), thickness(changed, 0.65, 0.9)
    first = max(thickness(changed, 0.35, t / 100) for t in range(6))
    print(f"light {light}, heavy {heavy}; rising {start} -> {end}; light stroke's start {first}")
    ok = light > 0 and heavy >= light * 1.5 and end >= start * 1.5
    # a stroke that began before its pressure arrived would start in a blob
    ok = ok and first <= light + 2
    pen.close()
    print("PASS" if ok else "FAIL")
    sys.exit(0 if ok else 1)


main()
