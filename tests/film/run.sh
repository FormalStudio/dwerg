#!/bin/sh
# The films of the README, all of them or those whose name has this in it. They go to artifacts/film,
# and those that the README has to docs/images.
set -eu
cd "$(dirname "$0")/../.."
dev/box
base=dwerg-ci:$(sha256sum dev/Dockerfile | cut -c1-16)
image=dwerg-apps:$(cat dev/Dockerfile dev/apps/Dockerfile | sha256sum | cut -c1-16)
docker image inspect "$image" >/dev/null 2>&1 || docker build --build-arg BASE="$base" --tag "$image" dev/apps
apps=target/film/apps/bin
app() {
    [ -x "$apps/$1" ] || CARGO_TARGET_DIR=target/film CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_OPT_LEVEL=1 \
        dev/box cargo install --locked --git "https://github.com/FormalStudio/$2" --rev "$3" --root target/film/apps "$1"
}
app notes NativeDesktop "$(sed -n 's/^nd-adwaita = .*rev = "\(.*\)".*/\1/p' Cargo.toml)"
app trove trove 6183c84
dev/box cargo build --quiet --locked --package dwerg-test --package dwerg-shell --package dwerg-portal --bins --example stage
# It paints the pictures of the set, which takes minutes without this.
fast="--config profile.dev.package.dwerg-test.opt-level=2 --config profile.dev.package.image.opt-level=2"
test=$(dev/box cargo test $fast --locked --package dwerg-test --test film --no-run 2>&1 | tee /dev/stderr |
    sed -n 's/^ *Executable .*(\(.*\))$/\1/p')
box="docker run --rm --init --network none --shm-size 1g -v $PWD:/src $(tests/apps/portal | tr '\n' ' ')"
# Each in a container of its own: a desktop waits until all programs beside it are at rest.
$box "$image" "/src/$test" --list --format terse "${1-}" | sed -n 's/: test$//p' |
    xargs -P 3 -I{} $box --cpus 4 --cpu-shares 256 -e FILM_APPS="/src/$apps" "$image" nice -n 19 "/src/$test" --nocapture --exact {}
for film in hero-dark hero-light layouts-dark layouts-light; do
    [ "artifacts/film/$film.mkv" -nt "$test" ] || continue
    $box "$image" ffmpeg -y -loglevel error -i "/src/artifacts/film/$film.mkv" -vf scale=1200:-1:flags=lanczos \
        -c:v libwebp_anim -quality 72 -compression_level 5 -loop 0 "/src/docs/images/$film.webp"
done
