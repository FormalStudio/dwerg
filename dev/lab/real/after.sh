#!/bin/bash
# Runs as root when the session's unit has ended, whichever way.   after.sh <folder> <user> <vt> <owner's vt>
# <folder>/before names the control groups the account had processes in when the session began. Every other one
# belongs to the session: its login scope, which outlives the unit, and the units its desktop started in the
# account's own systemd manager.
dir=$1 user=$2 vt=$3 home=$4
uid=$(id -u "$user")
slice=${LAB_SLICE:-/sys/fs/cgroup/user.slice/user-$uid.slice}
state=${RUNTIME_DIRECTORY:-}

[ "$(cat "${LAB_ACTIVE:-/sys/class/tty/tty0/active}")" != "tty$vt" ] || chvt "$home"

new() {
    find "$slice" -name cgroup.procs -printf '%h\n' 2>/dev/null | grep -v '/init\.scope$' | grep -vxFf "$dir/before" |
        while read -r group; do
            [ -z "$(cat "$group/cgroup.procs" 2>/dev/null)" ] || echo "$group"
        done
}
end() {
    while read -r group; do echo 1 >"$group/cgroup.kill"; done
}
# The login session goes first, because its programs would start the account's units again.
new | grep '/session-[^/]*\.scope' | end
# As the account, because root has no business in files the account wrote.
[ -z "$state" ] || timeout 15 runuser -u "$user" -- env -i PATH=/usr/bin XDG_RUNTIME_DIR="/run/user/$uid" \
    /bin/bash "$dir/restore.sh" "$state"
for _ in {1..20}; do
    left=$(new)
    [ -n "$left" ] || break
    end <<<"$left"
    sleep 0.1
done
[ -z "$left" ] || echo "still running: $left" >&2
case $dir in /tmp/dwerg-lab-real-*) rm -rf "$dir" ;; esac
[ -z "$left" ]
