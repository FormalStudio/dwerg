#!/usr/bin/env bash
# One compositor on the g815's own screens, with a few ordinary apps and a row
# of windows from window.c. It is the command the lab's real-screen session runs
# (dev/lab/real), so that session's VT, time limit and return to the owner hold.
# screens.sh <name> <test...>; run from a folder with the
# binaries, and results.txt is written there.
#   sway-intel, sway-nvidia: wlroots draws both screens on the named GPU
#   anvil: Smithay, each screen on its own GPU. PROBE* in the environment goes to it
# A test named click* answers clicks (on-screens.sh makes them) and takes twice as long.
name=$1; shift
cd "$(dirname "$0")" || exit 1
here=$PWD
pci() { readlink -f /dev/dri/by-path/pci-$1-card; }
I=$(pci 0000:00:02.0) N=$(pci 0000:02:00.0)
exec >> results.txt 2>&1
echo "=== $name $(date +%T)"

cat > client.sh <<'C'
#!/usr/bin/env bash
cd "$(dirname "$0")"
exec >> results.txt
[ "$(cat apps)" = no ] || { foot -e sh -c 'while :; do date; sleep 1; done' & foot & ghostty & }
sleep 5
power() { nvidia-smi --query-gpu=utilization.gpu,power.draw,memory.used --format=csv,noheader; nvidia-smi | awk '/MiB \|$/{printf "%s %s; ", $7, $(NF-1)} END {print ""}'; }
echo "  at rest: $(power | paste -sd' ')"
while read -r label args; do
  [ -n "$label" ] || continue
  echo " -- $label: $args"
  (sleep 6; echo "    $(power | paste -sd' ')") &
  p=$!
  case $label in click*) export CLICKS=$PWD/answers-$label ;; *) unset CLICKS ;; esac
  # shellcheck disable=SC2086
  case $label in x11*) SDL_VIDEODRIVER=x11 timeout 30 ./window $args ;; *) SDL_VIDEODRIVER=wayland timeout 30 ./window $args ;; esac
  wait $p
done < tests
echo "  done $(date +%T)"
echo done > finished
C
chmod +x client.sh; rm -f finished answers-*
printf '%s\n' "$@" > tests
echo "${APPS:-yes}" > apps
case $name in
  sway-*)
    case $name in sway-intel*) export WLR_DRM_DEVICES=$I:$N ;; *) export WLR_DRM_DEVICES=$N:$I ;; esac
    cat > sway.conf <<S
output * bg #333333 solid_color
output HDMI-A-1 mode ${HDMI_MODE:-2560x1440@240Hz} position 0 0 adaptive_sync ${VRR:-off} allow_tearing ${TEAR:-no}
output DP-2 position 2560 0 scale 1
output eDP-2 position 5120 0 scale 1.25
seat * hide_cursor 1000
exec $here/client.sh
S
    sway --unsupported-gpu -c "$here/sway.conf" > "$here/$name.log" 2>&1 & ;;
  anvil*)
    export ANVIL_DRM_DEVICE=${ANVIL_DRM_DEVICE:-$(readlink -f /dev/dri/by-path/pci-0000:00:02.0-render)}
    RUST_LOG=${RUST_LOG:-warn} LD_LIBRARY_PATH=$here/${ANVIL:-anvil-777b} PROBE_FAST=1 "$here/${ANVIL:-anvil-777b}/anvil" --tty-udev > "$here/$name.log" 2>&1 &
    sleep 4
    export WAYLAND_DISPLAY=$(ls -t "$XDG_RUNTIME_DIR" | grep -m1 -E '^wayland-[0-9]+$')
    export DISPLAY=$(ls -t /tmp/.X11-unix | sed -n '1s/X/:/p')
    ./client.sh ;;
esac
comp=$!
for _ in $(seq "${LIMIT:-300}"); do
  [ -e finished ] && break
  kill -0 $comp 2>/dev/null || { echo "  the compositor ended by itself"; tail -5 "$name.log"; break; }
  sleep 1
done
kill $comp; sleep 2; kill -9 $comp 2>/dev/null
grep -h PROBE "$name.log" | cut -c1-400 | awk 'NR <= 12 || NR % 5 == 0'
echo "=== $name ends $(date +%T)"
