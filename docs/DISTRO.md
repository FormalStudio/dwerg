# The distribution

Status: a goal, stated by the owner on 2026-12-29. Nothing of it is built. What Dwerg does for it now is in
[`GAPS.md`](GAPS.md). The claims about other projects below are from memory and have to be checked before a decision
rests on them.

## Goal

A Linux distribution of the owner's own, based on Arch, with Dwerg as its desktop.

* The optimisations CachyOS is known for: packages built for newer x86-64 levels, a tuned kernel and scheduler,
  link-time and profile-guided builds where they pay.
* What this ecosystem adds on top: Dwerg, NativeDesktop apps, Trove, formalboot.
* FormalSpec, optional and on by default: the installed system is described by a spec and can be applied again.
* An installer written with NativeDesktop, and a live environment to try it and to install from.
* A site that replaces the current ecosystem site.

It has to serve five kinds of machine: old computers, old Macs, modern Macs, modern PCs and gaming PCs. The point of
the old ones is to revive them.

## What exists

| Part | Where | State |
| --- | --- | --- |
| Desktop | this repository | In use on the MacBook. The gaps of 2026-12-29 are being closed, see `GAPS.md` |
| App toolkit and GNOME look | `FormalStudio/NativeDesktop` (`nd`, `nd-adwaita`) | Shared by Dwerg and the apps. May be extended for the installer |
| Declarative system | `FormalStudio/formalspec` | Applies hosts today. `pacman(file = ...)` installs a package its project publishes. Has an `installer/iso` directory |
| Boot splash | `FormalStudio/formalboot` | Works on KMS |
| App store | `FormalStudio/store` | Moved out of this repository on 2026-12-30. Its package is `dwerg-store` |
| File manager and viewer | Trove | Answers `org.freedesktop.FileManager1` and the previewer |
| Sharing with phones | [PolyDrop](https://github.com/v4sj4n/PolyDrop) 0.1.0: AirDrop and Quick Share | Runs on the owner's MacBook, where the spec's `hosts/mbp14-linux/airdrop` installs it. How Dwerg and Trove use it is in [nearby-sharing.md](design/nearby-sharing.md), package 3S. Both are built and wait for a test with phones |
| Linux on Apple Silicon | Aurora Silicon on Arch Linux ARM, on the owner's MacBook Pro 14 M4 | Its packages and kernel are pinned in the dotfiles' `fspec.lock` |
| Current site | `FormalStudio/formalos-website` (Astro, `os.formalsnake.dev`), checked out as `~/Developer/ecosystem/formalsnake-os` | To be replaced |

`~/Developer/ecosystem/FormalOS/SPEC.md` is something else: an idea for a kernel in Rust. This distribution runs on
Linux.

## What Dwerg builds for it now

The installer asks what Settings asks, so those parts are written once, in two crates that need no running Dwerg
session:

| Crate | Has | Installer page |
| --- | --- | --- |
| `crates/dwerg-setup` | Models over the system bus and files: time zones with a lookup from coordinates, locale and formats, host name, keyboard layouts, users, Wi-Fi join | none, it has no UI |
| `crates/dwerg-setup-ui` | Views over those models: the time zone map, language and formats, keyboard layout picker, user form, Wi-Fi join | Language, Keyboard, Time Zone, Network, Your Account |

The Updates section of About (firmware through fwupd, packages through pacman with a polkit helper) is the
distribution's updater.

## The app store

Asked for on 2026-12-29: a store in the manner of Bazaar, written with NativeDesktop, that works with FormalSpec and
without it. It has no catalogue of its own and never will: it shows what the machine's existing sources carry.

It is in [`FormalStudio/store`](https://github.com/FormalStudio/store), with its decisions, design and research, and has a
package of its own, `dwerg-store`. Dwerg pins its backend by rev, for the Updates page of Settings and for the update check,
so both show one list. That repository takes nothing from this one. Without the package the Updates page lists what is new and
cannot update packages, since the helper that polkit starts is in it.

## Parts still to design

| Part | Questions it has to answer |
| --- | --- |
| Base and repositories | Which Arch repositories are used as they are and which packages are rebuilt. Where they are built, signed and hosted |
| x86-64 levels | Old computers need the baseline (v1 or v2), modern ones gain from v3 and v4. One repository per level, chosen by the installer from the CPU |
| Kernel | CachyOS's kernel as it is, or the same patches on our own build. A separate kernel line for Apple Silicon |
| Apple Silicon | Arch Linux ARM with Aurora Silicon's packages. How far the installer can go beside macOS, and what stays a step in macOS |
| Sharing with phones | PolyDrop in the default install, for Quick Share on every machine. AirDrop needs an Apple Silicon Mac with Broadcom Wi-Fi: `omdrop-awdl` with `rssi-sync-threshold` at -60 and `election-metric` left alone, and a kernel with `aurora-silicon/linux` #8039 and #9044. Until Aurora's kernel has both, ours carries them, in place of the pacman hook that builds the driver on the owner's MacBook |
| Old Macs | Intel Macs with and without the T2 chip: Wi-Fi firmware, keyboard, audio, fan control |
| Gaming PCs | NVIDIA driver choice, Steam and Proton, the two GPU rules of roadmap package 2R, the game panel of 3M |
| Old computers | Which of Dwerg's effects go off by themselves (blur is already off on power saver), memory budget for 4 GB |
| Live environment | The ISO, its boot loader for BIOS and UEFI, a Dwerg session that runs from memory, the installer as its first window |
| Installer | Pages: language, keyboard, network, time zone, disk, account, FormalSpec on or off, summary, progress, restart. Disk: whole disk, beside another system, by hand; encryption; file system and snapshots |
| FormalSpec at install | What the first spec holds, where it lives, how a later `fspec apply` and the Updates page agree |
| First start | Nothing to click through: the account from the installer logs in to a finished desktop |
| Site | What it shows first, downloads per machine kind, documentation, where it is hosted. It replaces `formalos-website` |
| Name and branding | Not decided |

## Order

1. The gaps mission lands (`GAPS.md`): Settings is complete and the reusable parts exist.
2. A mission for the distribution: packages and repositories, the live ISO, the installer, the site. It is tested in
   virtual machines on g815 before it touches a disk.
3. Hardware passes on one machine of each of the five kinds.
