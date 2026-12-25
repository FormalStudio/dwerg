# GNOME's settings without GNOME, on top of the image that `just ci` runs in: the real `dconf`, and the schemas of the programs
# whose keys Dwerg takes over or lends. crates/dwerg-settings/tests/gnome/run.sh builds it.
ARG BASE
FROM ${BASE}
RUN pacman -Syu --noconfirm --needed dconf gsettings-desktop-schemas \
 && pacman -Swdd --noconfirm mutter gnome-shell gnome-settings-daemon \
 && for package in /var/cache/pacman/pkg/mutter-*.zst /var/cache/pacman/pkg/gnome-s*.zst; do \
      bsdtar -xf "$package" -C / --include 'usr/share/glib-2.0/schemas/*' || exit 1; done \
 && glib-compile-schemas /usr/share/glib-2.0/schemas \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
