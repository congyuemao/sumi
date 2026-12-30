#!/usr/bin/env bash
# Prepare the local Ubuntu (run as root): a user for building, the packages the
# Linux scripts need, Rust, the AppImage tools and a clone of the branch linux.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
id dev >/dev/null 2>&1 || useradd -m -s /bin/bash dev
echo 'dev ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/dev; chmod 440 /etc/sudoers.d/dev
printf '[user]\ndefault=dev\n[boot]\nsystemd=true\n[interop]\nappendWindowsPath=false\n' > /etc/wsl.conf
apt-get -o Acquire::Retries=5 update -q
apt-get -o Acquire::Retries=5 install -qy build-essential pkg-config git curl ca-certificates file \
  xvfb openbox imagemagick fonts-noto-cjk fontconfig libxkbcommon-x11-0 mesa-vulkan-drivers \
  libegl1 libgl1-mesa-dri xserver-xorg-core xserver-xorg-video-dummy xserver-xorg-input-libinput \
  xinput x11-utils python3-evdev python3-pil kmod >/tmp/apt.log 2>&1 || { tail -30 /tmp/apt.log; exit 1; }
su - dev -c '
set -euo pipefail
git config --global --add safe.directory "*"
[ -x ~/.cargo/bin/cargo ] || curl --retry 5 -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal -c clippy
~/.cargo/bin/rustc -V
mkdir -p ~/appimage && cd ~/appimage
curl --retry 5 -fsSLO https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
curl --retry 5 -fsSLO https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
sha256sum -c <<SUMS
ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0  appimagetool-x86_64.AppImage
2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  runtime-x86_64
SUMS
chmod +x appimagetool-x86_64.AppImage
[ -d ~/sumi ] || git clone -q -b linux /mnt/c/Dev/sumi ~/sumi
git -C ~/sumi log --oneline -1
~/.cargo/bin/cargo fetch --locked --manifest-path ~/sumi/Cargo.toml 2>&1 | tail -2
'
echo SETUP-DONE
