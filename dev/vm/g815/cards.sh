#!/bin/sh
# Writes down who has a picture on each card, at each change from the start of the machine on, in seconds since then.
last=
while :; do
    now=
    for card in /sys/kernel/debug/dri/[0-9]*/state; do
        [ -r "$card" ] || continue
        number=${card%/state}
        now="$now card${number##*/}:$(sed -n 's/^[[:space:]]*allocated by = //p' "$card" | sort -u | tr '\n' ',')"
    done
    if [ "$now" != "$last" ]; then
        read -r up _ </proc/uptime
        echo "$up$now" >>/run/cards
        last=$now
    fi
    sleep 0.1
done
