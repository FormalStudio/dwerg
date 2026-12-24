#!/usr/bin/env bash
# What a real game does to the work a compositor wants from the GPU meanwhile: BESIDE of desktop-game.sh, on the render
# nodes only, while the game is on the screen. Results in beside.txt, once more in the menuless rest of the run.
#   beside.sh <run folder>
cd "$HOME/dwerg-two-gpus" || exit 1
I=0000:00:02.0 N=0000:02:00.0
exec > "$1/beside.txt" 2>&1
until [ -n "$(pgrep -u "$(id -u)" -f "${MATCH:-Cyberpunk2077.exe}")" ]; do sleep 1; done
sleep "${AFTER:-32}"
for n in 1 2; do
  echo "== round $n, $(date +%s)"
  echo "a redraw of 900x700 on the game's GPU"; ./comp $N - 900 700 60 5 1 normal
  echo "a redraw of 900x700 on the Intel"; ./comp $I - 900 700 60 3 1 normal
  echo "copies on the graphics queue, both ways"; ./vkshare $I 0 | grep -v 'by Vulkan'
  echo "copies on the copy queue"; ./vkshare $I 1 | grep -v 'by Vulkan'
done
echo "== end $(date +%s)"
