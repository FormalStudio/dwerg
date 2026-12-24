#!/usr/bin/env bash
# pair.c on the Intel, on the NVIDIA and split, with a small and a large
# redraw, then split and NVIDIA only with a game on the NVIDIA.
I=0000:00:02.0 N=0000:02:00.0
for d in "900 700 0" "2560 1300 1"; do
  echo "== redraw $d"
  for p in "$I $I" "$N $N" "$N $I"; do echo " $p"; ./pair $p 240 60 4 $d; done
done
echo "== with the game"
for p in "$N $N" "$N $I" "$I $I"; do echo " $p"; ./game 0x10de 5 24 60 3000 0 0 & ./pair $p 240 60 5 900 700 0; wait; done
