#!/usr/bin/env bash
# The gpu scene in D3D12 under Proton with one thing changed at a time.   dx12.sh <run folder> <rounds> <list>
# The list holds lines of  <name> <proton folder> [VAR=value...]
H=$HOME/dwerg-two-gpus G=$HOME/dwerg-two-gpus/godot run=$1 rounds=$2 list=$3
mkdir -p "$run"; exec > "$run/session.log" 2>&1
export HOME=$run/home XDG_CACHE_HOME=$run/home/.cache XDG_DATA_HOME=$run/home/.local/share
mkdir -p "$run/home/gl"
export STEAM_COMPAT_CLIENT_INSTALL_PATH=$H/steam STEAM_COMPAT_APP_ID=0 PROTON_ENABLE_NVAPI=1 DXVK_CONFIG_FILE=/etc/dxvk.conf
export WINEDLLOVERRIDES="d3d12,d3d12core,d3d11,dxgi,nvapi64,nvapi=n" VKD3D_DEBUG=info
one() {
  local name=$1 proton=$H/$2 n=$3; shift 3
  local out=$run/$name-$n; mkdir -p "$out"
  export STEAM_COMPAT_DATA_PATH=$run/compat-${proton##*/} __GL_SHADER_DISK_CACHE_PATH=$run/home/gl-$name; mkdir -p "$STEAM_COMPAT_DATA_PATH" "$__GL_SHADER_DISK_CACHE_PATH"
  [ -d "$STEAM_COMPAT_DATA_PATH/pfx/drive_c" ] || timeout 90 python3 "$proton/proton" run wineboot -u
  python3 "$G/proj/card.py" 60 "$out/card.csv" & local card=$!
  timeout -k 3 50 gamescope --backend drm -O HDMI-A-1 -W 2560 -H 1440 -r 240 --prefer-vk-device 10de:2d58 -- env "$@" python3 "$proton/proton" runinprefix "$G/win.exe" \
    --path "$G/proj" --rendering-driver ${DRIVER:-d3d12} -- "${LOAD:-gpu}" "${SECONDS_EACH:-12}" "Z:$out" > "$out/log" 2>&1
  kill $card
  python3 "$G/proj/read.py" "$out" >> "$run/results.txt"
}
for n in warm $(seq "$rounds"); do while read -r l; do [ -z "$l" ] || { set -- $l; name=$1 p=$2; shift 2; one "$name" "$p" "$n" "$@" < /dev/null; }; done < "$list"; done
echo ended >> "$run/results.txt"
