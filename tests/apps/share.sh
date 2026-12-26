#!/bin/sh
# What a machine has beside an app that shares the screen, and then the program: PipeWire with its session manager, and the
# portal on the socket $PORTAL, since no systemd is here to tell the compositor which program is the portal.
set -eu
pipewire &
wireplumber &
until [ -S "$XDG_RUNTIME_DIR/pipewire-0" ]; do sleep 0.1; done
WAYLAND_DISPLAY=$PORTAL /usr/lib/xdg-desktop-portal-dwerg &
exec "$(dirname "$0")/portal" "$@"
