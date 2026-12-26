#!/bin/sh
# What a machine has beside an app that shares the screen, and then the program: PipeWire with its session manager, and the
# portal on the socket $PORTAL, since no systemd is here to tell the compositor which program is the portal.
set -eu
# As logind says it. Without it Chromium takes the session for X11 and offers no window and no screen.
export XDG_SESSION_TYPE=wayland
mkdir -p "$HOME/.config/pipewire/pipewire.conf.d"
cp "$(dirname "$0")/microphones.conf" "$HOME/.config/pipewire/pipewire.conf.d/"
pipewire &
until [ -S "$XDG_RUNTIME_DIR/pipewire-0" ]; do sleep 0.1; done
wireplumber &
pipewire-pulse &
until [ -S "$XDG_RUNTIME_DIR/pulse/native" ]; do sleep 0.1; done
# A browser gives a page from a file no names of microphones.
python3 -m http.server --bind 127.0.0.1 --directory "$(dirname "$0")" 8000 &
until curl --silent --output /dev/null http://127.0.0.1:8000/; do sleep 0.1; done
WAYLAND_DISPLAY=$PORTAL /usr/lib/xdg-desktop-portal-dwerg &
exec "$(dirname "$0")/portal" "$@"
