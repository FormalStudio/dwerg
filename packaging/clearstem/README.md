# dwerg-clearstem

An optional package for GTK's apps in Dwerg's session: FreeType, cairo and GTK 4 with the patches of
[Clearstem](https://github.com/aurora-silicon/clearstem), which give small letters firmer stems.

* **It replaces nothing.** The three libraries are in `/usr/lib/dwerg-clearstem`, and a line for each in
  `/etc/ld.so.conf.d/00-dwerg-clearstem.conf` puts it before Arch's own.
* **It holds no update back.** A library is used only while Arch's is of the very same version. After an update of `freetype2`, `cairo` or
  `gtk4` a hook of pacman's takes the line of that library away, and puts it back when this package has the new version too. During the
  update programs load Arch's, and after one that was aborted they do so until pacman's next transaction.
* **It changes nothing by itself.** Without a variable that its patches read (`CLEARSTEM_*`, and the older
  `FREETYPE_MACOS_*` and `CAIRO_MACOS_GAMMA`) the libraries draw what Arch's draw. Dwerg's session sets
  `CLEARSTEM_MODE` and `CLEARSTEM_DARKEN`, and nothing sets one in GNOME, so apps look as before there. An app that asks FreeType itself
  for darker stems gets them for TrueType fonts too, which Arch's has only for others.
* **Apps from Flatpak and Nix** have libraries of their own and do not read this machine's list, so nothing changes for them.

Each library is built by Arch's own recipe for the version that the machine has, with one patch more. The patches come unchanged from
Clearstem at commit `cb3bc57f5ca024c7bbb0574522dbabf03642fa62`, under the MIT licence in `patches/LICENSE`:

| Here | There |
| --- | --- |
| `patches/freetype2.patch` | `patches/freetype2/0004-clearstem-stem-darkening-and-gamma.patch` |
| `patches/cairo.patch` | `patches/cairo/0001-clearstem-polarity-linear-glyph-gamma.patch` |
| `patches/gtk4.patch` | `patches/gtk4/0001-clearstem-gsk-polarity-text-gamma.patch` |

The text of each library's licence is installed with the package, and the source that it was built from is beside the package in the release:
Arch's recipe with the patch, and in `patched` the tree that they make.
Portions of this software are copyright © The FreeType Project (https://freetype.org). All rights reserved.

`packaging/clearstem/build` builds the package and tests it on this kind of machine. `packaging/clearstem/build --check` says whether the
last release has the versions that Arch has now, and CI asks that once a day.
