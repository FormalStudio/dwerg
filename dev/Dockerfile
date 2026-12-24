# syntax=docker/dockerfile:1.20
# The build and test environment, on Arch because the target machine runs Arch Linux ARM.
#
#   docker build -t dwerg-dev dev               everything, GNOME included for side-by-side comparison
#   docker build -t dwerg-ci --target ci dev    what `just ci` needs, for GitHub Actions
#
# Golden images depend on Mesa's software drivers, so versions are fixed. On x86-64 by the base image's digest and a
# day of the Arch archive. Arch Linux ARM keeps no archive: there the image in the registry, which is named after this
# file's hash and never overwritten, is the pin (.github/workflows/ci.yml).
ARG SNAPSHOT=2026/12/23

FROM archlinux@sha256:754e5935939a70ad97ee24578ecab61bd0d04575d9d6ad0a4063bda57c825d36 AS root-amd64
ARG SNAPSHOT
RUN echo "Server = https://archive.archlinux.org/repos/$SNAPSHOT/\$repo/os/\$arch" > /etc/pacman.d/mirrorlist

FROM alpine:3.23 AS fetch-arm64
RUN apk add --no-cache curl gnupg tar libarchive-tools \
 && base=http://os.archlinuxarm.org/os/ArchLinuxARM-aarch64-latest.tar.gz \
 && curl -fsSL --retry 5 -o /root.tar.gz "$base" && curl -fsSL --retry 5 -o /root.tar.gz.sig "$base.sig" \
 && gpg --batch --keyserver hkps://keyserver.ubuntu.com --recv-keys 68B3537F39A313B3E574D06777193F152BDBE6A6 \
 && gpg --batch --verify /root.tar.gz.sig /root.tar.gz \
 && mkdir /rootfs && bsdtar -xpf /root.tar.gz -C /rootfs --exclude ./boot --exclude ./usr/lib/firmware --exclude ./usr/lib/modules \
 && rm /root.tar.gz

FROM scratch AS root-arm64
COPY --from=fetch-arm64 /rootfs /
# The kernel and its firmware are three quarters of what an upgrade would download.
RUN rm -f /etc/resolv.conf \
 && pacman-key --init && pacman-key --populate archlinuxarm \
 && sed -i 's/^#\?\(CheckSpace\)/#\1/; s/^#\?DownloadUser.*//; s/^\[options\]/[options]\nDisableSandbox/' /etc/pacman.conf \
 && (pacman -Rdd --noconfirm linux-aarch64 linux-firmware || true)

FROM root-${TARGETARCH} AS ci
RUN pacman -Syu --noconfirm --needed \
      base-devel git rustup mold clang pkgconf just cargo-nextest sccache jq python \
      wayland wayland-protocols libinput seatd libxkbcommon libxkbcommon-x11 libxcb xkeyboard-config mesa libglvnd vulkan-swrast \
      vulkan-icd-loader libdisplay-info pixman fontconfig freetype2 pipewire pam dbus systemd-libs libxcursor \
      adwaita-fonts adwaita-icon-theme \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
ENV DWERG_DEV=1 CARGO_HOME=/cache/cargo RUSTUP_HOME=/cache/rustup \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-Clink-arg=-fuse-ld=mold"
WORKDIR /src

FROM ci AS dev
RUN pacman -Syu --noconfirm --needed \
      imagemagick vulkan-tools xorg-xwayland xwayland-satellite wayland-utils \
      gnome-shell mutter gnome-session gnome-control-center nautilus \
      gsettings-desktop-schemas gtk4-demos python-gobject \
      sway grim wtype wl-clipboard weston foot \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
