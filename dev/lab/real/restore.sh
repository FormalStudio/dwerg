#!/bin/bash
# As the slot user, after a session: ends the units its desktop started in the account's systemd manager, and
# puts that manager's environment back.   restore.sh <the unit's RuntimeDirectory, with what session.sh noted>
state=$1
[ -r "$state/units" ] && [ -r "$state/environment" ] || exit 0
mapfile -t units < <(systemctl --user list-units --state=active,activating --plain --no-legend | awk '{print $1}' | sort |
    comm -13 "$state/units" - | grep -v '\.slice$')
[ ${#units[@]} = 0 ] || timeout 5 systemctl --user stop -- "${units[@]}"
mapfile -t names < <(systemctl --user show-environment | cut -d= -f1)
mapfile -t before <"$state/environment"
systemctl --user unset-environment "${names[@]}"
systemctl --user set-environment "${before[@]}"
