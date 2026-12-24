#!/bin/bash
# Ends what is left of one session, as root: when its unit has ended, whichever way, and once more from real.py
# if that did not do.   after.sh <folder> <user> [<vt> <owner's vt>]
# A session's own are the login scope that real.py noted in <folder>/scope, which outlives the unit, and every
# control group with a process that has DWERG_LAB=<folder> in its environment. Its programs inherit that, and the
# account's systemd manager gives it to the units it starts for them. The account's other logins do not have it.
# <folder> goes when nothing is left, so one that stays is a session that did not end cleanly.
dir=$1 user=$2 vt=${3:-} home=${4:-}
uid=$(id -u "$user")
slice=${LAB_SLICE:-/sys/fs/cgroup/user.slice/user-$uid.slice}

[ -z "$vt" ] || [ "$(cat "${LAB_ACTIVE:-/sys/class/tty/tty0/active}")" != "tty$vt" ] || chvt "$home"

scope=/sys/fs/cgroup$(sed -n 's/^0:://p' "$dir/scope" 2>/dev/null)
case $scope in "$slice"/*.scope) ;; *) scope= ;; esac
own() {
    [ -z "$(cat "${scope:-/dev/null}/cgroup.procs" 2>/dev/null)" ] || echo "$scope"
    find "$slice" -name cgroup.procs ! -path '*/init.scope/*' 2>/dev/null | while read -r file; do
        while read -r pid; do
            grep -qzxF "DWERG_LAB=$dir" "/proc/$pid/environ" && echo "${file%/*}" && break
        done <"$file"
    done 2>/dev/null
}
end() {
    while read -r group; do echo 1 >"$group/cgroup.kill"; done
}
all=$(own)
# The login session goes first, because its programs would start the account's units again.
[ -z "$scope" ] || grep -xF "$scope" <<<"$all" | end
# As the account, because root has no business with its systemd manager.
runuser=(timeout 15 runuser -u "$user" -- env -i PATH=/usr/bin LC_ALL=C XDG_RUNTIME_DIR="/run/user/$uid")
"${runuser[@]}" /bin/bash "$dir/restore.sh" "$dir" <<<"$all"
restored=$?
for _ in {1..20}; do
    left=$(own)
    [ -n "$left" ] || break
    end <<<"$left"
    sleep 0.1
done
[ -z "$left" ] || echo "still running: $left" >&2
[ $restored = 0 ] || echo "the systemd manager of $user is not as it was" >&2
[ -z "$left" ] && [ $restored = 0 ] || exit 1
case $dir in /tmp/dwerg-lab-real-*) rm -rf "$dir" ;; esac
