#!/usr/bin/env bash
# Once a second, which buffer each lit screen shows, from the kernel; as root. The state is read under the display's
# locks, so never beside a run whose frame times count.
#   planes.sh <seconds>
for _ in $(seq "$1"); do
  for d in /sys/kernel/debug/dri/0000:*; do
    awk -v at="$(date +%s)" -v gpu="${d##*/}" '
      /^plane/ {p=$1; c=""} /^crtc/ {c=""} /^\tcrtc=/ {c=$0; sub(/.*=/,"",c)} /^\tfb=/ {fb=$0; sub(/.*=/,"",fb)}
      /^\t\tformat=/ {f=$1; sub(/.*=/,"",f)} /^\t\tmodifier=/ {m=$1; sub(/.*=/,"",m)} /^\t\tsize=/ {s=$1; sub(/.*=/,"",s)}
      /^\tcrtc-pos=/ && c != "" && c != "(null)" && fb != 0 {print at, gpu, c, p, "fb", fb, s, f, m, "at", substr($0, 11)}' "$d/state"
  done
  nvidia-smi pmon -c 1 -s u 2>/dev/null | awk -v at="$(date +%s)" '$1 == 0 && $4 != "-" && $4 > 0 {print at, "busy", $NF, $4 "%"}'
  sleep 1
done
