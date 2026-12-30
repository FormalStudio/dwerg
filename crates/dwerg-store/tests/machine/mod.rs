//! A machine that is a folder: a database of pacman with two repositories, the catalogs of the distribution and of a Flatpak
//! remote, an AUR on this computer, and programs that write down what they are asked and change that folder.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use dwerg_store::{
    Environment, Error, Event, OfferId, Phase, Question, QuestionId, Reach, RemoteId, SourceId, Store, Transaction,
};
use flate2::{Compression, write::GzEncoder};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use tempfile::TempDir;

const CATALOG: &str = r#"<?xml version="1.0"?>
<components version="1.0" origin="archlinux-arch-extra">
  <component type="desktop-application">
    <id>org.example.Notes</id><pkgname>notes</pkgname><name>Notes</name><summary>Write things down</summary>
    <icon type="cached" width="64" height="64">notes.png</icon>
    <categories><category>Office</category></categories>
  </component>
</components>"#;

pub const FLATHUB: &str = r#"<?xml version="1.0"?>
<components version="0.8" origin="flatpak">
  <component type="desktop">
    <id>org.example.Notes.desktop</id><name>Notes</name><summary>Notes, by its makers</summary>
    <screenshots><screenshot type="default"><image type="source" width="800" height="600">https://example.org/1.png</image></screenshot></screenshots>
    <bundle type="flatpak">app/org.example.Notes/x86_64/stable</bundle>
  </component>
  <component type="desktop">
    <id>org.example.Paint</id><name>Paint</name><summary>Draw</summary>
    <url type="homepage">https://paint.example.org</url>
    <bundle type="flatpak">app/org.example.Paint/x86_64/stable</bundle>
  </component>
</components>"#;

const PACMAN_CONF: &str = r#"case "$1" in
--repo-list) printf 'core\nextra\n' ;;
IgnorePkg) cat "$M/held" ;;
--repo) cat "$M/servers" 2>/dev/null || echo "file://$M/mirror" ;;
esac"#;

/// What is installed is in `flatpak-apps` and `flatpak-runtimes`, as `flatpak list` says it, and what each remote has in
/// `remote-<name>`: a reference, a version and a commit. An installation or an update really changes the first by the
/// second.
const FLATPAK: &str = r#"tab=$(printf '\t')
verb=$1
shift
reach=
for word; do
  case $word in
  --user) reach=user ;;
  --system) reach=system ;;
  esac
done
for last; do :; done
case $verb in
remotes) cat "$M/flatpak-remotes" ;;
remote-add) printf '%s\tFlathub\t%s\tuser\n' "$3" "${4%flathub.flatpakrepo}" >> "$M/flatpak-remotes" ;;
remote-ls)
  if [ -e "$M/no-summary-$last" ]; then echo 'error: No summary cached' >&2; exit 1; fi
  case "$*" in
  *--updates*)
    while IFS=$tab read -r ref version commit; do
      awk -F '\t' -v ref="$ref" -v remote="$last" -v reach="$reach" -v commit="$commit" -v version="$version" \
        '"app/" $1 == ref && $2 == remote && $3 == reach && $5 != commit { print ref "\t" version }' "$M/flatpak-apps"
    done < "$M/remote-$last" ;;
  *) awk -F '\t' '{ print $1 "\t" $2 "\t3.0\302\240MB\t9.0 MB" }' "$M/remote-$last" ;;
  esac ;;
remote-info) awk -F '\t' -v ref="$last" '$1 == ref { print $3 "0123456789" }' "$M/remote-$3" ;;
list)
  if [ -e "$M/stalls" ]; then sleep 60; fi
  case "$*" in
  *--runtime*)
    if [ -e "$M/no-runtimes" ]; then echo 'error: no runtimes' >&2; exit 1; fi
    if [ -e "$M/hold" ]; then
      said=$(cat "$M/flatpak-runtimes")
      mv "$M/hold" "$M/holds-runtimes"
      for _ in $(seq 400); do if [ -e "$M/go" ]; then break; fi; sleep 0.05; done
      echo "$said"
      exit
    fi ;;
  *) if [ -e "$M/no-apps" ]; then echo 'error: no apps' >&2; exit 1; fi ;;
  esac
  case "$*" in
  *--runtime*) cat "$M/flatpak-runtimes" ;;
  *=runtime) cat "$M/flatpak-uses" ;;
  *) cat "$M/flatpak-apps" ;;
  esac ;;
install)
  printf 'Installing 1/2… ███ 50%%\r'
  if [ -e "$M/hang" ]; then touch "$M/hangs"; sleep 60; fi
  if [ -e "$M/gone" ]; then echo "error: Nothing matches $last in remote $3" >&2; exit 1; fi
  if [ -e "$M/rows" ]; then cat "$M/rows"; fi
  if [ -e "$M/meanwhile" ]; then . "$M/meanwhile"; fi
  if [ "$reach" = "$(cat "$M/denied" 2>/dev/null)" ]; then echo 'error: Flatpak system operation Deploy not allowed for user' >&2; exit 1; fi
  printf 'Installing 2/2… ███ 100%%\nInstallation complete.\n'
  row=$(awk -F '\t' -v ref="$last" '$1 == ref { print $2 "\t" $3 }' "$M/remote-$3")
  printf '%s\t%s\t%s\t%s\tPaint\tDraw\n' "${last#app/}" "$3" "$reach" "$row" >> "$M/flatpak-apps"
  if [ -e "$M/after" ]; then . "$M/after"; fi ;;
uninstall)
  echo 'Uninstalling…'
  awk -F '\t' -v ref="${last#app/}" -v reach="$reach" '$1 != ref || $3 != reach' "$M/flatpak-apps" > "$M/new"
  cat "$M/new" > "$M/flatpak-apps" ;;
update)
  if [ "$1" = --appstream ]; then exit; fi
  echo 'Updating…'
  if [ -e "$M/gone" ]; then echo 'error: Unable to load summary' >&2; exit 1; fi
  if [ "$reach" = "$(cat "$M/denied" 2>/dev/null)" ]; then echo 'error: Flatpak system operation Deploy not allowed for user' >&2; exit 1; fi
  while IFS=$tab read -r ref origin of version commit rest; do
    if [ "app/$ref" = "$last" ] && [ "$of" = "$reach" ]; then
      row=$(awk -F '\t' -v ref="$last" '$1 == ref { print $2 "\t" $3 }' "$M/remote-$origin")
    else
      row="$version$tab$commit"
    fi
    printf '%s\t%s\t%s\t%s\t%s\n' "$ref" "$origin" "$of" "$row" "$rest"
  done < "$M/flatpak-apps" > "$M/new"
  cat "$M/new" > "$M/flatpak-apps" ;;
esac"#;

const PKEXEC: &str = r#"if [ -e "$M/meanwhile" ]; then . "$M/meanwhile"; fi
if [ -e "$M/deny" ]; then exit 126; fi
shift
exec "$@""#;

/// It speaks as the real one does: what it fetches first, then the question, and only after a yes the change. Of packages that
/// were built it asks about `unseen` or refuses them for `gate`.
const HELPER: &str = r#"echo ready
if [ -e "$M/busy" ]; then echo 'error: failed to init transaction (unable to lock database)'; exit 1; fi
if [ -e "$M/hang" ]; then
  echo ' notes-2.0-1-any downloading...'
  read -r word
  echo "$word" > "$M/heard"
  echo 'Interrupt signal received'
  exit 1
fi
verb=$1
shift
if [ "$verb" = install-files ]; then
  read -r told
  printf '%s\n' "$told" >> "$M/told"
  needed=${told%%]*}
  if [ -e "$M/gate" ]; then printf 'refused: %s\n' "$(cat "$M/gate")"; exit 1; fi
  if [ -e "$M/unseen" ]; then
    printf 'asks-about %s\n' "$(cat "$M/unseen")"
    read -r word
    echo "$word" >> "$M/heard"
    case $word in yes-to*) ;; *) echo 'error: cancelled'; exit 1 ;; esac
  fi
fi
if [ -e "$M/refuses" ] && case "$*" in *"$(cat "$M/refuses")"*) true ;; *) false ;; esac; then
  echo 'error: target not found: it'
  exit 1
fi
echo "Package ($#)  New Version"
echo 'commit?'
read -r word
if [ "$word" != go ]; then echo 'error: cancelled'; exit 1; fi
echo ':: Processing package changes...'
if [ -e "$M/silent" ]; then sleep 4; touch "$M/went-on"; fi
record() {
  mkdir -p "$L/$1-$2"
  printf '%%NAME%%\n%s\n\n%%VERSION%%\n%s\n\n%%REASON%%\n%s\n\n' "$1" "$2" "$3" > "$L/$1-$2/desc"
}
for thing; do
  case $verb in
  *files) name=${thing##*/}; version=${name%-*}; name=${name%-*-*-*}; version=${version#"$name"-} ;;
  *) name=$thing; version=$(cat "$M/version-$name" 2>/dev/null || echo 9-1) ;;
  esac
  does=installing
  if [ -e "$L/$name-$version/desc" ]; then does=reinstalling; fi
  for old in "$L/$name-"[0-9]*; do rm -rf "$old"; done
  case $verb in
  remove | take-back) echo "removing $name..."; continue ;;
  esac
  echo "$does $name..."
  reason=0
  if [ "$verb" = install-needed ]; then reason=1; fi
  case $needed in *"\"$name\""*) reason=1 ;; esac
  record "$name" "$version" "$reason"
  if [ "$verb" = install ] && [ -e "$M/needs-$name" ]; then
    needed=$(cat "$M/needs-$name")
    if [ ! -s "$L/$needed-1-1/desc" ]; then echo "installing $needed..."; record "$needed" 1-1 1; fi
  fi
done
if [ "$verb" = upgrade ]; then echo 'upgrading notes...'; sed -i 's/^1.0-1$/2.0-1/' "$L/notes-1.0-1/desc"; fi
if [ -e "$M/after" ]; then . "$M/after"; fi
if [ -e "$M/dies" ]; then exit 1; fi"#;

const MAKEPKG: &str = r#"base=$(sed -n 's/^pkgname=//p' PKGBUILD)
echo "==> Making package: $base"
if [ "$(cat "$M/broken" 2>/dev/null)" = "$base" ]; then echo '==> ERROR: A failure occurred in build().'; exit 4; fi
cd "$PKGDEST"
for name in "$base" "$base-debug"; do
  : > "$name-9-1-any$PKGEXT"
  : > "$name-9-1-any$PKGEXT.sig"
done"#;

/// What it says is what a test wrote: of who manages an id in `managed`, of the others that nobody does. `does` is what an
/// operation changes on the machine.
const FSPEC: &str = r#"if [ "$1" = activity ]; then echo "$M/activity"; exit; fi
shift 2
if [ "$1" = search ]; then
  if [ -e "$M/refuse" ]; then echo 'Error: no catalog' >&2; exit 1; fi
  cat "$M/spec-finds"
  exit
fi
verb=$2
shift 2
file=apps.star
if [ "$1" = --file ]; then file=$2; fi
if [ "$1" = --help ]; then
  if [ -e "$M/help-hangs" ]; then sleep 60; fi
  if [ -e "$M/help-is-slow" ]; then sleep 1; fi
  if [ -e "$M/help-fails" ]; then echo 'Error: no memory' >&2; exit 1; fi
  if [ -e "$M/help-beside" ]; then exec >&2; fi
  echo '      --detach'
  if [ ! -e "$M/old" ]; then echo '      --approve-built <NAME>'; fi
  exit
fi
if [ -e "$M/stuck" ]; then sleep 60; fi
if [ -e "$M/breaks-$verb" ]; then cat "$M/breaks-$verb" >&2; exit 2; fi
if [ -e "$M/old" ]; then
  case $verb in where|managed|review|result|update|upgrade)
    printf "error: unrecognized subcommand '%s'\n\nUsage: fspec app [OPTIONS] <COMMAND>\n\nFor more information, try '--help'.\n" $verb >&2
    exit 2 ;;
  esac
fi
case $verb in
where)
  if [ -e "$M/where" ]; then cat "$M/where"; exit; fi
  if [ -e "$M/no-spec" ]; then echo 'Error: spec.star:3: undefined: package' >&2; exit 1; fi
  if [ -e "$M/spec/$file" ]; then exists=true; else exists=false; fi
  echo "{\"host\":\"desk\",\"account\":\"me\",\"file\":\"$file\",\"for\":\"user\",\"list\":\"desk/me\",\"exists\":$exists,\"loaded\":$exists,\"reason\":null}" ;;
init) mkdir -p "$(dirname "$M/spec/$file")"; echo 'APPS = {}' > "$M/spec/$file" ;;
managed)
  if [ -e "$M/slow-managed" ]; then sleep 60; fi
  for id; do
    case $id in
    *:*) grep -F "\"id\":\"$id\"" "$M/managed" || echo "{\"id\":\"$id\",\"state\":\"unmanaged\",\"declared\":null,\"file\":null,\"list\":null,\"reason\":null}" ;;
    esac
  done ;;
review)
  if [ -e "$M/hang" ]; then touch "$M/hangs"; sleep 60; fi
  cat "$M/review"
  if [ -e "$M/review-next" ]; then mv "$M/review-next" "$M/review"; fi
  if [ -e "$M/review-then" ]; then mv "$M/review-then" "$M/review-next"; fi ;;
result) cat "$M/result" 2>/dev/null || { echo 'Error: there is no operation op1' >&2; exit 1; } ;;
*)
  if [ -e "$M/refuse" ]; then echo 'Error: host desk already declares btop (pacman); it is installed by the spec' >&2; exit 1; fi
  if [ -e "$M/does" ]; then . "$M/does"; fi
  if [ -e "$M/unheard" ]; then cat "$M/unheard" >&2; exit 1; fi
  echo "{\"op\":\"op1\",\"dir\":\"$M/activity\",\"socket\":\"$M/activity/op1.sock\"}" ;;
esac"#;

pub struct Machine {
    dir: TempDir,
    aur: String,
    /// More that the AUR has: what the RPC says of it, and the files of its script.
    pub offered: Offered,
}

/// By its name, what the RPC says of a package and the files of its script.
pub type Offered = Arc<Mutex<Vec<(String, String, Vec<(String, String)>)>>>;

impl Machine {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let offered = Offered::default();
        let machine = Self { aur: serve_aur(offered.clone()), dir, offered };
        let sync = "root/var/lib/pacman/sync";
        let core = archive(&[("glibc-2.0-1/desc", &desc("glibc", "2.0-1", "The C library", ""))]);
        machine.write(&format!("{sync}/core.db"), &gzip(&core));
        machine.write(&format!("{sync}/extra.db"), &compress_to_vec(&*extra("2.0-1"), CompressionLevel::Fastest));
        for (name, version) in [("glibc", "2.0-1"), ("notes", "1.0-1")] {
            let text = desc(name, version, "Installed", "");
            machine.write(&format!("root/var/lib/pacman/local/{name}-{version}/desc"), text.as_bytes());
        }
        machine.write("root/etc/os-release", b"NAME=\"Arch Linux\"\nID=arch\n");
        machine.write("root/usr/share/swcatalog/xml/extra.xml.gz", &gzip(CATALOG.as_bytes()));
        machine.write("root/usr/share/swcatalog/icons/archlinux-arch-extra/64x64/notes.png", b"");
        machine.write("root/var/lib/flatpak/appstream/flathub/x86_64/active/appstream.xml", FLATHUB.as_bytes());
        for empty in [
            "held",
            "flatpak-apps",
            "flatpak-runtimes",
            "flatpak-uses",
            "managed",
            "spec-finds",
            "log",
            "spec/spec.star",
            "spec/apps.star",
        ] {
            machine.write(empty, b"");
        }
        machine.write("flatpak-remotes", b"flathub\tFlathub\thttps://dl.flathub.org/repo/\tsystem\n");
        let flathub = "app/org.example.Notes/x86_64/stable\t2.1\tn2n2n2n2n2n2\n\
                       app/org.example.Paint/x86_64/stable\t1.0\tp1p1p1p1p1p1\n";
        machine.write("remote-flathub", flathub.as_bytes());
        machine.write("version-btop", b"1.4-1");
        let programs = [
            ("pacman-conf", PACMAN_CONF),
            ("flatpak", FLATPAK),
            ("pkexec", PKEXEC),
            ("helper", HELPER),
            ("makepkg", MAKEPKG),
            ("fspec", FSPEC),
        ];
        for (name, script) in programs {
            let root = machine.dir.path().display();
            let begin = format!(
                "#!/bin/sh\nM='{root}'\nL=\"$M/root/var/lib/pacman/local\"\necho \"{name} $*\" >> \"$M/log\"\n"
            );
            machine.write(&format!("programs/{name}"), format!("{begin}{script}\n").as_bytes());
        }
        make_programs(&machine.path("programs"), &machine.path("bin"));
        machine
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn write(&self, name: &str, content: &[u8]) {
        let file = self.path(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    pub fn environment(&self) -> Environment {
        Environment {
            root: self.path("root"),
            home: self.path("home"),
            data: self.path("data"),
            cache: self.path("cache"),
            runtime: Some(self.path("run")),
            path: format!("{}:/usr/bin:/bin", self.path("bin").display()).into(),
            arch: "x86_64".into(),
            languages: Vec::new(),
            aur: self.aur.clone(),
            spec: None,
            helper: self.path("bin/helper"),
            elevate: Some("pkexec".into()),
            is_root: false,
            patience: Duration::from_secs(30),
            silence: Duration::from_secs(60),
        }
    }

    pub fn store(&self) -> Store {
        Store::of(self.environment(), Default::default())
    }

    /// The same, but with a spec.
    pub fn store_with_spec(&self) -> Store {
        Store::of(Environment { spec: Some(self.path("spec/spec.star")), ..self.environment() }, Default::default())
    }

    /// What programs were asked to change, without what only reads. Paths of the machine are written `M`.
    pub fn changes(&self) -> Vec<String> {
        let log = fs::read_to_string(self.path("log")).unwrap().replace(&self.dir.path().display().to_string(), "M");
        fs::write(self.path("log"), "").unwrap();
        let reads =
            ["pacman-conf", "flatpak list", "flatpak remote-ls", "flatpak remotes", "flatpak remote-info", "pkexec"];
        let asks =
            ["where", "managed", "review", "result", "install --help"].map(|verb| format!("spec.star app {verb}"));
        let is_change = |line: &&str| {
            !reads.iter().any(|read| line.starts_with(read))
                && !asks.iter().any(|ask| line.contains(ask))
                && *line != "fspec activity --dir"
        };
        log.lines().filter(is_change).map(str::to_owned).collect()
    }

    /// Says what fspec would of an operation, and closes.
    pub fn stream(&self, lines: Vec<String>) -> JoinHandle<()> {
        self.streams(vec![lines])
    }

    /// Says one thing of an operation and nothing more, until there is a file `activity/over`.
    pub fn stream_and_stay(&self, line: String) -> JoinHandle<()> {
        let (listener, over) = (self.listen(), self.path("activity/over"));
        thread::spawn(move || {
            let mut stream = accept(&listener);
            writeln!(stream, "{line}").unwrap();
            while !over.exists() {
                thread::sleep(Duration::from_millis(20));
            }
        })
    }

    /// Lets in whoever comes, again and again, and says how far an operation is, until there is a file `activity/over`. Each
    /// time the line has another `updated`, as those of fspec do.
    pub fn stream_to_all(&self, line: String, then: Then) -> JoinHandle<()> {
        let (listener, over) = (self.listen(), self.path("activity/over"));
        listener.set_nonblocking(true).unwrap();
        thread::spawn(move || {
            let mut open: Vec<UnixStream> = Vec::new();
            for turn in 1.. {
                if over.exists() {
                    break;
                }
                if let Ok((mut stream, _)) = listener.accept() {
                    let line = line.replace(r#""id":"op1""#, &format!(r#""id":"op1","updated":{turn}"#));
                    let _ = writeln!(stream, "{line}");
                    if then != Then::Closes {
                        open.push(stream);
                    }
                }
                if then == Then::Drips {
                    open.retain_mut(|stream| stream.write_all(b" ").is_ok());
                }
                thread::sleep(Duration::from_millis(20));
            }
        })
    }

    /// Is there for an operation and lets nobody in. It has no room for one more as long as what is returned is there.
    pub fn stream_to_nobody(&self) -> (UnixListener, Vec<UnixStream>) {
        let listener = self.listen();
        rustix::net::listen(&listener, 0).unwrap();
        let address = SocketAddrUnix::new(self.path("activity/op1.sock")).unwrap();
        let mut waiting = Vec::new();
        loop {
            let one = socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::NONBLOCK, None).unwrap();
            match connect(&one, &address) {
                Ok(()) => waiting.push(one.into()),
                Err(error) => {
                    assert_eq!(error, rustix::io::Errno::AGAIN);
                    return (listener, waiting);
                }
            }
        }
    }

    /// The same of several operations, one after the other.
    pub fn streams(&self, all: Vec<Vec<String>>) -> JoinHandle<()> {
        let listener = self.listen();
        thread::spawn(move || {
            for lines in all {
                let mut stream = accept(&listener);
                for line in lines {
                    writeln!(stream, "{line}").unwrap();
                }
            }
        })
    }

    /// Has something installed without the store.
    pub fn has(&self, name: &str, version: &str) {
        let text = desc(name, version, "Installed", "");
        self.write(&format!("root/var/lib/pacman/local/{name}-{version}/desc"), text.as_bytes());
    }

    /// Says who manages something, as `fspec app managed` does. `more` is the rest of the line, with a comma before.
    pub fn manages(&self, id: &str, state: &str, more: &str) {
        let mut all = fs::read_to_string(self.path("managed")).unwrap();
        all.push_str(&format!("{{\"id\":\"{id}\",\"state\":\"{state}\"{more}}}\n"));
        self.write("managed", all.as_bytes());
    }

    /// Has the next operations of fspec do this to the machine, in the words of a shell.
    pub fn fspec_does(&self, script: &str) {
        self.write("does", script.as_bytes());
    }

    /// Begins an operation that goes on until its process is ended.
    pub fn stream_until_ended(&self) -> JoinHandle<()> {
        let listener = self.listen();
        thread::spawn(move || {
            let mut process = Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
            let mut stream = accept(&listener);
            writeln!(stream, "{}", operation(process.id(), "running", "resolving", r#","cancellable":true"#)).unwrap();
            assert!(!process.wait().unwrap().success());
            let ended = r#","error":"Error: stopped","outcome":{"state":"failed","commit":null,"code":"cancelled"}"#;
            writeln!(stream, "{}", operation(process.id(), "failed", "resolving", ended)).unwrap();
        })
    }

    fn listen(&self) -> UnixListener {
        let folder = self.path("activity");
        fs::create_dir_all(&folder).unwrap();
        UnixListener::bind(folder.join("op1.sock")).unwrap()
    }
}

/// What [`Machine::stream_to_all`] does once it has said how far it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Closes,
    Stays,
    /// Goes on with a line that never ends.
    Drips,
}

/// How long anything here is waited for, so that a test that would wait for ever fails.
pub const LIMIT: Duration = Duration::from_secs(90);

/// Asks again and again until there is an answer.
pub fn wait<T>(what: &str, mut answer: impl FnMut() -> Option<T>) -> T {
    let began = Instant::now();
    loop {
        if let Some(answer) = answer() {
            return answer;
        }
        assert!(began.elapsed() < LIMIT, "{what} never came");
        thread::sleep(Duration::from_millis(2));
    }
}

fn accept(listener: &UnixListener) -> UnixStream {
    listener.set_nonblocking(true).unwrap();
    let stream = wait("somebody who listens", || listener.accept().ok()).0;
    stream.set_nonblocking(false).unwrap();
    stream
}

/// A line of the stream of fspec. `more` is the rest of it, with a comma before.
pub fn operation(pid: u32, state: &str, phase: &str, more: &str) -> String {
    format!(
        r#"{{"v":1,"type":"update","op":{{"id":"op1","kind":"install","pid":{pid},"state":"{state}","phase":"{phase}"{more}}}}}"#
    )
}

/// Copies scripts to where they are run. Another process does it: a test beside this one that starts a program while a
/// script is open here to be written would keep it open, and nobody can run such a one.
pub fn make_programs(from: &Path, to: &Path) {
    for file in fs::read_dir(from).unwrap() {
        fs::set_permissions(file.unwrap().path(), fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(Command::new("cp").arg("-r").arg(from).arg(to).status().unwrap().success());
}

/// The last line of an operation of fspec that lacks a yes to something, by its code.
pub fn lacks(code: &str, why: &str) -> String {
    let outcome = format!(r#"{{"state":"failed","commit":null,"pushed":false,"code":"{code}"}}"#);
    operation(1, "failed", "resolving", &format!(r#","error":"Error: {why}","outcome":{outcome}"#))
}

/// The last line of an operation, with what came of it.
pub fn ended(state: &str, outcome: &str) -> String {
    let more = format!(r#","outcome":{{"state":"{outcome}","commit":"abc1234","pushed":true,"code":null}}"#);
    operation(1, state, "pushing", &more)
}

pub fn distro(reference: &str) -> OfferId {
    OfferId { source: SourceId::Distro, reference: reference.into() }
}

pub fn aur(reference: &str) -> OfferId {
    OfferId { source: SourceId::Aur, reference: reference.into() }
}

/// An app of the machine's Flathub.
pub fn flathub(id: &str) -> OfferId {
    flatpak("flathub", Reach::Machine, id)
}

pub fn flatpak(remote: &str, reach: Reach, id: &str) -> OfferId {
    let source = SourceId::Flatpak(RemoteId::new(remote, reach));
    OfferId { source, reference: format!("app/{id}/x86_64/stable") }
}

/// What a transaction told until its end.
pub struct Told {
    pub phases: Vec<Phase>,
    pub questions: Vec<Question>,
    pub result: Result<(), Error>,
}

/// The next event, which has to come before this.
fn next(transaction: &Transaction, until: Instant) -> Event {
    loop {
        // One that says something again and again has to end too.
        assert!(Instant::now() < until, "it never ends");
        match transaction.events().try_recv() {
            Ok(event) => return event,
            Err(error) => assert!(!error.is_closed(), "it ended without a word"),
        }
        thread::sleep(Duration::from_millis(1));
    }
}

pub fn finish(transaction: &Transaction, answer: bool) -> Told {
    finish_with(transaction, |_| answer)
}

pub fn finish_with(transaction: &Transaction, mut answer: impl FnMut(&Question) -> bool) -> Told {
    let (mut phases, mut questions) = (Vec::new(), Vec::new());
    let until = Instant::now() + LIMIT;
    loop {
        match next(transaction, until) {
            Event::Progress(progress) if phases.last() == Some(&progress.phase) => {}
            Event::Progress(progress) => phases.push(progress.phase),
            Event::Question(id, question) => {
                let answer = answer(&question);
                questions.push(question);
                assert!(transaction.answer(id, answer), "it waits for that");
            }
            Event::Ended(result) => return Told { phases, questions, result },
        }
    }
}

/// Waits until it asks something.
pub fn asks(transaction: &Transaction) -> (QuestionId, Question) {
    let until = Instant::now() + LIMIT;
    loop {
        match next(transaction, until) {
            Event::Question(id, question) => return (id, question),
            Event::Ended(result) => unreachable!("it ended with {result:?}"),
            Event::Progress(_) => {}
        }
    }
}

/// Waits until it does this and can be ended.
pub fn until(transaction: &Transaction, phase: Phase) {
    let until = Instant::now() + LIMIT;
    loop {
        match next(transaction, until) {
            Event::Progress(progress) if progress.phase == phase && progress.can_cancel => return,
            Event::Ended(result) => unreachable!("it ended with {result:?}"),
            _ => {}
        }
    }
}

pub fn extra(notes: &str) -> Vec<u8> {
    archive(&[
        (&format!("notes-{notes}/desc"), &desc("notes", notes, "Write things down", "")),
        ("btop-1.4-1/desc", &desc("btop", "1.4-1", "Watch the machine", "%CSIZE%\n512\n\n%PROVIDES%\ntop=1\n\n")),
    ])
}

fn desc(name: &str, version: &str, about: &str, more: &str) -> String {
    format!("%NAME%\n{name}\n\n%VERSION%\n{version}\n\n%DESC%\n{about}\n\n{more}")
}

pub fn archive(files: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = tar::Builder::new(Vec::new());
    for (name, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        archive.append_data(&mut header, Path::new(name), text.as_bytes()).unwrap();
    }
    archive.into_inner().unwrap()
}

pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    packed.write_all(bytes).unwrap();
    packed.finish().unwrap()
}

/// The RPC and the scripts of two packages, one of which needs the other.
fn serve_aur(offered: Offered) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = answer_aur(stream, &offered);
        }
    });
    format!("http://{address}")
}

fn answer_aur(mut stream: TcpStream, offered: &Offered) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let request = lines.next().unwrap_or_else(|| Ok(String::new()))?;
    // It is not answered before it has said all.
    for line in lines {
        if line?.is_empty() {
            break;
        }
    }
    let path = request.split(' ').nth(1).unwrap_or_default();
    let paint = r#"{"Name":"paint-bin","PackageBase":"paint-bin","Version":"9-1","Description":"Draw","URL":"https://paint.example.org/","NumVotes":7,"Popularity":1.5,"OutOfDate":null,"Maintainer":"someone","LastModified":1797000000,"License":["MIT"],"Depends":["glibc","libpaint>=1"],"MakeDepends":["top"]}"#;
    let lib = r#"{"Name":"libpaint","PackageBase":"libpaint","Version":"9-1","Description":"For Paint","URL":null,"NumVotes":1,"OutOfDate":null,"Maintainer":null,"LastModified":1}"#;
    let body = if let Some(base) =
        path.strip_prefix("/cgit/aur.git/snapshot/").and_then(|it| it.strip_suffix(".tar.gz"))
    {
        let files = offered.lock().unwrap().iter().find(|it| it.0 == base).map(|it| it.2.clone());
        let usual = || vec![(".SRCINFO".into(), "pkgbase".into()), ("PKGBUILD".into(), format!("pkgname={base}\n"))];
        let files = files.unwrap_or_else(usual).into_iter();
        let files: Vec<_> = files.map(|(name, text)| (format!("{base}/{name}"), text)).collect();
        gzip(&archive(&files.iter().map(|(name, text)| (&**name, &**text)).collect::<Vec<_>>()))
    } else {
        let wanted = |name: &str| path.contains(&format!("={name}")) || path.contains("/search/paint");
        let found: Vec<_> = [("paint-bin", paint), ("libpaint", lib)].into_iter().filter(|it| wanted(it.0)).collect();
        let mut found: Vec<_> = found.into_iter().map(|(_, info)| info.to_owned()).collect();
        found.extend(offered.lock().unwrap().iter().filter(|it| wanted(&it.0)).map(|it| it.1.clone()));
        format!(r#"{{"resultcount":{},"results":[{}],"type":"x","version":5}}"#, found.len(), found.join(","))
            .into_bytes()
    };
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(&body)
}
