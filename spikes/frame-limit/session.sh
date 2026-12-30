#!/usr/bin/env bash
# Called only by dev/lab/real/session.sh on the isolated slot.
set -euo pipefail
[[ $(id -un) == fstest1 && -n ${DWERG_LAB:-} && ${XDG_VTNR:-} == 8 ]]
root=$1 game=$2 name=$3
here=$HOME/dwerg-two-gpus
run=$here/runs/$name
mkdir "$run"
mkdir -p "$XDG_CONFIG_HOME/dwerg"
cat > "$XDG_CONFIG_HOME/dwerg/settings.toml" <<'TOML'
apps."No Claims".game = true
apps."NoClaims".game = true
apps."no-claims".game = true
apps."Godot".game = true
TOML
export PATH="$root:$PATH"
RUST_LOG=dwerg_comp::game_panel=info dwerg --socket wayland-game --shell bash -ec '
    printf "%s\n" "${DWERG_X11_DISPLAY:-}" > "$1/display"
    exec dwerg-shell
' shell "$run" > "$run/desktop.log" 2>&1 &
desktop=$!
for _ in {1..100}; do
    [[ -e "$run/display" ]] && break
    sleep .1
done
export WAYLAND_DISPLAY=wayland-game DISPLAY="$(cat "$run/display")"
sleep 4
drive=(--resolution 2560x1440 --fullscreen --audio-driver Dummy)
tour=(--solo --world=town --quality=ultra --autodrive=tour --bots=7 --traffic=12 --perf --paint-seed=1 --quit-after=95)
if [[ $game == native ]]; then
    cd "$here/noclaims/linux"
    play=(./NoClaims.x86_64 --display-driver wayland)
else
    [[ -n "$DISPLAY" ]]
    cd "$here/noclaims/windows"
    export STEAM_COMPAT_DATA_PATH=$here/compat-noclaims-proton STEAM_COMPAT_CLIENT_INSTALL_PATH=$here/steam STEAM_COMPAT_APP_ID=0
    export WINEDLLOVERRIDES='d3d12,d3d12core,d3d11,d3d10core,d3d9,dxgi,nvapi64,nvofapi64,nvapi=n;nvcuda=b'
    [[ -d "$STEAM_COMPAT_DATA_PATH/pfx/drive_c" ]]
    play=(python3 "$here/proton11/proton" runinprefix NoClaims.exe)
fi
date +%s.%N > "$run/start"
"${play[@]}" "${drive[@]}" -- "${tour[@]}" > "$run/game.log" 2>&1 || touch "$run/failed"
touch "$run/done"
wait "$desktop"
