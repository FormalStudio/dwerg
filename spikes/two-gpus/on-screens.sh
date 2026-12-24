#!/usr/bin/env bash
# One compositor on the g815's screens through the lab's session, which waits
# for the locks, refuses to start while the owner is there and brings his VT back.
# on-screens.sh <name> <test...>, see screens.sh; VAR=value words before the name go to it.
set -euo pipefail
cd "$(dirname "$0")"
env=()
while [[ $1 == *=* ]]; do env+=("$1"); shift; done
dir=/home/fstest1/dwerg-two-gpus
tar -c screens.sh | ssh g815 "sudo -n -u fstest1 tar -x -C $dir"
cmd=$(printf '%q ' env "${env[@]}" "$dir/screens.sh" "$1" "${@:2}")
exec 9>>/tmp/formalshell-g815-1.lock
flock 9
ssh g815 "bash -s" <<S
sudo -n -u fstest1 rm -f $dir/results.txt
{ for _ in \$(seq 600); do sleep 1; sudo -n -u fstest1 grep -q ' ends ' $dir/results.txt 2>/dev/null && break; done; sleep 3; } | python3 ~/build/dwerg-lab/bin/real.py ~/build/dwerg-lab up -- $cmd
sudo -n -u fstest1 cat $dir/results.txt
S
