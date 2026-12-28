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
# Keep the builds in one slot on shared hosts.
# Painting the pictures of the set takes minutes without the two optimisations.
test=$(dev/box sh -ec '
    cargo build --quiet --locked --package dwerg-test --package dwerg-shell --package dwerg-portal --bins --example stage
    cargo test --config profile.dev.package.dwerg-test.opt-level=2 --config profile.dev.package.image.opt-level=2 \
        --locked --package dwerg-test --test film --no-run
' 2>&1 | tee /dev/stderr | sed -n 's/^ *Executable .*(\(.*\))$/\1/p')
[ -x "$test" ]
box="docker run --rm --init --cpus 4 --cpu-shares 256 --network none --shm-size 1g --tmpfs /tmp:exec,size=1g -v $PWD:/src $(tests/apps/portal | tr '\n' ' ')"
# Each in a container of its own: a desktop waits until all programs beside it are at rest.
$box --name dwerg-film-$$-list "$image" "/src/$test" --list --format terse "${1-}" | sed -n 's/: test$//p' |
    xargs -I{} $box --name dwerg-film-$$-take -e DWERG_PATIENCE=90 -e LP_NUM_THREADS=2 -e RAYON_NUM_THREADS=4 -e FILM_APPS="/src/$apps" "$image" nice -n 19 "/src/$test" --nocapture --exact {}
for film in pip-dark pip-light hero-dark hero-light layouts-dark layouts-light music-dark music-light notifications-dark notifications-light unlock-dark unlock-light \
    welcome-dark welcome-light search-dark search-light; do
    [ "artifacts/film/$film.mkv" -nt "$test" ] || continue
    mode=auto
    encoder=libwebp_anim
    quality=72
    filter=scale=1200:-1:flags=lanczos
    case "$film" in
        # Small changes against a previous frame leave the outlines of the windows on the blurred wallpaper.
        unlock-*)
            mode=vfr
            encoder=libwebp
            filter="mpdecimate=max=28:hi=0:lo=0:frac=0,$filter,format=bgra"
            quality=76
            ;;
        welcome-*|search-*)
            mode=vfr
            encoder=libwebp
            filter="fps=25,mpdecimate=max=14:hi=0:lo=0:frac=0,$filter,format=bgra"
            quality=82
            ;;
        music-*) filter="fps=25,$filter"; quality=92 ;;
        notifications-*) filter="fps=25,$filter"; quality=98 ;;
    esac
    $box --name dwerg-film-$$-encode "$image" ffmpeg -y -loglevel error -i "/src/artifacts/film/$film.mkv" -vf "$filter" \
        -fps_mode "$mode" -c:v "$encoder" -quality "$quality" -compression_level 5 -loop 0 "/src/docs/images/$film.webp"
done
for still in emoji-dark emoji-light; do
    [ "artifacts/film/$still.png" -nt "$test" ] || continue
    $box --name dwerg-film-$$-encode "$image" ffmpeg -y -loglevel error -i "/src/artifacts/film/$still.png" -c:v libwebp -quality 92 \
        "/src/docs/images/$still.webp"
done
for name in dark light; do
    [ "artifacts/film/accepted-$name.mkv" -nt "$test" ] || continue
    $box --name dwerg-film-$$-encode "$image" sh /src/tests/film/arrival.sh "$name"
done
