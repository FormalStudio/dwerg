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
    {{ box }}cargo fmt --all --check
    {{ box }}cargo clippy --locked --workspace --all-targets --all-features -- --deny warnings
    # Alone, as they are shipped: in the whole workspace each crate has the features that any other asked for.
    {{ box }}cargo check --locked --package dwerg
    {{ box }}cargo check --locked --package dwerg-shell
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

# Takes what the tests drew just now as the golden images of this architecture. Look at them first, in artifacts/golden.
bless *arguments: build
    DWERG_BLESS=1 {{ box }}cargo nextest run --no-fail-fast --locked --workspace {{ arguments }}

# What the last run of the tests measured, beside its limits.
budgets:
    {{ box }}cargo run --quiet --locked --package dwerg-test --bin dwerg-budgets
