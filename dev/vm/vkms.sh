#!/bin/bash
# Builds the module `vkms` for the kernel of the lab's ARM guest, whose distribution leaves it out. Runs in the image of
# dev/vm/Dockerfile.
#
#   vkms.sh <folder> <kernel release>    leaves vkms.ko in the folder, in which `config` is the guest's /proc/config.gz
set -euo pipefail
cd "$1"
release=$2 version=${2%%-*}
version=${version%.0}
if [ ! -f linux/.complete ]; then
    mkdir -p linux
    # Without the sources of most drivers, which are nine tenths of it. The first pattern that fits decides.
    curl -fsSL "https://cdn.kernel.org/pub/linux/kernel/v${version%%.*}.x/linux-$version.tar.xz" |
        tar -xJ -C linux --strip-components=1 --exclude='*/arch/*/boot/dts/*' --exclude='*/drivers/net/*.[ch]' \
            --exclude='*/drivers/media/*.c' --exclude='*/drivers/gpu/drm/amd/*.[ch]' --exclude='*/drivers/staging/*.c' \
            --exclude='*/drivers/scsi/*.[ch]' --exclude='*/sound/*.c' --exclude='*/fs/*.c' --exclude='*/tools/testing/*'
    touch linux/.complete
fi
cd linux
cp ../config .config
scripts/config --module DRM_VKMS --disable DEBUG_INFO_BTF
build() { make -s -j4 ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- KERNELRELEASE="$release" "$@"; }
build olddefconfig
build modules_prepare
# Without the kernel's own list of symbols, which a package of headers would have.
build KBUILD_MODPOST_WARN=1 M=drivers/gpu/drm/vkms modules
cp drivers/gpu/drm/vkms/vkms.ko ..
