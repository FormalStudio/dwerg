#!/usr/bin/env bash
# One run of desktop-game.sh on the g815's screens through the lab's session, with feel.py recording
# beside it. Results land in ~/build/dwerg-feel-runs/<name> there.
# game-on-screens.sh [VAR=value...] <name>-<n> <bare|formalwm|gnome>; on the skaibox
set -euo pipefail
cd "$(dirname "$0")"
env=()
while [[ $1 == *=* ]]; do env+=("$1"); shift; done
name=$1 desk=$2 dir=/home/fstest1/dwerg-two-gpus
tar -c desktop-game.sh gnome-screens.py -C ../../../FormalShell/wm/dev shoji-ipc | ssh g815 "sudo -n -u fstest1 tar -x -C $dir"
ssh g815 "mkdir -p ~/build/dwerg-feel-runs; tar -x -C ~/build/dwerg-feel-runs" < <(tar -c -C ../../dev/lab/feel .)
cmd=$(printf '%q ' env "${env[@]}" "$dir/desktop-game.sh" "$desk" "$dir/runs/$name")
exec 9>>/tmp/formalshell-g815-1.lock
flock 9
ssh g815 "bash -s" <<S
R=~/build/dwerg-feel-runs; O=\$R/$name; I=$dir/runs/$name
pkill -f "[f]eel.py record"; sudo -n rm -rf $dir/runs/$name; mkdir -p "\$O"
bash \$R/calm.sh >&2
{ p=
  for _ in \$(seq 900); do p=\$(sudo -n cat \$I/pid 2>/dev/null) && break; sleep 0.5; done
  sudo -n prlimit --pid \$p --rtprio=99 --nice=31
  sudo -n -u fstest1 touch \$I/go
  (sleep 900 | python3 \$R/feel.py record \$O & echo \$! > \$O/recorder) > /dev/null 2>&1
  for _ in \$(seq 400); do sudo -n test -e \$I/ended && break; sleep 1; kill -0 \$PPID || break; done
  kill \$(cat \$O/recorder); sleep 2; } | python3 ~/build/dwerg-lab/bin/real.py ~/build/dwerg-lab up -- $cmd
sudo -n tar -c -C \$I --exclude=config --exclude=cache --exclude=state . | tar -x -C \$O
python3 \$R/feel.py report \$O
S
