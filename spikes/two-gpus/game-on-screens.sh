#!/usr/bin/env bash
# One run of desktop-game.sh on the g815's screens through the lab's session, with feel.py recording
# beside it. Results land in ~/build/dwerg-feel-runs/<name> there.
# CPUW=<watts>, PEAK=<watts>, SCHED=<off or a scheduler> and IDLE=<cpuidle governor> change those for this run through guard.sh.
# PLANES=<seconds> writes down which buffer each screen shows (planes.sh); its frame times do not count.
# game-on-screens.sh [VAR=value...] <name>-<n> <bare|sway|formalwm|gnome>; on the skaibox
set -euo pipefail
cd "$(dirname "$0")"
env=()
change= planes=0
while [[ $1 == *=* ]]; do case $1 in CPUW=*) change+=" cpuw=${1#*=}" ;; PEAK=*) change+=" peak=${1#*=}" ;; SCHED=*) change+=" sched=${1#*=}" ;; IDLE=*) change+=" idle=${1#*=}" ;; PLANES=*) planes=$((${1#*=})) ;; *) env+=("$1") ;; esac; shift; done
[[ $change =~ ^[a-z0-9=\ ]*$ ]] || { echo "bad change:$change" >&2; exit 1; }
name=$1 desk=$2 dir=/home/fstest1/dwerg-two-gpus
[[ $name =~ ^[A-Za-z0-9][A-Za-z0-9-]*$ ]] || { echo "bad run name: $name" >&2; exit 1; }
tar -c desktop-game.sh x11.sh beside.sh gnome-screens.py -C ../../../FormalShell/wm/dev shoji-ipc | ssh g815 "sudo -n -u fstest1 tar -x -C $dir"
ssh g815 "mkdir -p ~/build/dwerg-feel-runs; tar -x -C ~/build/dwerg-feel-runs" < <(tar -c planes.sh -C ../../dev/lab/feel .)
cmd=$(printf '%q ' env "${env[@]}" "$dir/desktop-game.sh" "$desk" "$dir/runs/$name")
exec 9>>/tmp/formalshell-g815-1.lock
flock 9
ssh g815 "bash -s" <<S
R=~/build/dwerg-feel-runs; O=\$R/$name; I=$dir/runs/$name
pkill -f "[f]eel.py record"; sudo -n -u fstest1 rm -rf -- $dir/runs/$name; mkdir -p "\$O"; rm -f "\$O/no-guard"
# The end of a session ends every login of fstest1, FormalShell's test rig included.
others() { loginctl list-sessions --no-legend | awk '\$3 == "fstest1" && /[ ]user[ ]/'; }
for _ in \$(seq 60); do [ -z "\$(others)" ] && break; sleep 5; done
[ -z "\$(others)" ] || { echo "someone else is logged in as fstest1: \$(others)"; exit 1; }
XDG_RUNTIME_DIR=/run/user/1000 systemctl --user show-environment | grep -E '^(__|DXVK|VKD3D|PROTON|WINE|STEAM_|SDL_|VK_|GBM_|MESA_|NVK?_|CUDA_|MANGOHUD|LD_|SHOJI_RENDER)' | sudo -n -u fstest1 tee $dir/owner.env > /dev/null
bash \$R/calm.sh >&2
{ p=
  for _ in \$(seq 900); do p=\$(sudo -n -u fstest1 cat \$I/pid 2>/dev/null) && break; sleep 0.5; done
  [[ \$p =~ ^[1-9][0-9]*\$ && \$(stat -c %U /proc/\$p) = fstest1 ]] && sudo -n prlimit --pid "\$p" --rtprio=99 --nice=31
  sudo -n -u fstest1 touch \$I/go
  # Only now is the machine ours; the game takes half a minute to load, so the change is in place well before it counts.
  sudo -n bash \$R/guard.sh start $change || touch \$O/no-guard
  [ $planes = 0 ] || sudo -n timeout $planes bash \$R/planes.sh $planes > \$O/planes.txt 2>&1 &
  (sleep 900 | python3 \$R/feel.py record \$O & echo \$! > \$O/recorder) > /dev/null 2>&1
  for _ in \$(seq 400); do sudo -n -u fstest1 test -e \$I/ended && break; sleep 1; kill -0 \$PPID || break; done
  kill \$(cat \$O/recorder); sleep 2; } | python3 ~/build/dwerg-lab/bin/real.py ~/build/dwerg-lab up -- $cmd
ended=\${PIPESTATUS[1]}; [ \$ended = 0 ] || echo "UNCLEAN END: real.py says \$ended, look for leftovers before the next run"
sudo -n -u fstest1 tar -c -C \$I --exclude=config --exclude=cache --exclude=state . | tar -x -C \$O
find \$O ! -type f ! -type d -delete
systemctl is-active -q dwerg-feel-guard && [ ! -e \$O/no-guard ] && echo "in place to the end:${change:- nothing changed}" > \$O/guard.txt || echo "INVALID: the guard was not there to the end" > \$O/guard.txt
sudo -n bash \$R/guard.sh stop
journalctl -u dwerg-feel-guard -o cat -n 4 --no-pager | grep -E 'put back|over 95' | tail -1 >> \$O/guard.txt; cat \$O/guard.txt
echo "the game's environment:" \$(grep -E '^(__|DXVK|VKD3D|PROTON|WINE|SDL_|VK_|GBM_|NV|MANGOHUD|LD_)' \$O/environment.txt)
python3 \$R/feel.py report \$O
S
