#!/usr/bin/env bash
# Xorg without a monitor but with the kernel's input devices, sumi with a
# white canvas, and a virtual pen (virtual_pen.py). Usage: pen_test.sh <out>
set -uo pipefail
out=$1; mkdir -p "$out/home"
app=$(ls "$PWD"/dist/*.AppImage); chmod +x "$app"
cat > "$out/xorg.conf" <<'CONF'
Section "Device"
    Identifier "dummy"
    Driver "dummy"
    VideoRam 256000
EndSection
Section "Monitor"
    Identifier "monitor"
    HorizSync 5-1000
    VertRefresh 5-200
    Modeline "1600x900" 118.25 1600 1696 1856 2112 900 903 908 934
EndSection
Section "Screen"
    Identifier "screen"
    Device "dummy"
    Monitor "monitor"
    DefaultDepth 24
    SubSection "Display"
        Depth 24
        Modes "1600x900"
        Virtual 1600 900
    EndSubSection
EndSection
CONF
sudo Xorg :78 -config "$out/xorg.conf" -logfile "$out/xorg.log" -noreset -ac -novtswitch \
    -sharevts > "$out/xorg.txt" 2>&1 &
sleep 4
export DISPLAY=:78 APPIMAGE_EXTRACT_AND_RUN=1 LANG=zh_CN.UTF-8
unset WAYLAND_DISPLAY XDG_CONFIG_HOME XDG_DATA_HOME
xdpyinfo 2>/dev/null | grep dimensions
openbox > "$out/openbox.txt" 2>&1 &
sleep 1
convert -size 1200x800 xc:white "$out/blank.png"
HOME="$out/home" "$app" "$out/blank.png" > "$out/sumi.txt" 2>&1 & 
sleep 25
sudo DISPLAY=:78 python3 scripts/linux/virtual_pen.py "$out"
code=$?
sudo chown -R "$(id -u)" "$out"
tail -30 "$out/sumi.txt"
pkill -x "AppRun|sumi"; sleep 1; sudo pkill -x Xorg
exit $code
