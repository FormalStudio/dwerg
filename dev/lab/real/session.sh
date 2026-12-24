#!/bin/bash
# Runs one desktop as the slot user on a VT of its own, and leaves that account as it was.
#   session.sh <folder> <command...>
# What it writes goes to the unit's RuntimeDirectory, which only this account can open and which systemd
# deletes with the session.
# The account's systemd manager outlives this, so what the desktop started and set there is undone.
dir=$1 state=$RUNTIME_DIRECTORY
shift
cd ~ || exit 1
units() { systemctl --user list-units --state=active,activating --plain --no-legend | awk '{print $1}' | sort; }
units >"$state/units"
mapfile -t before < <(systemctl --user show-environment)
systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY

for v in CONFIG DATA CACHE STATE; do
    export "XDG_${v}_HOME=$state/${v,,}"
    mkdir -p "$state/${v,,}"
done
mkdir -p "$XDG_CONFIG_HOME/dconf"
cp -r "$dir/local.d" "$state"
# With an empty cache the indexer would read the whole home again in every session.
printf '[org/freedesktop/tracker/miner/files]\nindex-recursive-directories=@as []\n' >"$state/local.d/10-real"
dconf compile "$XDG_CONFIG_HOME/dconf/user" "$state/local.d"

# A build that was dropped in is not installed here, so its command says {root} where it means its own tree.
"${@//\{root\}/$dir/root}" &
desktop=$!
trap 'kill $desktop 2>/dev/null' TERM HUP INT
wait $desktop
wait $desktop 2>/dev/null

# The login session does not end while a process of it lives. They go first, because they would start the user units again.
for p in $(<"/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/cgroup.procs"); do
    [ "$p" = $$ ] || kill -9 "$p" 2>/dev/null
done
comm -13 "$state/units" <(units) | grep -v '\.slice$' | xargs -r timeout 8 systemctl --user stop 2>/dev/null
mapfile -t names < <(systemctl --user show-environment | cut -d= -f1)
systemctl --user unset-environment "${names[@]}"
systemctl --user set-environment "${before[@]}"
