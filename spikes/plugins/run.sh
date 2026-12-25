#!/bin/bash
# Builds the candidates, runs the hostile-plugin tests and prints the tables of docs/research/plugins.md.
# One step only: run.sh build | test | measure
set -euo pipefail
cd "$(dirname "$0")"
steps=${*:-build test measure}
if [ ! -f /.dockerenv ]; then
  exec docker run --rm -v "$(git rev-parse --show-toplevel)":/src -v "${DWERG_CACHE:-dwerg-box}:/cache" \
    -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}" -w /src/spikes/plugins dwerg-dev nice ./run.sh $steps
fi
for step in $steps; do
  case $step in
    build) ./build.sh >&2 ;;
    test) cargo test --quiet -p proto -p shell --target-dir target/tests >&2 ;;
    measure) target/shell/release/shell ;;
  esac
done
