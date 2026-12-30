#!/usr/bin/env bash
# tools/layout-matrix.ps1 for the local Ubuntu: the overflow pass at each
# window size and interface scale, three windows at a time, each on its own
# virtual screen with its own home folder.
set -uo pipefail
logs=/mnt/c/Dev/sumi/target/wsl/layout; rm -rf "$logs"; mkdir -p "$logs"
base=$HOME/out/layout; rm -rf "$base"; mkdir -p "$base"
exe=$HOME/sumi/target/package/release/sumi
one() {
  IFS=: read -r n name window scale <<<"$1"; d=$base/$name; mkdir -p "$d/home" "$d/out"
  Xvfb ":$n" -screen 0 1920x1080x24 +extension RANDR >/dev/null 2>&1 & x=$!
  sleep 1; DISPLAY=:$n openbox >/dev/null 2>&1 &
  sleep 1
  env -u WAYLAND_DISPLAY -u XDG_CONFIG_HOME -u XDG_DATA_HOME DISPLAY=":$n" HOME="$d/home" LANG=zh_CN.UTF-8 \
    WGPU_BACKEND=gl SUMI_SELFTEST="$d/out" SUMI_SELFTEST_ONLY=overflow SUMI_SELFTEST_SCALES="$scale" \
    SUMI_SELFTEST_UNTIMED=1 SUMI_WINDOW="$window" timeout 2400 "$exe" > "$d/log.txt" 2>&1
  code=$?; kill $x
  echo "$name exit $code $(grep -h 'checks passed' "$d/log.txt" | tail -1)"
  mkdir -p "$logs/$name"; cp "$d/log.txt" "$logs/$name/"; cp "$d/out/"*.png "$logs/$name/" 2>/dev/null
}
export -f one; export base logs exe
printf '%s\n' 81:max-100:1900x1040:100 82:max-125:1900x1040:125 83:max-150:1900x1040:150 84:max-200:1900x1040:200 \
  85:w1024-100:1024x700:100 86:w1024-125:1024x700:125 87:w1024-150:1024x700:150 88:w800-100:800x600:100 89:w800-125:800x600:125 |
  xargs -P 3 -I{} bash -c 'one {}'
grep -rhE 'CHECK FAIL' "$logs" | sort | uniq -c | sort -rn | cut -c1-260 | head -60
date
