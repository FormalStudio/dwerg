#!/usr/bin/env bash
# Cyberpunk's built-in benchmark under gamescope's headless backend, beside
# pair.c. Runs on the g815 as the slot user, from a program folder and a prefix
# of its own: cp77/ holds copies of bin, r6 and engine and links to the rest, and
# pfx-1091500/ is a new prefix. Steam is not running.
# real-game.sh <none|own|nvidia|intel>, one case a call, so that the lock is free between runs
cd "$HOME/dwerg-two-gpus" || exit 1
F=/usr/share/steam/compatibilitytools.d/proton-cachyos-slr/files B=$PWD/pfx-1091500 H=$PWD
I=0000:00:02.0 N=0000:02:00.0
export WINEPREFIX=$B/pfx WINEDLLOVERRIDES="d3d11,d3d10core,d3d9,dxgi,d3d12,d3d12core=n,b" WINEDEBUG=-all
export DXVK_FILTER_DEVICE_NAME=NVIDIA VKD3D_FILTER_DEVICE_NAME=NVIDIA VKD3D_SHADER_CACHE_PATH=$B
for c; do
  "$F/bin/wineserver" -k
  rm -rf "$H/log-$c"; mkdir "$H/log-$c"
  export MANGOHUD=1 MANGOHUD_CONFIG="output_folder=$H/log-$c,autostart_log=38,log_duration=50,log_interval=0"
  (cd cp77/bin/x64 && PATH=$F/bin:/usr/bin exec timeout -k 5 95 gamescope --backend headless -W 2560 -H 1440 -r 240 --prefer-vk-device 10de:2d58 -- wine "$H/cp77/bin/x64/Cyberpunk2077.exe" -benchmark -skipStartScreen > "$B/out.log" 2>&1) &
  sleep 38
  case $c in own) p="$N $I" ;; nvidia) p="$N $N" ;; intel) p="$I $I" ;; *) p= ;; esac
  [ -z "$p" ] || ./pair $p 240 60 48 900 700 0 &
  sleep 25
  echo "== $c: $(nvidia-smi --query-gpu=utilization.gpu,power.draw,memory.used --format=csv,noheader)"
  nvidia-smi | awk '/MiB \|$/{printf "  %s %s;", $7, $(NF-1)} END {print ""}'
  wait 2>/dev/null
  pkill -9 -x gamescope-wl; pkill -9 -x gamescopereaper; "$F/bin/wineserver" -k; pkill -9 -x winedevice.exe
  grep -ohE '(averageFps|minFps)": [0-9.]+' "$(ls -td pfx-1091500/pfx/drive_c/users/*/Documents/CD*/Cyb*/benchmarkResults/*/ | head -1)summary.json" | cut -d: -f2 | paste -sd' ' | sed 's/^/  the benchmark itself: average and lowest fps/'
  tail -n +4 "$H/log-$c"/*[0-9].csv | cut -d, -f2 | sort -n | awk '{v[NR]=$1; s+=$1} END {printf "  game: %d frames, %.1f fps, frame %.2f/%.2f/%.2f/%.2f ms (median/99%/99.9%/worst)\n", NR, NR*1000/s, v[int(NR*.5)], v[int(NR*.99)], v[int(NR*.999)], v[NR]}'
done
"$F/bin/wineserver" -k
