#!/bin/sh
# Runs wlcs and compares the tests that fail with failures.txt: `just wlcs`, or `just wlcs 'XdgPopup*'` for some of them.
set -eu
cd "$(dirname "$0")/../.."
# wlcs draws into more surfaces before their first configure than the image's edits see to: layer surfaces, and windows and
# popups that a test makes by hand. It is here since another Dockerfile is another image for the golden pictures as well.
patch=$PWD/crates/dwerg-wlcs/configure.patch
if ! git -C /opt/wlcs apply --reverse --check "$patch" 2>/dev/null; then
    git -C /opt/wlcs apply "$patch"
    make -C /opt/wlcs -j"${CARGO_BUILD_JOBS:-4}" wlcs >/tmp/make 2>&1 || { tail -40 /tmp/make; exit 1; }
fi
cargo build --quiet --locked --package dwerg-wlcs
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR
out=target/wlcs
mkdir -p "$out"
rm -f "$out/result.json"
/opt/wlcs/wlcs "$PWD/target/debug/libdwerg_wlcs.so" --gtest_filter="${1:-*}" --gtest_output="json:$out/result.json" \
    >"$out/log" 2>&1 || true
[ -s "$out/result.json" ] || { tail -40 "$out/log"; echo "wlcs did not come to its end" >&2; exit 1; }

tests() { jq -r ".testsuites[] | .testsuite[] | select($1) | .classname + \".\" + .name" "$out/result.json" | sort; }
tests true >"$out/all"
tests '.failures and (.["wlcs-skip-test"] | not)' >"$out/failed"
sed '/^#/d; /^$/d' crates/dwerg-wlcs/failures.txt | sort | comm -12 - "$out/all" >"$out/expected"
echo "$(wc -l <"$out/all") tests, $(tests '.["wlcs-skip-test"]' | wc -l) skipped, $(wc -l <"$out/failed") failed"
if ! diff "$out/expected" "$out/failed" >"$out/diff"; then
    sed -n 's/^> /fails: /p; s/^< /passes now: /p' "$out/diff"
    exit 1
fi
