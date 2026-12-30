#!/usr/bin/env bash
# The jobs of .github/workflows/linux.yml, in the local Ubuntu (user dev).
#   check.sh pull | test | package | window | pen
# Logs go to C:\Dev\sumi\target\wsl\<job>\.
set -uo pipefail
. ~/.cargo/env
logs=/mnt/c/Dev/sumi/target/wsl; mkdir -p "$logs"
export CARGO_TERM_COLOR=never APPIMAGETOOL=$HOME/appimage/appimagetool-x86_64.AppImage APPIMAGE_RUNTIME=$HOME/appimage/runtime-x86_64
cd ~/sumi
# WSL's D3D12 driver crashes when a thread that used it ends after it was unloaded:
# draw with the processor, as on GitHub.
export LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe
case "$1" in
pull) git fetch -q origin linux && git checkout -q -B linux origin/linux && git status --short | head; git log --oneline -1 ;;
test)
  nice cargo clippy --locked --workspace --all-targets -- -D warnings > "$logs/clippy.log" 2>&1; echo "clippy exit $?"
  nice cargo test --locked --workspace --release --no-fail-fast > "$logs/test.log" 2>&1; echo "test exit $?"
  grep '^test result' "$logs/test.log" | awk '{p+=$4;f+=$6;i+=$8} END{print "passed",p,"failed",f,"ignored",i}'
  grep -E '^test .*FAILED|panicked at|^error' "$logs/test.log" | head -20 ;;
package)
  rm -rf dist; nice bash scripts/linux/package.sh > "$logs/package.log" 2>&1; echo "package exit $?"; tail -5 "$logs/package.log"; ls -la dist ;;
window|pen)
  out=$HOME/out/$1; rm -rf "$out"; mkdir -p "$out"
  bash "scripts/linux/$1_test.sh" "$out" 2>&1 | tee "$out/summary.txt"; code=${PIPESTATUS[0]}
  rm -rf "$logs/$1"; mkdir -p "$logs/$1"; cp -r "$out/." "$logs/$1/" 2>/dev/null; echo "$1 exit $code" ;;
esac
date
