# The app store: what the sources publish, and what the programs say

Facts that `crates/dwerg-store` relies on. Checked on 2026-12-29 on CachyOS (g815) and in containers of
`docker.io/library/archlinux:base`, with pacman 7.1.0, Flatpak 1.18.6 and fspec from its checkout. Where a source is a command, its output was read there.
Bazaar, GNOME Software, Discover, pamac and yay are GPL: nothing here comes from their code.

## Decision

| Part | How |
| --- | --- |
| Reading | Files, wherever there are any: pacman's databases and AppStream catalogs. Programs only for what has no file format that is promised (`pacman-conf`, `flatpak`) |
| Changing | The programs themselves: `pacman`, `flatpak`, `makepkg`, `fspec`. No libalpm and no libflatpak are linked, so an update of either never breaks the store |
| Root | One helper with seven verbs behind polkit. It starts `/usr/bin/pacman` with an argument list, never a shell. It downloads first (`-w`), asks the store, and changes something only after its yes, so a cancel is accepted before that or refused after it |
| New lists | Fetched into the user's cache. pacman's own lists change only together with an update of everything. One that is not whole never replaces the one before |
| Which engine | One does everything. With FormalSpec on, what the spec can not do is refused with the reason. Direct changes come only from that setting, or on a machine without a spec |
| Undo | `~/.local/share/dwerg/store/history.json` has what each transaction changed, dependencies included, with versions and commits. An undo restores exactly that or is refused, so never for an update. Without FormalSpec only what the package managers named belongs to it, not what somebody else installed meanwhile |
| Silence | A program that only answers has 30 seconds. One that fetches or changes something may be silent for 30 minutes, one that builds for four hours. Past that a build is ended, and a package manager is left to finish: the result is `Error::Unknown`, and nothing else begins while it runs |

## pacman

| Fact | Source |
| --- | --- |
| A list of a repository is `/var/lib/pacman/sync/<repo>.db`, a tar archive with `<name>-<version>-<release>/desc` for each package | `tar tf` of `core.db` |
| Arch packs it with gzip, CachyOS with Zstandard, under the same name | The first four bytes: `1f 8b` on Arch, `28 b5 2f fd` on g815 |
| `desc` is `%KEY%`, then its lines, then an empty line. Used: `NAME VERSION DESC URL LICENSE CSIZE ISIZE PROVIDES` | `desc` files, `repo-add(8)` |
| What is installed is `/var/lib/pacman/local/*/desc`, with `SIZE` in place of `ISIZE` | The same |
| The order of repositories decides which package of a name is installed | `pacman.conf(5)`, "Repository Sections" |
| `pacman-conf --repo-list`, `--repo <name> Server` and `IgnorePkg` give the configuration with its includes and variables resolved | `pacman-conf(8)` |
| Order of versions: epoch, version, release, by number and word segments. Sixteen pairs are in the tests of `sources/alpm.rs` with what `vercmp` said | `vercmp(8)`, run on each pair |
| Installing one package after `-Sy` without `-u` is not supported by Arch | <https://wiki.archlinux.org/title/System_maintenance#Partial_upgrades_are_unsupported> |
| A pacman whose output nobody reads any more dies of `SIGPIPE` and leaves `/var/lib/pacman/db.lck` behind | `pacman -S ... \| head -1` in a container: the next one says `unable to lock database` |
| Into a pipe it writes 4096 bytes at a time, so its lines of a download come when that is over. `stdbuf --output=L` has them come one by one | `gimp` in a container: the first line after 40 s without it, at once with it |
| A command in the background of a shell has SIGINT ignored, and so has all that it starts. `env --default-signal=INT` undoes that, without which a cancel never ends a download | `sh(1)`, "Signals and error handling"; `env(1)`; `tests/helper.rs` in `dev/box`, which runs its command that way |
| It downloads in a process of its own. `SIGINT` to pacman alone does not end that one, `SIGINT` to the process group does | The same: 339 MB were fetched after the first, none after the second |
| `pacman -Syuw --dbpath <folder>` with `local` linked to the real one fetches an update and leaves pacman's own lists alone | `tests/helper.rs`, and an update of `dav1d` in a container |

What it says with `LC_ALL=C.UTF-8 --noconfirm --noprogressbar`, which is what the engine reads:

| Line | Meaning here |
| --- | --- |
| `Package (2)  New Version ...` | How many there are |
| ` tree-2.3.2-1-x86_64 downloading...` | One more is being fetched |
| `:: Processing package changes...` | From here on nothing is ended any more |
| `installing tree...`, `upgrading`, `removing` | One more is done |
| `:: Running post-transaction hooks...` | The end |
| `error: failed to init transaction (unable to lock database)` | Another program is at it |
| `error: target not found: x` | No such package |
| `failed retrieving file ... error: 404` | The lists are older than the mirror: update first |
| `could not satisfy dependencies`, `x breaks dependency y required by z` | Something needs it |

## AppStream

| Fact | Source |
| --- | --- |
| A distribution keeps catalogs in `/usr/share/swcatalog/xml` and pictures in `/usr/share/swcatalog/icons/<origin>/<size>` | <https://www.freedesktop.org/software/appstream/docs/chap-CatalogData.html> |
| On Arch they are in the package `archlinux-appstream-data`, which nothing installs by itself. g815 did not have it | `pacman -Ql`, `pacman -Q` |
| Its `extra.xml.gz` describes 1426 desktop apps, 166 add-ons and 13 console apps. All other packages have a name and one line | Counted in the file |
| **Its pictures are JPEG XL** (`.jxl`), whatever the specification says of PNG | `ls` of the folder |
| Flatpak keeps a catalog per remote in `<installation>/appstream/<remote>/<arch>/active`: `appstream.xml.gz`, often `appstream.xml` beside it, and `icons/<size>` with PNG files | g815, Flathub |
| All files in it are dated 1970. Its age is that of the folder that `active` points to | `stat` |
| Flathub's catalog is 52 MB of XML, so it is read as a stream and once per change | `stat` |
| `<bundle type="flatpak">app/ID/ARCH/BRANCH</bundle>` says what to install | The catalog |
| Flathub marks verified apps with `flathub::verification::verified` under `custom` | The catalog, <https://docs.flathub.org/docs/for-app-authors/verification> |
| `content_rating type="oars-1.1"` holds one value per topic, from which an age follows | <https://hughsie.github.io/oars/>. The ages are the numbers of AppStream's table. The topic about homosexuality is left out on purpose: it is no reason to keep an app from anybody |
| There are no stars or reviews in it | The specification. GNOME's ODRS has them, on a server of its own, which nobody has configured as a source on a machine |

## Flatpak

| Fact | Source |
| --- | --- |
| `flatpak remotes --columns=name,title,url,options` has `user` or `system` among the options, separated by tabs | Run on g815 |
| `flatpak remote-ls --cached` answers from the summary that was fetched last, with versions and sizes | `flatpak-remote-ls(1)`, run |
| Sizes have a space that does not break: `685.2 MB` with U+00A0 | Bytes of the output |
| Progress is `Installing 1/10… ██▌ 8%  168.4 kB/s`, drawn over with a carriage return | Run with its output in a pipe |
| `error: Nothing matches org.no.Such in remote flathub`, status 1 | Run |
| `flatpak list --columns=ref` has `ID/ARCH/BRANCH`, `remote-ls --columns=ref` has `app/ID/ARCH/BRANCH` | Run |
| The column `active` is the first 12 characters of the commit. `flatpak remote-info --show-commit` has all of it | Run |
| One remote without a cached summary makes `remote-ls --updates --cached` fail for all, so each is asked by itself | Run |
| A remote of the user and one of the machine can have the same name and are two, each with its own catalog and copies | Run |
| An installation for the user needs no root and no polkit | `flatpak(1)`, "--user" |

## AUR

| Fact | Source |
| --- | --- |
| `/rpc/v5/info?arg[]=a&arg[]=b` and `/rpc/v5/search/<word>?by=name-desc` answer with JSON | <https://aur.archlinux.org/rpc/swagger>, <https://wiki.archlinux.org/title/Aurweb_RPC_interface> |
| The address may have 4443 bytes, so packages are asked for in groups of 80 | The same wiki page |
| Too short or too common a word gives `{"type":"error"}` in a good answer | Run |
| `/cgit/aur.git/snapshot/<PackageBase>.tar.gz` is the script with its files | `URLPath` of the RPC |
| The version in the RPC can be older than what a script builds, and a file can be named after another package than it holds, so `.PKGINFO` is read before it is installed | `PKGBUILD(5)`, "pkgver()" |
| makepkg refuses root and writes `<name>-<version>-<release>-<arch>.pkg.tar.zst` into `PKGDEST`, with a `-debug` one beside it where the script has debug symbols | `makepkg(8)`, a build in a container |

## FormalSpec

All of it is in `docs/shell-install.md` in formalspec, "For an app store".

| Fact | Used for |
| --- | --- |
| `fspec app where --json` says whose list an entry goes in without `--for`, and whether the file is there | What "Automatic" means, `Store::spec_list` and `Store::spec_file_exists` |
| It also has the key of the list, and `loaded` with a `reason` when an entry there would not reach the machine | `Store::scope`: for whom an app is installed and where it is written, or why it would not be |
| Whosever list names it, a package of pacman, of the AUR or of Flatpak is installed for the whole machine | `Scope::reach` is the machine with FormalSpec, also for an offer from the user's own remote |
| `outcome.pushed` is false when the commit waits on this machine, also beside `recorded` and after a failure that has a `commit` | `Transaction::is_unpushed` |
| `outcome.code` is `review` when the files of a package of the AUR are not those of the review. An install and an update always need `--approve` | The new files are shown once more, and after a second time it is `Error::Unapproved` |
| `outcome.packages` is `null` when the inventory after an upgrade could not be read, and a failed upgrade with `commit` `null` can have changed packages | `packages` is not read. After every upgrade, however it ended, the store reads the lists and the machine itself |
| `fspec app managed <id>... --json` says `here`, `elsewhere` with the file, `unmanaged` or `unknown`, and by which id the spec has it | Who removes and updates an app, `Store::removal`. `unknown` is an error and nothing is removed |
| `fspec app review aur:<name> --json` has all files of all packages that would be built. `--approve <review>` installs or updates to exactly those | The question before a build. A file without text is told of, and with such a `PKGBUILD` or `.install` nothing is approved |
| `fspec app upgrade` updates the whole distribution, and `fspec app update pacman:<name>` is refused | Every update of a package of the distribution. `Update::together` is true for them |
| An `upgrade` whose apply fails after pacman was done leaves the new packages there | `Error::Partly` with their names |
| With lists so old that the mirror has dropped a file, an install fails: `GET <mirror>/ascii-3.32-1-x86_64.pkg.tar.zst: HTTP 404` | `Error::Stale`, for which the store offers the update |
| Without a network an install fails before anything changes, also when the package is in the cache, with `failed to lookup address information`. A removal goes on and ends as `pending-push` | `Error::Offline`, `Outcome::NotPushed` |
| A package that came in for one of the AUR is `unknown` to `managed`, with the name of that one | `Store::update_refusals`: it is updated and removed with the package that needs it |
| In a review one `base` is there twice when two kinds of host build it differently, often from the same files. Names in `repo` can carry a version (`cmake>=4`) | Scripts with the same files are shown once. `repo` is not read |
| `flatpak:<remote>:<id>/<arch>/<branch>` is an app of another remote than Flathub, which the machine has to have already | The store refuses one that only the user has: FormalSpec installs for everybody |
| The launcher of `--detach` waits 20 seconds for the socket and then fails, while the operation goes on. Without a socket it does its work all the same | `Error::Unknown`. While a process with `--spec <spec>` and `--op` runs the store begins nothing, and an app that is there by then is not installed again |
| `fspec activity --dir` prints the folder of the sockets. `--detach` prints the id of the operation | Asked before the start, so that no change runs that nobody can follow |
| The last line of the socket, and `fspec app result <id> --json` after it, have `outcome.state`: `applied`, `pending-push`, `recorded`, `failed` or `unknown` | `Transaction::outcome`. No outcome is an error and never a success |
| `SIGTERM` to the process group ends it while `cancellable` is true | Cancel |
| `fspec app undo --commit <commit>` takes back one change. An update has no undo | `Store::undo`, with the commit of the record |
| `fspec search --json --offline --limit <n> -- <words>` prints one object per line. Its ids of npm, crates.io, aqua and GitHub are no sources of a machine and are left out | `Store::search` |

## polkit

| Fact | Source |
| --- | --- |
| pkexec picks the action by `org.freedesktop.policykit.exec.path`, and among several with one path by `exec.argv1` | `pkexec(1)`, checked in a container with `packaging/store` |
| 126 is a no in the dialog, 127 no right to ask or nobody to ask it | `pkexec(1)` |
| `auth_admin_keep` holds for a few minutes and for the process that asked | `polkit(8)` |
| `org.freedesktop.policykit.imply` makes a yes to one action one to others. Which ones, and why, is at the top of `packaging/store/org.dwerg.store.policy`, and `tests/helper.rs` holds it to that | `polkit(8)` |
| pkexec sets `PKEXEC_UID`, by which the helper refuses files of somebody else | `pkexec(1)` |
