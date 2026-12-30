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
| File manager and viewer | Trove | Answers `org.freedesktop.FileManager1` and the previewer |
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
without it. It has no repository of its own and never will: it shows what the machine's existing sources carry.

| Question | Decision |
| --- | --- |
| Where it lives | `crates/dwerg-store` (catalog, sources, transactions, no UI) and `apps/dwerg-store` (the app) |
| Sources | Every source the machine already has: the distro's repositories (pacman's sync databases on Arch, CachyOS's included), the AUR, every Flatpak remote (Flathub first). Names, icons, pictures and ratings come from AppStream, which those sources publish |
| With FormalSpec | An install is `fspec app install <id>`: a commit to the spec, applied, pushed. Search is `fspec search`. Where the entry goes in the spec is a setting: the file, and this machine or this user |
| Nothing behind the spec | With FormalSpec on, installs, removals and updates all go through the spec, AUR packages and Flatpak remotes other than Flathub included: fspec gets an `aur()` source and app entries that keep a remote. What the spec cannot do is refused with the reason, never done directly. Removing an app another file of the spec declares is refused and names that file |
| Without FormalSpec | The same transactions run directly: a Flatpak app into the installation its remote belongs to (the user's, or the machine's, which asks for the password), the distro's package manager through polkit, an AUR package built as the user and installed the same way |
| Which of the two | Decided when it starts: FormalSpec when `fspec` is installed and the machine has a spec, and a switch in the store's settings |
| Updates | One list with the Updates page of Settings, from the same crate |
| Bazaar, GNOME Software, Discover | GPL. Read for behaviour, never copied |

Task `store`, started beside the gaps mission. Design in `docs/design/store/`, facts in `docs/research/store.md`.

## Parts still to design

| Part | Questions it has to answer |
| --- | --- |
| Base and repositories | Which Arch repositories are used as they are and which packages are rebuilt. Where they are built, signed and hosted |
| x86-64 levels | Old computers need the baseline (v1 or v2), modern ones gain from v3 and v4. One repository per level, chosen by the installer from the CPU |
| Kernel | CachyOS's kernel as it is, or the same patches on our own build. A separate kernel line for Apple Silicon |
| Apple Silicon | Arch Linux ARM with Aurora Silicon's packages. How far the installer can go beside macOS, and what stays a step in macOS |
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
