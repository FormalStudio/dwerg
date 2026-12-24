#!/usr/bin/env bash
# What a present costs a client with and without explicit sync, as a Wayland and as an X11 client of the desktop this runs in.
#   sync.sh <run folder> <rounds>      one line each in sync.txt; the driver's variable takes the sync away
G=$HOME/dwerg-two-gpus/godot run=$1
export XDG_DATA_HOME=$run/home/.local/share XDG_CACHE_HOME=$run/home/.cache __GL_SHADER_DISK_CACHE_PATH=$run/home/gl
export LIBDECOR_PLUGIN_DIR=/none   # its GTK plug-in ends the scene in a test account
mkdir -p "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$__GL_SHADER_DISK_CACHE_PATH"
for n in warm $(seq "$2"); do for show in ${SHOWS:-wayland x11}; do for sync in explicit none; do
  out=$run/$show-$sync-$n; mkdir -p "$out"; x=; [ $sync = explicit ] || x=__NV_DISABLE_EXPLICIT_SYNC=1
  python3 "$G/proj/card.py" 60 "$out/card.csv" & card=$!
  env $x WAYLAND_DEBUG=$([ $show = wayland ] && echo client) timeout -k 3 45 "$G/linux" --path "$G/proj" --display-driver $show --rendering-driver vulkan --gpu-index "${GPU_INDEX:-0}" -- gpu "${SECONDS_EACH:-12}" "$out" > "$out/log" 2>&1
  kill $card
  echo "$(python3 "$G/proj/read.py" "$out"); syncobj requests $(grep -c 'syncobj_surface.*set_acquire' "$out/log")" >> "$run/sync.txt"
  grep -vE '^\[[0-9 :.]+\] ' "$out/log" > "$out/log.short"; rm -f "$out/log"
done; done; done
