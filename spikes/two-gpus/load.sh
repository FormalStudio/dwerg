#!/usr/bin/env bash
# The game next to a compositor, one arrangement after the other. Runs on the
# g815 through run-as-slot.sh: load.sh <case...>
I=0000:00:02.0 N=0000:02:00.0 T=${T:-9}
PASSES=${PASSES:-8} LOOPS=${LOOPS:-60} MIB=${MIB:-3000} CAP=${CAP:-0} BURN=${BURN:-0} PRIO=${PRIO:-normal}
game() { ./game 0x10de $T $PASSES $LOOPS $MIB $CAP $BURN & }
own() { ./comp $N - 2560 1440 240 $T 8 $PRIO $I & ./comp $I - 2560 2880 60 $T 8 $PRIO & }
run() {
  echo "== $*"
  (sleep 4; nvidia-smi --query-gpu=power.draw,pstate,clocks.gr,memory.used,utilization.gpu,temperature.gpu --format=csv,noheader
   nvidia-smi | awk '/ (.\/)?(comp|game) /{print "  " $(NF-2), $(NF-1)}' | paste -sd';') &
  "$@"
  wait
}
idle() { sleep $T; }
game_alone() { game; }
desk_each_own() { own; }
desk_all_intel() { ./comp $I $N 2560 1440 240 $T 8 $PRIO & ./comp $I - 2560 2880 60 $T 8 $PRIO & }
game_scanout() { game; ./comp $I - 2560 2880 60 $T 8 $PRIO & }
game_each_own() { game; own; }
game_all_intel() { game; desk_all_intel; }
for c; do run $c; done
