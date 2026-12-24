#!/usr/bin/env bash
# The scene in native Vulkan with the card's state beside it, once a second: on the screen and off it. As the slot
# user inside the lab's real-screen session.   card.sh <run folder> <rounds>
# LOADS and WHERES pick from "gpu cpu" and "on off"; SECONDS_EACH is the length of one.
G=$HOME/dwerg-two-gpus/godot run=$1
mkdir -p "$run"; exec > "$run/session.log" 2>&1
export HOME=$run/home XDG_CACHE_HOME=$run/home/.cache XDG_DATA_HOME=$run/home/.local/share __GL_SHADER_DISK_CACHE_PATH=$run/home/gl
mkdir -p "$run/home/gl"
one() {
  local out=$run/$1-$2-$3; mkdir -p "$out"
  local args=(--path "$G/proj" --rendering-driver vulkan --gpu-index "${GPU_INDEX:-0}" -- "$1" "${SECONDS_EACH:-15}" "$out"); [ "$2" = on ] || args+=(off)
  python3 "$G/proj/card.py" 60 "$out/card.csv" & local card=$!
  timeout -k 3 45 ${WRAP:-gamescope --backend drm -O HDMI-A-1 -W 2560 -H 1440 -r 240 --prefer-vk-device 10de:2d58 --} "$G/linux" "${args[@]}" > "$out/log" 2>&1 &
  local g=$!
  if [ "$3" = 1 ] && [ "$1" = gpu ]; then sleep 14; nvidia-smi -q > "$out/q.txt"; fi
  wait $g; kill $card
  echo "$1 $2 $3: $(python3 "$G/proj/read.py" "$out" | cut -d: -f2-)" >> "$run/results.txt"
}
for n in warm $(seq "$2"); do for load in ${LOADS:-gpu cpu}; do for where in ${WHERES:-on off}; do one $load $where $n; done; done; done
echo ended >> "$run/results.txt"
