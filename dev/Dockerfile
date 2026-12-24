# The build and test environment: what the compositor and shell link, headless rendering, and GNOME
# itself for side-by-side comparison. Arch, because the target machine runs Arch Linux ARM.
FROM archlinux:latest
RUN pacman -Syu --noconfirm --needed \
      base-devel git rustup mold clang pkgconf just cargo-nextest jq python imagemagick \
      wayland wayland-protocols libinput seatd libxkbcommon xkeyboard-config mesa libglvnd vulkan-swrast \
      vulkan-icd-loader vulkan-tools libdisplay-info pixman fontconfig freetype2 pipewire pam dbus \
      systemd-libs libxcursor xorg-xwayland xwayland-satellite \
      gnome-shell mutter gnome-session gnome-control-center nautilus adwaita-icon-theme adwaita-fonts \
      gsettings-desktop-schemas gtk4-demos python-gobject \
      sway grim wtype wl-clipboard wayland-utils weston foot \
 && pacman -Scc --noconfirm
ENV CARGO_HOME=/cache/cargo RUSTUP_HOME=/cache/rustup
WORKDIR /src
