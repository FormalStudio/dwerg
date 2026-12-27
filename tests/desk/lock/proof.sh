#!/bin/sh
# What pam_exec asks in the tests of the lock, with the password at standard input.
if [ "$1" = late ]; then
    [ "$(cat)" != late ]
    exit
fi
if [ "$1" = away ]; then
    [ "$(cat)" != away ]
    exit
fi
lock=$(sed -n 's/^PPid:\t//p' "/proc/$PPID/status")
echo >>"/tmp/dwerg-tries-$lock"
case $(cat) in
right) exit 0 ;;
hang) exec sleep 1000 ;;
hold) sleep 4 ;;
crash) kill -KILL "$PPID" ;;
noon) echo "This account is closed until noon." ;;
esac
exit 1
