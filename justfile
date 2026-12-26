# Every recipe runs in the build container, from inside it or from outside.
box := if env("DWERG_DEV", "") == "1" { "" } else { "dev/box " }
wlcs_box := if box == "" { "" } else { "DWERG_STAGE=wlcs dev/box " }

[private]
default:
    @just --list

# Everything a change has to pass.
ci: _forget lint test budgets

[private]
_forget:
    rm -rf artifacts/budgets artifacts/golden

# The format, and clippy without a warning.
lint:
    # Cargo builds the commit after the `#`, also when the one that Cargo.toml asks for is another.
    ! {{ box }}grep -nP '\brev=([0-9a-f]+)#(?!\1)' Cargo.lock
    {{ box }}cargo fmt --all --check
    {{ box }}cargo clippy --locked --workspace --all-targets --all-features -- --deny warnings
    # Alone, as they are shipped: in the whole workspace each crate has the features that any other asked for.
    {{ box }}cargo check --locked --package dwerg
    {{ box }}cargo check --locked --package dwerg-shell
    {{ box }}cargo check --locked --package dwerg-settings-app
    {{ box }}cargo check --locked --package dwerg-protocol --features client
    {{ box }}cargo check --locked --package dwerg-protocol --features server

# The programs the tests start.
build:
    {{ box }}cargo build --locked --workspace --bins --examples

# The tests, all or those nextest's arguments choose.
test *arguments: build
    {{ box }}cargo nextest run --no-fail-fast --locked --workspace {{ arguments }}

# The tests of the whole desktop in one module of tests/desk, like `just desk roles`.
desk module: (test "--package" "dwerg-test" "--test" "desk" module + "::")

# Mir's conformance suite, all of it or like `just wlcs 'XdgPopup*'`. Not in `ci`: it needs an image of its own.
wlcs tests="*":
    {{ wlcs_box }}crates/dwerg-wlcs/run.sh '{{ tests }}'

# Real apps, all of them or one like `just apps firefox`: they open, type, copy, paste and close, and artifacts/apps has
# a picture of each. Not in `ci`: it needs an image of its own.
apps app="":
    tests/apps/run.sh '{{ app }}'

# The films of the README, or those with this in their name, into artifacts/film. Not in `ci`: it needs the image of the apps.
film name="":
    tests/film/run.sh '{{ name }}'

# What Dwerg lends of GNOME's settings and takes over, with the real `dconf`. Not in `ci`, which has a script in its place: it
# needs an image of its own.
gnome:
    crates/dwerg-settings/tests/gnome/run.sh

# `just bless roles::`, or `just bless -E 'test(/popup/)'`. Look at the pictures first, in artifacts/golden. They are taken
# only when all of these tests have passed.
# Takes what some tests draw as the golden images of this architecture, and says which are new or changed.
[positional-arguments]
bless +tests:
    @{{ just_executable() }} _tests-by-name "$@"
    @{{ just_executable() }} build
    rm -rf artifacts/blessed
    DWERG_BLESS=1 {{ box }}cargo nextest run --no-fail-fast --locked --workspace "$@"
    {{ box }}cargo run --quiet --locked --package dwerg-test --bin dwerg-bless

# Any other option of nextest's, or nothing, would choose all of them.
[positional-arguments, private]
_tests-by-name *tests:
    @[ $# -gt 0 ] || { echo "which tests?" >&2; exit 1; }
    @for test in "$@"; do case "$test" in -E) ;; -* | "" | " "*) echo "not the name of a test: '$test'" >&2; exit 1 ;; esac; done

# What the last run of the tests measured, beside its limits.
budgets:
    {{ box }}cargo run --quiet --locked --package dwerg-test --bin dwerg-budgets
