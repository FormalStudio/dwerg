#!/usr/bin/env bash
# One thing changed on the g815 for the length of one run, and put back however the run ends: as root,
#   guard.sh start [cpuw=<watts sustained>] [peak=<watts for a burst>] [sched=off|<scheduler of scxctl>]
#   guard.sh stop
# It is a systemd unit, so neither a killed run nor a lost ssh leaves the change behind, and it ends by
# itself after seven minutes. Over 95 degrees for two seconds it stops the game and with it the run.
limit=/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw burst=/sys/class/powercap/intel-rapl-mmio:0/constraint_1_power_limit_uw
unit=dwerg-feel-guard was=/run/dwerg-feel-guard
case $1 in
  start)
    shift; systemctl is-active -q $unit && exit 1
    install -m 755 "$0" $was.sh
    { cat $limit $burst; scxctl get; } > $was
    systemd-run -q --collect --unit=$unit -p RuntimeMaxSec=420 -p "ExecStopPost=$was.sh restore" $was.sh watch "$@"
    sleep 3 ;;
  stop) systemctl stop $unit ;;
  watch)
    shift
    for c; do case $c in
      # Windows itself goes up to 135 and 175 on this laptop, so nothing above that is accepted.
      cpuw=[4-9][0-9]|cpuw=1[0-3][0-5]) echo "${c#*=}000000" > $limit ;;
      peak=[4-9][0-9]|peak=1[0-7][0-5]) echo "${c#*=}000000" > $burst ;;
      sched=off) scxctl stop ;;
      sched=*) scxctl switch -s "${c#*=}" -m gaming ;;
      *) echo "not known: $c"; exit 1 ;;
    esac; done
    heat=$(dirname "$(grep -l coretemp /sys/class/hwmon/*/name)")/temp1_input hot=0
    while sleep 0.5; do
      if [ "$(cat "$heat")" -gt 95000 ]; then hot=$((hot + 1)); else hot=0; fi
      [ $hot -lt 4 ] || { echo "over 95 degrees, the game is stopped"; pkill -9 -u fstest1 -f 'Cyberpunk2077|BeamNG|NoClaims|dwerg-two-gpus/godot'; exit 1; }
    done ;;
  restore)
    sed -n 1p $was > $limit; sed -n 2p $was > $burst
    [ "$(scxctl get)" = "$(tail -1 $was)" ] || scxctl switch -s lavd -m gaming || scxctl start -s lavd -m gaming
    echo "put back: $(cat $limit) and $(cat $burst) uW, $(scxctl get); it was $(paste -sd' ' $was)" ;;
esac
