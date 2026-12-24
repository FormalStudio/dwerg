#!/bin/bash
# Turns the plain Arch Linux (ARM) root into the lab's guest. Runs in a chroot inside the installer.
set -euo pipefail

pacman-key --init
if [ "$(uname -m)" = aarch64 ]; then
    keyring=archlinuxarm kernel=linux-aarch64
else
    keyring=archlinux kernel=linux
    echo 'Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch' >/etc/pacman.d/mirrorlist
fi
pacman-key --populate "$keyring"
sed -i 's/^#\?ParallelDownloads.*/ParallelDownloads = 10/; s/^CheckSpace/#CheckSpace/' /etc/pacman.conf

# There is no hardware here that wants firmware, and it is a gigabyte.
mapfile -t firmware < <(pacman -Qq | grep '^linux-firmware' || true)
[ ${#firmware[@]} = 0 ] || pacman -Rdd --noconfirm "${firmware[@]}"

# Autodetection would look at the installer, so the modules are named.
mkdir -p /etc/mkinitcpio.conf.d
cat >/etc/mkinitcpio.conf.d/lab.conf <<'C'
MODULES=(virtio_pci virtio_blk virtio_gpu ext4)
HOOKS=(base systemd modconf block filesystems)
C

mapfile -t packages < <(sed 's/#.*//' /tmp/lab/packages | tr -s ' \n' '\n' | sed '/^$/d')
pacman -Syu --noconfirm --needed "$kernel" mkinitcpio "${packages[@]}"
# Leaves the installed versions in the cache disk and drops older ones.
pacman -Sc --noconfirm >/dev/null
pacman -Q >/boot/packages.txt

echo lab >/etc/hostname
echo 'LANG=en_US.UTF-8' >/etc/locale.conf
echo 'KEYMAP=us' >/etc/vconsole.conf
sed -i 's/^#en_US.UTF-8/en_US.UTF-8/' /etc/locale.gen
locale-gen >/dev/null
ln -sf /usr/share/zoneinfo/UTC /etc/localtime
echo '/dev/vda / ext4 rw,noatime 0 1' >/etc/fstab

# The user both sessions log in as. The password protects nothing: the guest is reachable only
# from the VM host's loopback, and ssh there takes the lab's key alone.
userdel -r alarm 2>/dev/null || true
useradd -m -u 1000 -c 'Lab' -G wheel lab
echo 'lab:lab' | chpasswd
passwd -l root >/dev/null
install -d -m 700 /root/.ssh
install -m 600 /tmp/lab/key.pub /root/.ssh/authorized_keys
cat >/etc/ssh/sshd_config.d/10-lab.conf <<'C'
PermitRootLogin prohibit-password
PasswordAuthentication no
KbdInteractiveAuthentication no
AllowUsers root
UseDNS no
C

cp -r /tmp/lab/root/. /
dconf update

# The clock is the VM's: every run shows the same date, so pictures compare. Nothing that runs by
# the clock may land in the middle of a measurement.
systemctl mask systemd-timesyncd.service systemd-networkd.service systemd-networkd.socket \
    man-db.timer archlinux-keyring-wkd-sync.timer fstrim.timer shadow.timer \
    systemd-tmpfiles-clean.timer plocate-updatedb.timer pacman-filesdb-refresh.timer \
    systemd-networkd-wait-online.service NetworkManager-wait-online.service 2>/dev/null
systemctl enable gdm.service sshd.service NetworkManager.service
systemctl set-default graphical.target
systemd-machine-id-setup >/dev/null
