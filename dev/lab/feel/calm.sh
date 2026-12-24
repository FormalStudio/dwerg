#!/usr/bin/env bash
# calm.sh: waits (up to 20 minutes) until everything but the slot users uses under 1.5 cores
use() { cat /sys/fs/cgroup/user.slice/user-1000.slice/cpu.stat /sys/fs/cgroup/system.slice/cpu.stat | awk '/^usage_usec/{s+=$2} END{print s}'; }
for _ in $(seq 400); do a=$(use); sleep 3; b=$(use); c=$(( (b-a)/30000 )); [ $c -lt 150 ] && { echo "calm: others use $c %"; exit; }; done; echo "never calm, $c %"
