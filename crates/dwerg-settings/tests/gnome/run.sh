#!/bin/sh
# The tests of what Dwerg lends of GNOME and takes over from it, with the real `dconf` and GNOME's own schemas.
set -eu
cd "$(dirname "$0")/../../../.."
dev/box
base=dwerg-ci:$(sha256sum dev/Dockerfile | cut -c1-16)
image=dwerg-gnome:$(cat dev/Dockerfile dev/gnome/Dockerfile | sha256sum | cut -c1-16)
docker image inspect "$image" >/dev/null 2>&1 || docker build --build-arg BASE="$base" --tag "$image" dev/gnome
tests=$(dev/box cargo test --locked --package dwerg-settings --test bridge --test import --no-run 2>&1 | tee /dev/stderr |
    sed -n 's/^ *Executable .*(\(.*\))$/\1/p')
for test in $tests; do
    # One at a time: a program that another test starts has the locks of this one too, until it runs.
    docker run --rm --init --name "dwerg-gnome-$$" --network none --cpus "${DWERG_CPUS:-4}" --cpu-shares 256 \
        -e DWERG_DCONF=real -v "$PWD:/src" "$image" nice -n 19 "/src/$test" --test-threads 1
done
