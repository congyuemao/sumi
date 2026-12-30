#!/usr/bin/env bash
# The packaged AppImage on a virtual screen: does it start as a user would
# start it, and does the window self-test pass? Usage: window_test.sh <out>
set -uo pipefail
out=$1; mkdir -p "$out/home" "$out/selftest"
app=$(ls "$PWD"/dist/*.AppImage); chmod +x "$app"
export DISPLAY=:77 HOME="$out/home" APPIMAGE_EXTRACT_AND_RUN=1 LANG=zh_CN.UTF-8
unset WAYLAND_DISPLAY XDG_CONFIG_HOME XDG_DATA_HOME
# The GPU checks need compute shaders. Mesa's processor-drawn Vulkan has them;
# an OpenGL adapter may not (WSL's), and sumi then draws on the CPU instead.
export WGPU_BACKEND=vulkan
Xvfb :77 -screen 0 1600x1000x24 +extension RANDR > "$out/xvfb.txt" 2>&1 &
sleep 2; openbox > "$out/openbox.txt" 2>&1 &
sleep 1
failed=0

# As a user: a picture on the command line, no self-test.
convert -size 900x600 xc:white "$out/blank.png"
"$app" "$out/blank.png" > "$out/start.txt" 2>&1 & start=$!
sleep 25
import -window root "$out/start.png"
if kill -0 $start 2>/dev/null; then echo "start: running"; else echo "start: ENDED"; failed=1; fi
kill $start 2>/dev/null; pkill -x "AppRun|sumi"; sleep 2
echo "files it wrote:"; (cd "$HOME" && find . -type f | grep -v builtin/ | head -20)
if [ ! -d "$HOME/.local/share/sumi" ]; then echo "no data folder"; failed=1; fi

SUMI_SELFTEST="$out/selftest" SUMI_SELFTEST_SKIP=overflow SUMI_SELFTEST_UNTIMED=1 SUMI_WINDOW=1400x900 \
    timeout 5000 "$app" > "$out/selftest.txt" 2>&1
code=$?
echo "self-test exit $code"
grep -h 'checks passed' "$out/selftest.txt" | tail -1
grep -hE 'FAILED|panicked' "$out/selftest.txt" | cut -c1-400 | head -60
[ $code -eq 0 ] || failed=1
exit $failed
