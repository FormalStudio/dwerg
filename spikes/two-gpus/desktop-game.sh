#!/usr/bin/env bash
# Cyberpunk's own benchmark on the g815's 240 Hz screen under one desktop, as the
# slot user inside the lab's real-screen session. game-on-screens.sh starts it.
#   desktop-game.sh <bare|sway|formalwm|gnome> <run folder>; sway shows nothing but the game
# Environment: EXPLICIT=no turns NVIDIA's explicit sync off (it costs 4 ms a frame, see proton-share),
# The game gets the variables of the owner's own session; environment.txt is what it really had.
# VRR=no, SHELL_ON=no leaves FormalShell out, GAME_ENV adds words to the game's environment,
# PROTON names another Proton folder, with COMPAT for the prefix that goes with it.
# BESIDE names a script to run beside the game.
# GAME picks another game than Cyberpunk: noclaims (native), noclaims-proton, sync (proton-share/sync.sh) or stk
# (SuperTuxKart's benchmark). SKIP seconds after the start the part that counts begins, and it lasts LENGTH.
desk=$1 run=$2
here=$HOME/dwerg-two-gpus
mkdir -p "$run"; exec > "$run/session.log" 2>&1
stamp() { echo "$(date +%s.%N | cut -c1-14) $*" >> "$run/events.txt"; }
echo $$ > "$run/pid"
for _ in $(seq 50); do [ -e "$run/go" ] && break; sleep 0.1; done   # the realtime limit is set by then

drive='--solo --world=town --quality=ultra --autodrive=tour --bots=7 --traffic=12 --perf --paint-seed=1 --quit-after=95'
quiet='--resolution 2560x1440 --fullscreen --audio-driver Dummy'
wine="exec python3 '${PROTON:-$here/proton11}/proton' runinprefix"
case ${GAME:=cyberpunk} in
  cyberpunk) match=Cyberpunk2077 play="cd '$here/cp77/bin/x64' && $wine Cyberpunk2077.exe -benchmark -skipStartScreen" ;;
  noclaims) match=NoClaims play="cd '$here/noclaims/linux' && exec ./NoClaims.x86_64 $quiet -- $drive" ;;
  noclaims-proton) match=NoClaims play="cd '$here/noclaims/windows' && $wine NoClaims.exe $quiet -- $drive" ;;
  sync) match='godot/linux' play="exec bash '$here/godot/proj/sync.sh' '$run' ${ROUNDS:-1}" ;;
  stk) match='bin/supertuxkart' play="cd '$here/stk' && export __NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia XDG_CONFIG_HOME='$here/stk-home' && MANGOHUD= exec ./run_game.sh --benchmark --no-sound --fullscreen --screensize=2560x1440" ;;
esac
compat=$here/${COMPAT:-compat} appid=1091500; [ "$GAME" = cyberpunk ] || compat=$here/compat-$GAME appid=0
mkdir -p "$compat"
cat > "$run/play.sh" <<P
#!/usr/bin/env bash
export STEAM_COMPAT_DATA_PATH=$compat STEAM_COMPAT_CLIENT_INSTALL_PATH=$here/steam STEAM_COMPAT_APP_ID=$appid
# What the owner's games get from the session, read from the machine by game-on-screens.sh, and nothing else.
set -a; . $here/owner.env; set +a
export HOME=$HOME XDG_CACHE_HOME=$here/cache
# runinprefix leaves out the overrides that Proton sets when Steam starts a game, and without them
# the game gets Wine's own Direct3D at a third of the speed.
export WINEDLLOVERRIDES="d3d12,d3d12core,d3d11,d3d10core,d3d9,dxgi,nvapi64,nvofapi64,nvapi=n;nvcuda=b"
[ "${EXPLICIT:-yes}" = yes ] || export __NV_DISABLE_EXPLICIT_SYNC=1
${GAME_ENV:+export $GAME_ENV}
[ "$GAME" != noclaims-proton ] || [ -d "$compat/pfx" ] || python3 "${PROTON:-$here/proton11}/proton" run wineboot -u
env | sort > "$run/environment.txt"
exec > "$run/game.log" 2>&1
$play
P
chmod +x "$run/play.sh"; mkdir -p "$here/steam" "$here/cache"
results="$compat/pfx/drive_c/users/steamuser/Documents/CD Projekt Red/Cyberpunk 2077/benchmarkResults"
[ -z "$BESIDE" ] || "$here/$BESIDE" "$run" &

# Ends when the benchmark has written its summary, which it does at its last frame.
wait_for_result() {
  if [ "$GAME" != cyberpunk ]; then
    for _ in $(seq 120); do pgrep -u "$(id -u)" -f "$match" > /dev/null && break; sleep 1; done
    sleep "${SKIP:-20}"; b=$(date +%s.%N); sleep "${LENGTH:-64}"
    pgrep -u "$(id -u)" -f "$match" > /dev/null && printf '{"from": %s, "to": %s}' "$b" "$(date +%s.%N)" > "$run/window.json" || echo "the game ended by itself"
    return
  fi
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
stop_game() { pkill -TERM -u "$(id -u)" -f "$match"; sleep 2; WINEPREFIX=$compat/pfx "$here/proton11/files/bin/wineserver" -k; pkill -9 -u "$(id -u)" -f "winedevice|$match"; }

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
kill $d; sleep 2; pkill -9 -u "$(id -u)" -f "proton11|cp77|noclaims/|gamescope|dwerg-game/bus"; kill -9 $d 2>/dev/null
echo ended
touch "$run/ended"
