#!/usr/bin/env bash
# What an X11 game gets from the desktop this runs in: the screens X11 is told about, the GPU a program draws on that
# names none, and the size of its fullscreen picture. planes.sh sees meanwhile whether its buffer is what the screen shows.
#   x11.sh <run folder>      one line each in x11.txt; ONLY picks some of the scenes
G=$HOME/dwerg-two-gpus/godot P=${PROTON:-$HOME/dwerg-two-gpus/ge16} run=$1
export HOME=$run/home; mkdir -p "$HOME/gl"
export XDG_DATA_HOME=$HOME/.local/share XDG_CACHE_HOME=$HOME/.cache __GL_SHADER_DISK_CACHE_PATH=$HOME/gl WINEDLLOVERRIDES="d3d12,d3d12core,d3d11,dxgi,nvapi64,nvapi=n"
mkdir -p "$XDG_DATA_HOME" "$XDG_CACHE_HOME"
exec > "$run/x11.txt" 2>&1
xrandr --query | grep -E ' connected|\*'
xprop -root RESOURCE_MANAGER | grep -oE 'Xft.dpi:\\t[0-9]+'
glxinfo -B | grep -E 'OpenGL renderer|Device:'
echo "with PRIME: $(__NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia glxinfo -B | grep 'OpenGL renderer')"
one() {
  [[ " ${ONLY:-$1} " == *" $1 "* ]] || return
  local name=$1 out=$run/$1; shift; mkdir -p "$out"
  echo "$(date +%s) $name" >> "$run/scenes.txt"
  timeout -k 3 60 "$@" > "$out/log" 2>&1
  echo "$name: $(python3 "$G/proj/read.py" "$out" | sed 's/; card.*//') on $(grep -h ', driver ' "$out/log")"
}
for s in 0 1; do
  one native-$s "$G/linux" --path "$G/proj" --display-driver x11 --rendering-driver vulkan --screen $s -- gpu 10 "$run/native-$s"
  one opengl-$s "$G/linux" --path "$G/proj" --display-driver x11 --rendering-method gl_compatibility --rendering-driver opengl3 --screen $s -- cpu 6 "$run/opengl-$s"
  for d in vulkan d3d12; do
    one proton-$d-$s python3 "$P/proton" runinprefix "$G/win.exe" --path "$G/proj" --rendering-driver $d --screen $s -- gpu 10 "Z:$run/proton-$d-$s"
  done
done
