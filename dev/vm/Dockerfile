# syntax=docker/dockerfile:1.20
# Builds for the lab's ARM guest on an x86-64 machine. BASE is the image of dev/Dockerfile.
ARG BASE
FROM $BASE
RUN pacman -Sy --noconfirm --needed aarch64-linux-gnu-gcc bc cpio \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/*
