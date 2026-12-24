#!/usr/bin/env bash
# One compositor on the g815's screens through the lab's session, which waits
# for the locks, refuses to start while the owner is there and brings his VT back.
# on-screens.sh <name> <test...>, see screens.sh; VAR=value words before the name go to it.
set -euo pipefail
cd "$(dirname "$0")"
env=()
while [[ $1 == *=* ]]; do env+=("$1"); shift; done
dir=/home/fstest1/dwerg-two-gpus
tar -c -C ../../dev/lab/feel click.py | ssh g815 'mkdir -p ~/build/dwerg-feel-runs; tar -x -C ~/build/dwerg-feel-runs'
tar -c screens.sh | ssh g815 "sudo -n -u fstest1 tar -x -C $dir"
cmd=$(printf '%q ' env "${env[@]}" "$dir/screens.sh" "$1" "${@:2}")
exec 9>>/tmp/formalshell-g815-1.lock
flock 9
ssh g815 "bash -s" <<S
sudo -n -u fstest1 sh -c 'rm -f $dir/results.txt $dir/answers-*'
(cd /tmp; done=; for _ in \$(seq 900); do sleep 1; for f in \$(sudo -n sh -c 'ls $dir/answers-* 2>/dev/null'); do
  l=\${f##*/answers-}; case " \$done " in *" \$l "*) continue ;; esac; done+=" \$l"; sleep 3
  sudo -n python3 ~/build/dwerg-feel-runs/click.py /tmp/dwerg-presses-\$l 80 > /dev/null; sudo -n cp \$f /tmp/dwerg-answers-\$l
done; done) & clicker=\$!
{ for _ in \$(seq 600); do sleep 1; sudo -n -u fstest1 grep -q ' ends ' $dir/results.txt 2>/dev/null && break; done; sleep 3; } | python3 ~/build/dwerg-lab/bin/real.py ~/build/dwerg-lab up -- $cmd
kill \$clicker; sudo -n -u fstest1 cat $dir/results.txt
for f in /tmp/dwerg-answers-*; do [ -e "\$f" ] || continue; l=\${f##*answers-}; echo "  \$l: \$(python3 ~/build/dwerg-feel-runs/click.py answer /tmp/dwerg-presses-\$l \$f)"; done; sudo -n rm -f /tmp/dwerg-answers-* /tmp/dwerg-presses-*
S
