#!/bin/bash
# Runs one desktop as the slot user on a VT of its own.   session.sh <folder> <command...>
# What it writes goes to the unit's RuntimeDirectory, which only this account can open and which systemd
# deletes with the session. after.sh cleans up, because this may not live long enough to do it.
dir=$1 state=$RUNTIME_DIRECTORY
shift
cd ~ || exit 1
systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY
# after.sh knows by this what the manager started for the desktop.
systemctl --user set-environment "DWERG_LAB=$DWERG_LAB"

for v in CONFIG DATA CACHE STATE; do
    export "XDG_${v}_HOME=$state/${v,,}"
    mkdir -p "$state/${v,,}"
done
mkdir -p "$XDG_CONFIG_HOME/dconf"
cp -r "$dir/local.d" "$state"
# With an empty cache the indexer would read the whole home again in every session.
printf '[org/freedesktop/tracker/miner/files]\nindex-recursive-directories=@as []\n' >"$state/local.d/10-real"
dconf compile "$XDG_CONFIG_HOME/dconf/user" "$state/local.d"

desktop=
ended() {
    trap '' TERM HUP INT
    kill "$desktop"
    # after.sh has harder means than a second request.
    for ((SECONDS = 0; SECONDS < 5; )); do
        kill -0 "$desktop" || exit
        sleep 0.1
    done
    exit
} 2>/dev/null
trap ended TERM HUP INT

# A build that was dropped in is not installed here, so its command says {root} where it means its own tree.
"${@//\{root\}/$dir/root}" &
desktop=$!
# real.py holds this lock as long as it lives. A wait for it costs no wakeups, which are being counted.
flock "$dir/alive" kill -TERM $$ &
wait $desktop
