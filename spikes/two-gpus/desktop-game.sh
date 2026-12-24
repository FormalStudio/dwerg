#!/usr/bin/env bash
# Cyberpunk's own benchmark on the g815's 240 Hz screen under one desktop, as the
# slot user inside the lab's real-screen session. game-on-screens.sh starts it.
#   desktop-game.sh <bare|sway|formalwm|gnome> <run folder>; sway shows nothing but the game
# Environment: EXPLICIT=no turns NVIDIA's explicit sync off as the owner's launch options do,
# VRR=no, SHELL_ON=no leaves FormalShell out, GAME_ENV adds words to the game's environment,
# BESIDE names a script to run beside the game.
desk=$1 run=$2
here=$HOME/dwerg-two-gpus
mkdir -p "$run"; exec > "$run/session.log" 2>&1
stamp() { echo "$(date +%s.%N | cut -c1-14) $*" >> "$run/events.txt"; }
echo $$ > "$run/pid"
for _ in $(seq 50); do [ -e "$run/go" ] && break; sleep 0.1; done   # the realtime limit is set by then

cat > "$run/play.sh" <<P
#!/usr/bin/env bash
cd "$here/cp77/bin/x64" || exit 1
export STEAM_COMPAT_DATA_PATH=$here/compat STEAM_COMPAT_CLIENT_INSTALL_PATH=$here/steam STEAM_COMPAT_APP_ID=1091500
export PROTON_ENABLE_NVAPI=1 VKD3D_CONFIG=descriptor_heap DXVK_CONFIG_FILE=/etc/dxvk.conf __GL_GSYNC_ALLOWED=1
export __GL_SHADER_DISK_CACHE_SIZE=10737418240 __GL_SHADER_DISK_CACHE_SKIP_CLEANUP=1
export DXVK_FILTER_DEVICE_NAME=NVIDIA VKD3D_FILTER_DEVICE_NAME=NVIDIA HOME=$HOME XDG_CACHE_HOME=$here/cache
# runinprefix leaves out the overrides that Proton sets when Steam starts a game, and without them
# the game gets Wine's own Direct3D at a third of the speed.
export WINEDLLOVERRIDES="d3d12,d3d12core,d3d11,d3d10core,d3d9,dxgi,nvapi64,nvofapi64,nvapi=n;nvcuda=b"
[ "${EXPLICIT:-no}" = no ] && export __NV_DISABLE_EXPLICIT_SYNC=1
export MANGOHUD=1 MANGOHUD_CONFIG="no_display,output_folder=$run,autostart_log=1,log_interval=0"
${GAME_ENV:+export $GAME_ENV}
exec python3 "${PROTON:-$here/proton11}/proton" runinprefix "$here/cp77/bin/x64/Cyberpunk2077.exe" -benchmark -skipStartScreen > "$run/game.log" 2>&1
P
chmod +x "$run/play.sh"; mkdir -p "$here/steam" "$here/cache"
results="$here/compat/pfx/drive_c/users/steamuser/Documents/CD Projekt Red/Cyberpunk 2077/benchmarkResults"
[ -z "$BESIDE" ] || "$here/$BESIDE" "$run" &

# Ends when the benchmark has written its summary, which it does at its last frame.
wait_for_result() {
  for i in $(seq "${LIMIT:-240}"); do
    s=$(find "$results" -name summary.json -newer "$run/pid" 2>/dev/null | head -1)
    [ -n "$s" ] && { sleep 1; cp "$s" "$run/summary.json"; cp "$(dirname "$s")/frames.csv" "$run/game.csv"
      python3 - "$run" "$s" <<'E'
import json, os, sys
end = os.stat(sys.argv[2]).st_mtime
json.dump({"from": end - json.load(open(sys.argv[2]))["Data"]["time"], "to": end}, open(sys.argv[1] + "/window.json", "w"))
E
      echo "the benchmark ended"; return; }
    kill -0 $d 2>/dev/null || { echo "the desktop ended by itself"; return; }
    # The game quits right after it wrote its summary, so that is looked for once more.
    [ -z "$gone" ] || { echo "the game ended by itself"; return; }
    [ "$i" -lt 25 ] || pgrep -u "$(id -u)" -f 'Cyberpunk2077.exe' >/dev/null || gone=yes
    sleep 1
  done
  echo "no result in time"
}
stop_game() { pkill -TERM -u "$(id -u)" -f Cyberpunk2077; sleep 2; WINEPREFIX=$here/compat/pfx "$here/proton11/files/bin/wineserver" -k; pkill -9 -u "$(id -u)" -f 'winedevice|Cyberpunk2077'; }

case $desk in
  bare)
    [ "$VRR" = no ] && v=() || v=(--adaptive-sync)
    gamescope --backend drm -O HDMI-A-1 -W 2560 -H 1440 -r 240 --prefer-vk-device 10de:2d58 "${v[@]}" $BARE_ARGS -- "$run/play.sh" > "$run/desktop.log" 2>&1 &
    d=$!
    wait_for_result ;;
  sway)
    export WLR_DRM_DEVICES=$(for g in ${SWAY_GPUS:-02:00.0 00:02.0}; do readlink -f "/dev/dri/by-path/pci-0000:$g-card"; done | paste -sd:)
    cat > "$run/sway.conf" <<S
output HDMI-A-1 mode 2560x1440@240Hz position 0 0 adaptive_sync $([ "$VRR" = no ] && echo off || echo on) allow_tearing yes
output DP-2 position 2560 0
output eDP-2 disable
for_window [class=".*"] fullscreen enable
seat * hide_cursor 1000
exec $run/play.sh
S
    sway --unsupported-gpu -c "$run/sway.conf" > "$run/desktop.log" 2>&1 &
    d=$!
    wait_for_result ;;
  gnome)
    gsettings set org.gnome.mutter experimental-features "['variable-refresh-rate', 'scale-monitor-framebuffer', 'xwayland-native-scaling']"
    gnome-session > "$run/desktop.log" 2>&1 &
    d=$!
    sleep 8
    if [ "$VRR" = no ]; then v=; else v=variable; fi
    VRR_MODE=$v python3 "$here/gnome-screens.py"
    while IFS= read -r l; do case $l in WAYLAND_DISPLAY=*|DISPLAY=*|XAUTHORITY=*) export "${l?}" ;; esac; done < <(systemctl --user show-environment)
    sleep 2
    "$run/play.sh" &
    wait_for_result ;;
  formalwm)
    o=$here/owner c=$run/config rt=$XDG_RUNTIME_DIR/dwerg-game
    mkdir -p "$c/formalwm" "$c/formalshell" "$run/log" "$run/state" "$run/cache"; mkdir -p -m 700 "$rt"
    plain() { python3 -c 'import re,sys; t=re.sub(r"^\s*//.*$","",sys.stdin.read(),flags=re.M); print(re.sub(r",(\s*[}\]])",r"\1",t))'; }
    plain < "$o/settings.json" > "$c/formalwm/settings.json"
    plain < "$o/host.json" | jq '.outputs |= map(if .description | startswith("BOE") then .enabled = false else . end)' | jq "${HOST_JQ:-.}" > "$c/formalwm/host.json"
    jq 'del(.airplay, .localsend, .caffeinate, .greeter)' "$o/shell.json" > "$c/formalshell/settings.json"
    [ "$SHELL_ON" = no ] && start=: || start="exec ${FS_BIN:-/opt/fspec/current/bin/formalshell}"
    printf 'export DBUS_SYSTEM_BUS_ADDRESS=unix:path=%s/no-system-bus\n%s > %s/shell.log 2>&1\n' "$rt" "$start" "$run" > "$c/formalwm/formalshell-start.sh"
    env -u WAYLAND_DISPLAY -u DISPLAY -u NOTIFY_SOCKET XDG_RUNTIME_DIR="$rt" XDG_CONFIG_HOME="$c" XDG_STATE_HOME="$run/state" XDG_CACHE_HOME="$run/cache" \
      XDG_CURRENT_DESKTOP=ShojiWM DBUS_SESSION_BUS_ADDRESS="unix:path=$rt/bus" SHOJI_RENDER_DEVICE="${RENDER:-integrated}" \
      SHOJI_LOG_DIR="$run/log" SHOJI_LOG_ROTATE=off SHOJI_LOG_RATE_LIMIT=0 SHOJI_DIRECT_SCANOUT_DEBUG=1 $WM_ENV \
      bash -c 'dbus-daemon --session --address="$DBUS_SESSION_BUS_ADDRESS" --nofork --nopidfile & exec "$@"' -- "${FWM_BIN:-/opt/fspec/current/bin/formalwm}" --tty > "$run/desktop.log" 2>&1 &
    d=$!
    for _ in $(seq 100); do
      w=$(ls "$rt" | grep -m1 -E '^wayland-[0-9]+$'); [ -S "$rt/shojiwm-$w.sock" ] && break; sleep 0.1
    done
    ipc() { python3 "$here/shoji-ipc" "$@" --socket "$rt/shojiwm-$w.sock"; }
    sleep 8
    ipc outputs.get > "$run/outputs-before.json"
    ipc spawn "$(jq -nc --arg c "$run/play.sh" '{argv: [$c]}')"
    (sleep "${PEEK:-75}"; ipc outputs.get > "$run/outputs-during.json"; ipc state.get > "$run/state-during.json") &
    wait_for_result ;;
esac
stop_game
kill $d; sleep 2; pkill -9 -u "$(id -u)" -f 'proton11|cp77|gamescope|dwerg-game/bus'; kill -9 $d 2>/dev/null
echo ended
touch "$run/ended"
