#!/bin/bash
# As the slot user, after a session: ends the units its desktop brought up in the account's systemd manager, and
# puts that manager's environment back.   restore.sh <folder>, with the session's control groups on stdin
# real.py wrote <folder>/units and <folder>/environment before the session began.
dir=$1
[ -r "$dir/units" ] && [ -r "$dir/environment" ] || exit 1
ours=() theirs=()
while read -r group; do
    unit=${group#*/user@*.service/}
    [ "$unit" != "$group" ] || continue
    while [[ $unit == *.slice/* && ${unit%%/*} == *.slice ]]; do unit=${unit#*/}; done
    unit=${unit%%/*}
    # A unit that ran before and was started again meanwhile has the session's environment, but is not the session's.
    if grep -qxF -- "$unit" "$dir/units"; then theirs+=("$unit"); else ours+=("$unit"); fi
done
# Targets have no processes. One that stays would tell the next desktop that it is running already.
mapfile -t targets < <(systemctl --user list-units --type=target --state=active,activating --plain --no-legend --full |
    awk '{print $1}' | grep -vxFf "$dir/units")
# Nor have the sockets and timers such a target asked for. It can be gone already, so this asks every installed
# target that did not run before.
mapfile -t idle < <(systemctl --user list-unit-files --type=target --plain --no-legend | awk '$1 !~ /@/ {print $1}' |
    grep -vxFf "$dir/units" | xargs -r systemctl --user show --value -p Wants -p Requires -- | tr ' ' '\n' |
    grep -E '\.(socket|timer|path)$' | sort -u | grep -vxFf "$dir/units")
ours+=("${targets[@]}" "${idle[@]}")
if [ ${#ours[@]} != 0 ]; then
    timeout 5 systemctl --user stop -- "${ours[@]}" || systemctl --user kill --signal=KILL -- "${ours[@]}"
    timeout 2 systemctl --user stop -- "${ours[@]}"
    # A killed unit counts as failed, and its name stays taken.
    systemctl --user reset-failed -- "${ours[@]}"
fi 2>/dev/null
mapfile -t names < <(systemctl --user show-environment | cut -d= -f1)
mapfile -t before <"$dir/environment"
systemctl --user unset-environment "${names[@]}" && systemctl --user set-environment "${before[@]}" || exit 1
[ ${#theirs[@]} = 0 ] || timeout 5 systemctl --user restart -- "${theirs[@]}"
