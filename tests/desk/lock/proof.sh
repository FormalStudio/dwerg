#!/bin/sh
# What pam_exec asks in the tests of the lock, as `proof.sh password` with the password at standard input or as `proof.sh
# finger`. The reader does what a file named after the lock's process says.
if [ "$1" = late ]; then
    [ "$(cat)" != late ]
    exit
fi
if [ "$1" = away ]; then
    [ "$(cat)" != away ]
    exit
fi
lock=$(sed -n 's/^PPid:\t//p' "/proc/$PPID/status")
if [ "$1" = password ]; then
    echo >>"/tmp/dwerg-tries-$lock"
    case $(cat) in
    right) exit 0 ;;
    hang) exec sleep 1000 ;;
    hold) sleep 4 ;;
    crash) kill -KILL "$PPID" ;;
    noon) echo "This account is closed until noon." ;;
    esac
    exit 1
fi
echo "Place your finger on the reader"
echo "$PPID" >>"/tmp/dwerg-readers-$lock"
while [ -d "/proc/$PPID" ]; do
    case $(cat "/tmp/dwerg-finger-$lock" 2>/dev/null) in
    right) exit 0 ;;
    wrong) exit 1 ;;
    esac
    sleep 0.05
done
