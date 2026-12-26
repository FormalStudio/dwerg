#!/bin/sh
# Real apps in the compositor, all of them or those whose test has this in its name.
set -eu
cd "$(dirname "$0")/../.."
dev/box
base=dwerg-ci:$(sha256sum dev/Dockerfile | cut -c1-16)
image=dwerg-apps:$(cat dev/Dockerfile dev/apps/Dockerfile | sha256sum | cut -c1-16)
docker image inspect "$image" >/dev/null 2>&1 || docker build --build-arg BASE="$base" --tag "$image" dev/apps
dev/box cargo build --quiet --locked --package dwerg-test --package dwerg-portal --package dwerg-shell \
    --bins --example stage
CARGO_TARGET_DIR=target/apps dev/box cargo build --quiet --locked --manifest-path tests/apps/nativedesktop/Cargo.toml
tests=$(dev/box cargo test --locked --package dwerg-test --test apps --no-run 2>&1 | tee /dev/stderr |
    sed -n 's/^ *Executable .*(\(.*\))$/\1/p')
# Nothing goes out: a browser asks its maker for things as soon as it runs.
exec docker run --rm --init --name "dwerg-apps-$$" --network none --shm-size 1g --cpus "${DWERG_CPUS:-4}" --cpu-shares 256 \
    -v "$PWD:/src" $(tests/apps/portal) "$image" nice -n 19 "/src/$tests" --nocapture --test-threads 1 "${1-}"
