#!/usr/bin/env bash
# Build the Linux packages into dist/:
#
#   sumi-<version>-linux-x86_64.AppImage   the window, one file
#   sumi-<version>-linux-x86_64.tar.gz     both programs and the documents
#
#   scripts/linux/package.sh [--skip-build]
#
# Build on the oldest system the programs should start on: they need at
# least the glibc of the build machine (checked below).
# APPIMAGETOOL and APPIMAGE_RUNTIME name the two files of the AppImage
# project; .github/workflows/linux.yml downloads them and checks their sums.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
: "${APPIMAGETOOL:?path of appimagetool}" "${APPIMAGE_RUNTIME:?path of the type 2 runtime}"
max_glibc=2.35

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
test -n "$version"
name="sumi-$version-linux-x86_64"
target="$root/target/package"
cargo_home=${CARGO_HOME:-$HOME/.cargo}

if [ "${1:-}" != --skip-build ]; then
    # fixed names instead of this machine's paths in messages and backtraces
    RUSTFLAGS="--remap-path-prefix=$root=sumi --remap-path-prefix=$cargo_home=cargo" \
        CARGO_TARGET_DIR="$target" cargo build --release --locked -p sumi-app -p sumi-mcp
fi

stage="$root/dist/$name"
appdir="$root/dist/sumi.AppDir"
for old in "$stage" "$appdir" "$stage.tar.gz" "$stage.AppImage"; do
    if [ -e "$old" ]; then echo "$old already exists" >&2; exit 1; fi
done
mkdir -p "$stage" "$appdir/usr/bin" "$appdir/usr/share/doc/sumi"

for program in sumi sumi-mcp; do
    install -m 755 "$target/release/$program" "$stage/"
    needs=$(objdump -T "$stage/$program" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
    echo "$program needs $needs"
    if [ "$(printf '%s\n' "${needs#GLIBC_}" "$max_glibc" | sort -V | tail -1)" != "$max_glibc" ]; then
        echo "$program needs a newer glibc than $max_glibc" >&2; exit 1
    fi
    for leak in "$root" "$cargo_home"; do
        if grep -qF "$leak" "$stage/$program"; then
            echo "$program contains the build path $leak" >&2; exit 1
        fi
    done
done
cp LICENSE THIRD-PARTY-NOTICES.md CHANGELOG.md CHANGELOG.zh-CN.md "$stage/"
cp guide/linux.md "$stage/README.md"
cp guide/linux.zh-CN.md "$stage/README.zh-CN.md"
# the list needs the manifests of every crate in Cargo.lock, tests included
cargo fetch --locked
SUMI_LICENSE_TARGET=x86_64-unknown-linux-gnu \
    python3 -I scripts/third_party_licenses.py "$stage/THIRD-PARTY-LICENSES.txt" --check
tar -C dist --owner=0 --group=0 -czf "$stage.tar.gz" "$name"

install -m 755 "$stage/sumi" "$appdir/usr/bin/"
cp "$stage"/*.md "$stage"/*.txt "$stage/LICENSE" "$appdir/usr/share/doc/sumi/"
cp scripts/linux/sumi.desktop scripts/linux/sumi.svg "$appdir/"
ln -s sumi.svg "$appdir/.DirIcon"
ln -s usr/bin/sumi "$appdir/AppRun"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream \
    --runtime-file "$APPIMAGE_RUNTIME" "$appdir" "$stage.AppImage"
rm -r "$appdir" "$stage"
(cd dist && sha256sum "$name".* | tee "$name.sha256")
