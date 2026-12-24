#!/usr/bin/env bash
# Copies this directory to a slot user on the g815 and runs one command there,
# offscreen, on 18 of the 24 cores: run-as-slot.sh <seconds> <command...>. The
# lock is the one the lab takes before it times anything.
set -euo pipefail
cd "$(dirname "$0")"
shopt -s nullglob
limit=$1; shift
dir=/home/fstest0/dwerg-two-gpus
tar -c --exclude=cpu.sh *.c *.h *.sh *.frag *.vert | ssh g815 "sudo -n -u fstest0 sh -c 'mkdir -p $dir && tar -x -C $dir'"
printf 'cd %s && %s\n' "$dir" "$*" | ssh g815 "flock /tmp/dwerg-g815.lock sudo -n -u fstest0 env -i HOME=/home/fstest0 PATH=/usr/bin USER=fstest0 LANG=C.UTF-8 XDG_RUNTIME_DIR=/run/user/1001 nice -n 5 taskset -c 0-17 timeout $limit bash -s"
