#!/bin/bash
# Builds QEMU for the lab from its release tarball. Runs on the VM host (macOS, Apple silicon).
#
#   qemu.sh <lab dir>    leaves <lab dir>/qemu/bin/qemu-system-aarch64
#
# Homebrew's bottle only runs from /opt/homebrew, which is not ours on the shared Mac, so this
# builds the one target the lab needs. meson, ninja, glib and pixman come from the spec's Homebrew.
set -euo pipefail
lab=$1
brew=${LAB_BREW:-/opt/fspec-brew}
export PATH=$brew/bin:/usr/bin:/bin:/usr/sbin:/sbin

qemu=11.2.0
qemu_sha=baae6eac4a6dbeffaff194e23f0fe7f72514480071bb2d0f0e9b70c3b4aaded5
slirp=4.9.9
slirp_sha=687025a9920bbb2ac22359b7fba0a29f445d2707d40e3177b1c4609f5cadf2e3

stamp=$lab/qemu/version
want="qemu $qemu, libslirp $slirp"
if [ "$(cat "$stamp" 2>/dev/null)" = "$want" ]; then
    echo "$want is built"
    exit 0
fi

src=$lab/src
mkdir -p "$src"
fetch() {
    [ -f "$src/$1" ] || curl -fsSL --retry 3 -o "$src/$1" "$2"
    echo "$3  $src/$1" | shasum -a 256 -c - >/dev/null
}
fetch qemu.tar.xz "https://download.qemu.org/qemu-$qemu.tar.xz" "$qemu_sha"
fetch slirp.tar.gz "https://gitlab.freedesktop.org/slirp/libslirp/-/archive/v$slirp/libslirp-v$slirp.tar.gz" "$slirp_sha"

# QEMU's configure breaks on a space in the working directory, and the external disk's real path
# has one, so the compile happens in a temporary folder and only the result goes to the lab.
work=$(mktemp -d "${TMPDIR:-/tmp}/dwerg-lab-qemu.XXXXXX")
trap 'rm -rf "${work:?}"' EXIT
rm -rf "${lab:?}/qemu"
tar -xf "$src/slirp.tar.gz" -C "$work"
tar -xf "$src/qemu.tar.xz" -C "$work"

meson setup --prefix "$lab/qemu" --default-library static --buildtype release \
    "$work/libslirp-v$slirp/build" "$work/libslirp-v$slirp"
ninja -C "$work/libslirp-v$slirp/build" install

export PKG_CONFIG_PATH=$lab/qemu/lib/pkgconfig
mkdir -p "$work/qemu-$qemu/build"
cd "$work/qemu-$qemu/build"
../configure --prefix="$lab/qemu" --target-list=aarch64-softmmu --without-default-features \
    --enable-hvf --enable-slirp --enable-pixman --enable-tools --enable-fdt=internal \
    --disable-docs --disable-werror
ninja
ninja install

"$lab/qemu/bin/qemu-system-aarch64" --version | head -1
echo "$want" >"$stamp"
