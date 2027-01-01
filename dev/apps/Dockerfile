# The apps that people use, on top of the image that `just ci` runs in. Apart from dev/Dockerfile, so that another version of a
# browser is not another image for every push. tests/apps/run.sh builds it.
ARG BASE
FROM ${BASE}
RUN pacman -Syu --noconfirm --needed \
      gtk3 gtk4 python-gobject python-pyqt6 qt6-wayland qt6ct chromium electron firefox ghostty wl-clipboard \
      libadwaita xdg-desktop-portal xdg-desktop-portal-gtk \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
# An input method with an engine that composes. The one for Pinyin would bring all of Qt's web engine.
RUN pacman -Syu --noconfirm --needed fcitx5 fcitx5-anthy \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
# Apps that only know X11. Arch has dropped GTK 2, and this is its last package.
RUN pacman -Syu --noconfirm --needed xterm ttf-dejavu python-pyqt5 sdl2-compat wine \
 && pacman -U --noconfirm https://archive.archlinux.org/packages/g/gtk2/gtk2-2.24.33-5-x86_64.pkg.tar.zst \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
# Without a session manager PipeWire connects no reader with a stream. Browsers take the microphone by PulseAudio's protocol.
RUN pacman -Syu --noconfirm --needed wireplumber pipewire-pulse \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
# The older toolkits of X11: Motif, Tk and Swing.
RUN pacman -Syu --noconfirm --needed openmotif tk jdk-openjdk \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
