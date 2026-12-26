#!/usr/bin/env bash
# Builds what runs on the g815's screens into target/two-gpus, in the build container: build.sh, from anywhere.
# With a slot of dev/box, as it compiles Dwerg as well.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=target/two-gpus
mkdir -p "$out"
[ "${1-}" = window ] || dev/box cargo build --locked --release -p dwerg-tty --example dwerg-tty-desk --features test-control
[ "${1-}" = window ] || cp target/release/examples/dwerg-tty-desk "$out/"
DWERG_SLOTS=0 DWERG_STAGE=dev dev/box sh -euc '
# The image has the loader without its headers, and the container is gone afterwards.
pacman -Sy --noconfirm --needed vulkan-headers > /dev/null
out=/src/target/two-gpus; cd /src/spikes/two-gpus
xml=/usr/share/wayland-protocols/stable/presentation-time/presentation-time.xml
wayland-scanner client-header $xml $out/presentation-time.h
wayland-scanner private-code $xml $out/presentation-time.c
for part in vert frag; do glslc --target-env=vulkan1.3 load.$part -o $out/load.$part.spv; done
libs="sdl3 vulkan wayland-client egl glesv2 gbm libdrm"
cc -O2 -I $out window.c $out/presentation-time.c -o $out/window $(pkg-config --cflags --libs $libs) -lpthread -lm & window=$!
cc -O2 -mclflushopt probe.c -o $out/probe $(pkg-config --cflags --libs egl glesv2 gbm libdrm vulkan) -lpthread -lm
wait $window
'
ls -l "$out"
