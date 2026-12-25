# The apps that people use, on top of the image that `just ci` runs in. Apart from dev/Dockerfile, so that another version of a
# browser is not another image for every push. tests/apps/run.sh builds it.
ARG BASE
FROM ${BASE}
RUN pacman -Syu --noconfirm --needed \
      gtk3 gtk4 python-gobject python-pyqt6 qt6-wayland chromium electron firefox ghostty wl-clipboard \
      libadwaita xdg-desktop-portal xdg-desktop-portal-gtk \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
