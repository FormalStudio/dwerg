#!/usr/bin/env bash
# One compositor on the g815's own screens, with a few ordinary apps and a row
# of windows from window.c. It is the command the lab's real-screen session runs
# (dev/lab/real), so that session's VT, time limit and return to the owner hold.
# screens.sh <name> <test...>; run from a folder with the
# binaries, and results.txt is written there.
#   sway-intel, sway-nvidia: wlroots draws both screens on the named GPU
#   dwerg: Dwerg's own, from dwerg-tty-desk. New windows open on the display furthest to the right, or to the left with
#     SIDE=left. What it says of the copies between the GPUs is left in <name>.json
#   anvil: Smithay, each screen on its own GPU. PROBE* in the environment goes to it
# A test named with* goes on beside the one after it.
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
  case $label in with*) SDL_VIDEODRIVER=wayland timeout 30 ./window $args & beside=$!; continue ;; esac
  # shellcheck disable=SC2086
  case $label in x11*) SDL_VIDEODRIVER=x11 timeout 30 ./window $args ;; *) SDL_VIDEODRIVER=wayland timeout 30 ./window $args ;; esac
  wait $p ${beside-}; beside=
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
  dwerg*)
    export DWERG_GPU=$I,$N RUST_LOG=${RUST_LOG:-info,dwerg_comp::surface=debug}
    "$here/dwerg-tty-desk" "$XDG_RUNTIME_DIR/control" wayland-dwerg > "$here/$name.log" 2>&1 &
    desk=$!
    for _ in $(seq 50); do [ -S "$XDG_RUNTIME_DIR/control" ] && break; sleep 0.2; done
    sleep 3
    python3 - "$XDG_RUNTIME_DIR/control" "${SIDE:-right}" <<'P'
import json, socket, sys
with socket.socket(socket.AF_UNIX) as control:
    control.connect(sys.argv[1])
    control.sendall(json.dumps({"pointer": {"x": 1e6 if sys.argv[2] == "right" else 1, "y": 300}}).encode() + b"\n")
    print("  the pointer is put there:", control.recv(1000).decode().strip())
P
    export WAYLAND_DISPLAY=wayland-dwerg
    ./client.sh
    kill -USR1 $desk; sleep 1; cp "$XDG_RUNTIME_DIR/dwerg-displays.json" "$here/$name.json"
    python3 - "$here/$name.json" <<'P'
import json, sys
said = json.load(open(sys.argv[1]))
for pair in said["copies"]:
    name = lambda card: said["cards"].get(str(card), "closed")
    print(f"  copies {name(pair['from'])} to {name(pair['to'])}")
    for way, took in pair["ways"].items():
        print(f"    {way}: {took['copies']}, {took['milliseconds'] / took['copies']:.2f} ms on average, {took['longest']:.2f} the longest")
    print("    pitches read right:", *[p for p, right in pair["pitches"].items() if right], "/ wrongly:", *[p for p, right in pair["pitches"].items() if not right])
    if by := pair.get("vulkan"):
        print("    Vulkan, by a queue that does nothing else:" if by["copies_only"] else "    Vulkan, by the queue that draws:")
        for it in by["layouts"]:
            print(f"      {it['format']} modifier {it['modifier']:#x}, {it['pitch']} bytes a row to {it['into']}:", "right" if it["is_right"] else "WRONG")
for name, display in said["displays"].items():
    print(f"  {name} {display['mode']}: {display['missed']} of {display['frames']} frames missed")
P
    kill $desk ;;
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
