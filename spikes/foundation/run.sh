#!/usr/bin/env bash
# The foundation spike, start to finish: spikes/foundation/run.sh [output.json, relative to the repo, [part...]]
# BUILD_ONLY=1 stops after the build. The parts are named in measure.py.
# Needs the dwerg-dev image (dev/Dockerfile) and a NativeDesktop checkout with the pinned revision.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
nd=${ND:-$repo/../nativedesktop}
rev=b284f5c5
vendor=$repo/target/spike-vendor
if [ "$(cat "$vendor/.stamp" 2>/dev/null)" != "$rev $(sha1sum < "$repo/spikes/foundation/gpui-shell-role.patch")" ]; then
  # A half-patched tree cannot be patched again, so a stale one is unpacked anew.
  rm -rf "$repo/target/spike-vendor"
  mkdir -p "$vendor"
  v=crates/nd-gpui/vendor
  git -C "$nd" archive "$rev" "$v/gpui-pre" "$v/gpui-pre-linux" "$v/gpui-pre-wgpu" | tar x -C "$vendor" --strip-components=3
  patch -s -p1 -d "$vendor" < "$repo/spikes/foundation/gpui-shell-role.patch"
  mkdir -p "$vendor/gpui-pre-linux/protocols"
  cp "$repo/spikes/foundation/protocol/dwerg-shell-spike-v1.xml" "$vendor/gpui-pre-linux/protocols/"
  echo "$rev $(sha1sum < "$repo/spikes/foundation/gpui-shell-role.patch")" > "$vendor/.stamp"
fi
# The build gives way to everything else on the host. The measurement does not, or it would measure the limits.
# The toolchain lives in a volume other containers install into as well, so one at a time.
run() { docker run --rm --init -v "$repo:/src" -v "${DWERG_CACHE:-dwerg-box}:/cache" -e CARGO_TARGET_DIR=/src/target/spike -w /src/spikes/foundation "$@"; }
run --cpus 4 --cpu-shares 256 -e CARGO_BUILD_JOBS=4 dwerg-dev bash -c '
  set -e
  flock /cache/.rustup.lock cargo --version
  nice -n 19 cargo build --release --locked'
[ -n "${BUILD_ONLY:-}" ] || run dwerg-dev python3 measure.py "/src/${1:-artifacts/foundation.json}" "${@:2}"
