#!/usr/bin/env bash
# A game that keeps every core busy, next to a compositor as an ordinary
# process, at nice -10 and as SCHED_RR 1. It needs root for the
# scheduling class, so it is piped from this checkout and never read from the slot
# user's directory; the programs run as the slot user, on cores 0-17:
#   ssh g815 'flock /tmp/dwerg-g815.lock sudo -n bash -s' < cpu.sh
cd /home/fstest0/dwerg-two-gpus
I=0000:00:02.0 N=0000:02:00.0 T=7
slot() { setpriv --reuid=1001 --regid=1009 --init-groups env -i HOME=/home/fstest0 PATH=/usr/bin "$@"; }
for how in "nice -n 0" "nice -n -10" "chrt -r 1"; do
  echo "== every core busy, compositor under: $how"
  for m in "$N - 2560 1440 60" "$I - 2560 2880 60"; do
    slot true; taskset -c 0-17 $how setpriv --reuid=1001 --regid=1009 --init-groups env -i PATH=/usr/bin ./comp $m $T 4 normal &
  done
  slot nice -n 0 taskset -c 0-17 ./game 0x10de $T 8 60 1000 100 54 &
  wait
done
