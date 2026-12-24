# Every recipe runs in the build container, from inside it or from outside.
box := if env("DWERG_DEV", "") == "1" { "" } else { "dev/box " }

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

# The programs the tests start.
build:
    {{ box }}cargo build --locked --workspace --bins --examples

# The tests, all or those nextest's arguments choose.
test *arguments: build
    {{ box }}cargo nextest run --locked --workspace {{ arguments }}

# The tests of the whole desktop in one module of tests/desk, like `just desk roles`.
desk module: (test "--package" "dwerg-test" "--test" "desk" module + "::")

# Takes what the tests drew just now as the golden images of this architecture. Look at them first, in artifacts/golden.
bless *arguments: build
    DWERG_BLESS=1 {{ box }}cargo nextest run --locked --workspace {{ arguments }}

# What the last run of the tests measured, beside its limits.
budgets:
    {{ box }}cargo run --quiet --locked --package dwerg-test --bin dwerg-budgets
