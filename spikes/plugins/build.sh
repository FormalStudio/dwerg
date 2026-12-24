#!/bin/bash
# Builds every candidate into out/, or only the parts named. Runs inside the dwerg-dev container.
set -euo pipefail
cd "$(dirname "$0")"
rustup target list --installed | grep -q wasm32-wasip2 || rustup target add wasm32-wasip2
rustup target list --installed | grep -q wasm32-unknown-unknown || rustup target add wasm32-unknown-unknown
mkdir -p out/bin out/plugins out/logs

runner() {
  cargo build --release -p runner ${2:+--features "$2"} --target-dir "target/$1"
  install -s "target/$1/release/runner" "out/bin/runner-$1"
}

plugins() {
  local wasm target=target/plugins
  for hostile in "" hostile; do
    local name=${hostile:-indicator}
    cargo build --profile plugin -p plugin-rs --target-dir $target --features "$hostile"
    install $target/plugin/plugin-rs "out/bin/$name"
    cargo rustc --profile plugin -p plugin-rs --lib --crate-type cdylib --target-dir $target --target wasm32-wasip2 --features "component $hostile"
    cp $target/wasm32-wasip2/plugin/plugin_rs.wasm "out/plugins/$name.wasm"
    cargo rustc --profile plugin -p plugin-rs --lib --crate-type cdylib --target-dir $target --target wasm32-unknown-unknown --features "core $hostile"
    wasm=$target/wasm32-unknown-unknown/plugin/plugin_rs.wasm
    cp $wasm "out/plugins/$name.core"
  done
}

componentize() {
  local release=componentize-qjs-v0.7.0-x86_64-unknown-linux-gnu.tar.gz
  local tool=target/componentize
  if [ ! -d $tool ]; then
    mkdir -p $tool.part
    curl -sSfL -o $tool.part/$release "https://github.com/andreiltd/componentize-qjs/releases/download/v0.7.0/$release"
    echo "45e4200bc1ee8f9a44b68c81c22f116742bfe8969a613671e314a7d143eecae1  $tool.part/$release" | sha256sum -c
    tar --no-same-owner -xzf $tool.part/$release -C $tool.part
    mv $tool.part $tool
  fi
  # componentize-qjs resolves "dwerg" the way npm does.
  local stage=target/componentize-stage
  mkdir -p $stage/node_modules/dwerg
  cp plugin-js/{indicator,component,component-entry}.js $stage
  cp plugin-js/dwerg.js $stage/node_modules/dwerg/index.js
  echo '{"name":"dwerg","type":"module","main":"index.js"}' >$stage/node_modules/dwerg/package.json
  tool=$(realpath "$(find $tool -name componentize-qjs -type f)")
  (cd $stage && "$tool" --wit ../../wit --js component-entry.js --sync --opt-size --stub-wasi --minify \
    -o ../../out/plugins/indicator-js.wasm)
}

wanted=" ${*:-none quickjs wasmi wasmtime wasmtime-jit plugins componentize shell tests} "
jobs=()
start() {
  local name=$1
  shift
  [[ $wanted == *" $name "* ]] || return 0
  "$@" >"out/logs/$name.log" 2>&1 &
  jobs+=("$name:$!")
}
start none runner none
start quickjs runner quickjs quickjs
start wasmi runner wasmi wasmi
start wasmtime runner wasmtime wasmtime
start wasmtime-jit runner wasmtime-jit wasmtime-jit
start plugins plugins
start componentize componentize
start shell cargo build --release -p shell --target-dir target/shell
start tests cargo test --no-run -p proto -p shell --target-dir target/tests
failed=0
for job in "${jobs[@]}"; do
  wait "${job#*:}" || { echo "== ${job%%:*}"; tail -40 "out/logs/${job%%:*}.log"; failed=1; }
done
[ $failed = 0 ] || exit 1

cp plugin-js/*.js out/plugins/
for name in indicator hostile indicator-js; do
  out/bin/runner-wasmtime-jit --precompile out/plugins/$name.wasm out/plugins/$name.cwasm
  out/bin/runner-wasmtime-jit --precompile out/plugins/$name.wasm out/plugins/$name.pulley pulley64
done
