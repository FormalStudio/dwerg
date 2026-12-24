#!/usr/bin/env bash
# The scene natively and under Proton with no desktop between it and the screen, as the slot user
# inside the lab's real-screen session. A cold round with empty shader caches, then warm ones.
#   linux.sh <run folder> <warm rounds>
H=$HOME/dwerg-two-gpus G=$HOME/dwerg-two-gpus/godot run=$1 rounds=$2
mkdir -p "$run"; exec > "$run/session.log" 2>&1
export HOME=$run/home XDG_CACHE_HOME=$run/home/.cache XDG_DATA_HOME=$run/home/.local/share __GL_SHADER_DISK_CACHE_PATH=$run/home/gl
export STEAM_COMPAT_DATA_PATH=$run/compat STEAM_COMPAT_CLIENT_INSTALL_PATH=$H/steam STEAM_COMPAT_APP_ID=0
[ "${EXPLICIT:-yes}" = yes ] || export __NV_DISABLE_EXPLICIT_SYNC=1
export WINEDLLOVERRIDES="d3d12,d3d12core,d3d11,dxgi,nvapi64,nvapi=n" PROTON_ENABLE_NVAPI=1 DXVK_CONFIG_FILE=/etc/dxvk.conf
export DXVK_FILTER_DEVICE_NAME=NVIDIA VKD3D_FILTER_DEVICE_NAME=NVIDIA VKD3D_CONFIG=descriptor_heap
mkdir -p "$HOME" "$run/compat" "$run/home/gl"
P=${PROTON:-$H/proton11}
timeout 90 python3 "$P/proton" run wineboot -u
one() {
  local out=$run/$1-$2-$4; mkdir -p "$out"
  local to=$out; [ "$1" = native ] || to=Z:$out
  local args=(--path "$G/proj" --rendering-driver "$3" --gpu-index "${GPU_INDEX:-0}" -- "$2" "${SECONDS_EACH:-20}" "$to")
  if [ "$1" = native ]; then cmd=("$G/linux" "${args[@]}"); else cmd=(python3 "$P/proton" runinprefix "$G/win.exe" "${args[@]}"); fi
  timeout -k 3 ${LIMIT:-45} gamescope --backend "${BACKEND:-drm}" -O HDMI-A-1 -W 2560 -H 1440 -r 240 --prefer-vk-device 10de:2d58 $BARE_ARGS -- "${cmd[@]}" > "$out/log" 2>&1 &
  local g=$!
  sleep 14; nvidia-smi --query-gpu=utilization.gpu,power.draw,clocks.gr --format=csv,noheader > "$out/gpu"
  wait $g
  echo "$(date +%T) $1 $2 $3 $4: $(tail -n +2 "$out/frames.csv" | cut -d, -f2 | sort -n | awk '{v[NR]=$1; s+=$1} END {printf "%d frames, %.1f fps, median %.2f 99%% %.2f 99.9%% %.2f worst %.2f", NR, NR*1000/s, v[int(NR*.5)], v[int(NR*.99)], v[int(NR*.999)], v[NR]}') new shaders $(awk -F, '$3==1 {m=$2; getline; printf "%s ", ($2>m)?$2:m}' "$out/frames.csv")gpu $(cat "$out/gpu") $(grep -h ', driver ' "$out/log")" >> "$run/results.txt"
}
for n in cold $(seq "$rounds"); do
  for load in ${LOADS:-cpu gpu}; do
    case $((RANDOM % 2)) in
      0) one native $load vulkan "$n"; one proton $load vulkan "$n"; one protondx12 $load d3d12 "$n" ;;
      1) one protondx12 $load d3d12 "$n"; one proton $load vulkan "$n"; one native $load vulkan "$n" ;;
    esac
  done
done
echo ended >> "$run/results.txt"
