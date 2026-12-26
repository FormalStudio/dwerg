#!/usr/bin/env python3
"""Owns the lab's QEMU process on the VM host (macOS, Apple silicon, or Linux with KVM).

  vm.py <lab dir> install          build the disk from the root filesystem, print the log
  vm.py <lab dir> up [options]     start a private copy of the image and serve it
      --cold       boot instead of starting from the snapshot
      --gl         give the guest the host's GPU, always with --cold: QEMU cannot store its state
      --gpus 2     one output each on two graphics cards, always with --cold
      --timed      hold the host's lock for measurements
  vm.py <lab dir> stop             end every VM and delete what they left

`up` prints one JSON line {"port": ...} when QEMU runs, then takes commands on stdin, one per line:
`save <tag>` (snapshot), `keep` (stop, and make the copy the new image), `serial` (the console log) and
`take <n>` (n bytes of pictures from the guest). Each is answered with a JSON line, `take` with the bytes.
One VM runs at a time on a host, and the next waits for it: two side by side miss frames of each other's making.
When stdin closes, which is also what happens when the ssh connection or the driver dies, QEMU is killed
and the private copy deleted. QEMU itself exits when this process does.

The lab copies hosts/<name>.toml here as bin/host.json.
"""
import argparse, fcntl, json, os, platform, select, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path

LAB = Path(sys.argv[1])
RUNS = LAB / "runs"
IMAGE = LAB / "image.qcow2"
MAC = platform.system() == "Darwin"
HOST = json.loads((LAB / "bin/host.json").read_text())
ARCH = HOST["arch"]
QEMU = Path(LAB / "qemu/bin" if HOST.get("build_qemu") else "/usr/bin") / f"qemu-system-{ARCH}"
QEMU_IMG = QEMU.with_name("qemu-img")
MACHINE, CONSOLE = {"aarch64": ("virt", "ttyAMA0"), "x86_64": ("q35", "ttyS0")}[ARCH]
CPUS, MEMORY = 6, 4096
OUTPUTS = ["video=Virtual-1:3024x1964@60", "video=Virtual-2:2560x1440@60e"]


def out_of(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True).stdout


def away():
    """Whether every desktop session on this machine is locked."""
    seats = [s["session"] for s in json.loads(out_of("loginctl", "list-sessions", "--json=short") or "[]") if s.get("seat")]
    return all("yes" in out_of("loginctl", "show-session", s, "-p", "LockedHint") for s in seats)


def quota():
    return f"CPUQuota={100 * HOST['cores_away' if away() else 'cores_present']}%"


class WhileAsked:
    """Around a wait: ends this script when the driver at the other end of stdin is gone."""

    def __enter__(self):
        self.over = threading.Event()
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        end = select.poll()
        end.register(0, select.POLLHUP)
        while not self.over.is_set():
            if end.poll(500):
                os._exit(1)

    def __exit__(self, *_):
        self.over.set()


def alone():
    """Waits until no other VM of the lab runs here. The lock goes when this process does: the script that `behave` starts in
    this one's place keeps it, and QEMU does not get it."""
    file = LAB / "vm.lock"
    lock = os.open(file, os.O_RDWR | os.O_CREAT, 0o666)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print(f"waiting for the VM of {file.read_text().strip()}", file=sys.stderr, flush=True)
        with WhileAsked():
            fcntl.flock(lock, fcntl.LOCK_EX)
    os.ftruncate(lock, 0)
    os.write(lock, f"{os.environ.get('LAB_WHO', 'someone')}, since {time.strftime('%H:%M:%S')}\n".encode())
    os.set_inheritable(lock, True)


def behave(timed):
    """Starts this script again below everyone else's work, and on Linux in a scope with limits."""
    if os.environ.get("LAB_SCOPE"):
        return
    alone()
    again = [sys.executable, *sys.argv]
    if MAC:
        os.environ["LAB_SCOPE"] = "taskpolicy"
        os.execvp("taskpolicy", ["taskpolicy", "-c", "utility", *again])
    if timed:
        # Taken before the look for a game, because another agent that holds it may well run one. The
        # descriptor goes on to the script started below and with it the lock.
        lock = os.open(HOST["lock"], os.O_RDONLY | os.O_CREAT, 0o666)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("someone else is measuring here, waiting for them", file=sys.stderr, flush=True)
            with WhileAsked():
                fcntl.flock(lock, fcntl.LOCK_EX)
        os.set_inheritable(lock, True)
    game = out_of("pgrep", "-U", str(os.getuid()), "-af", "SteamLaunch|gamescope|wineserver").strip()
    if game:
        sys.exit(f"a game is running here, so no VM starts: {game.splitlines()[0][:100]}")
    available = next(int(l.split()[1]) for l in open("/proc/meminfo") if l.startswith("MemAvailable")) / (1 << 20)
    if available - 1.25 * MEMORY / 1024 < HOST["spare_gb"]:
        sys.exit(f"only {available:.1f} GB of memory is available here, and {HOST['spare_gb']} have to stay free")
    # Six processors that are all of the fast kind: a thread that lands on a slow core is noise.
    fast = Path("/sys/devices/cpu_core/cpus")
    pin = ["taskset", "-c", fast.read_text().strip()] if fast.exists() else []
    unit = f"dwerg-lab-{os.getpid()}.scope"
    os.execvp("systemd-run", ["systemd-run", "--user", "--scope", "--quiet", "--collect", f"--unit={unit}", "--nice=19",
                              "-p", quota(), "-p", "MemoryHigh=50%", "-p", "RuntimeMaxSec=1h",
                              f"--setenv=LAB_SCOPE={unit}", *pin, *again])


def follow_owner():
    """Lowers the limit when the owner comes back during a run, and raises it when he leaves."""
    last = None
    while True:
        now = quota()
        if now != last:
            subprocess.run(["systemctl", "--user", "set-property", "--runtime", os.environ["LAB_SCOPE"], now])
            last = now
        time.sleep(10)


def base(memory=MEMORY, display="none"):
    return [str(QEMU), "-accel", "hvf" if MAC else "kvm", "-machine", MACHINE, "-cpu", "host",
            "-smp", str(CPUS), "-m", str(memory), "-nodefaults", "-display", display,
            "-run-with", "exit-with-parent=on", "-device", "virtio-rng-pci"]


def disk(path, fmt, name, readonly=False):
    # Every disk is a throwaway copy or being built, so nothing waits for the platter.
    node = {"driver": fmt, "node-name": name, "read-only": readonly, "discard": "unmap", "cache": {"no-flush": True},
            "file": {"driver": "file", "filename": str(path), "cache": {"no-flush": True}}}
    return ["-blockdev", json.dumps(node), "-device", f"virtio-blk-pci,drive={name},serial={name}"]


def pack_installer(work):
    """The tarball as an initramfs, without the parts an installer never opens, plus our files."""
    rootfs, top = LAB / "src/rootfs", "." if ARCH == "aarch64" else "root.x86_64"
    skip = [f"{top}/{p}" for p in ("usr/lib/firmware", "boot", "usr/share/man", "usr/share/doc", "usr/share/locale",
                                   "usr/share/vim", "usr/include")]
    cpio = work / "initrd"
    os.environ["LC_ALL"] = "en_US.UTF-8" if MAC else "C.UTF-8"
    with open(cpio, "wb") as out:
        subprocess.run(["bsdtar", "-cf", "-", "--format", "newc", *[a for s in skip for a in ("--exclude", s)],
                        "-s", f"#^{top}/##", f"@{rootfs}"], stdout=out, check=True)
        stage = work / "stage"
        shutil.copytree(LAB / "install", stage / "lab")
        shutil.copy(LAB / "install/init", stage / "init")
        os.chmod(stage / "init", 0o755)
        extra = ["init", "lab"]
        if ARCH == "aarch64":
            subprocess.run(["bsdtar", "-xf", str(rootfs), "-C", str(work), "./boot/Image"], check=True)
            kernel = work / "boot/Image"
        else:
            # Arch's bootstrap has no kernel. In its package all drivers this needs are built in but the network's.
            package = next(LAB.glob("src/linux-*.pkg.tar.zst"))
            subprocess.run(["bsdtar", "-xf", str(package), "-C", str(stage), "--include", "usr/lib/modules/*/vmlinuz",
                            "--include", "usr/lib/modules/*/modules.*", "--include", "*/virtio_net.ko*",
                            "--include", "*failover.ko*"], check=True)
            kernel = work / "vmlinuz"
            os.replace(next(stage.glob("usr/lib/modules/*/vmlinuz")), kernel)
            extra.append("usr")
        out.write(b"\0" * (-out.tell() % 512))
        subprocess.run(["bsdtar", "-cf", "-", "--format", "newc", "--uid", "0", "--gid", "0", "-C", str(stage), *extra],
                       stdout=out, check=True)
    return cpio, kernel


def install():
    RUNS.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="install-", dir=RUNS))
    try:
        cpio, kernel = pack_installer(work)
        img, out = work / "image.qcow2", work / "boot.tar"
        subprocess.run([str(QEMU_IMG), "create", "-q", "-f", "qcow2", str(img), "14G"], check=True)
        with open(out, "wb") as f:
            f.truncate(256 << 20)
        cache = LAB / "src/packages.qcow2"
        if not cache.exists():
            subprocess.run([str(QEMU_IMG), "create", "-q", "-f", "qcow2", str(cache), "8G"], check=True)
        cmd = base(6144) + ["-kernel", str(kernel), "-initrd", str(cpio), "-append",
                            f"console={CONSOLE} rdinit=/init panic=1", "-no-reboot", "-serial", "stdio",
                            "-nic", "user,model=virtio-net-pci"]
        cmd += disk(img, "qcow2", "root") + disk(LAB / "src/rootfs", "raw", "src", True) + disk(out, "raw", "out")
        cmd += disk(cache, "qcow2", "packages")
        ok = False
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True, errors="replace") as p:
            for line in p.stdout:
                print(line.rstrip(), flush=True)
                ok = ok or "LAB-INSTALL ok" in line
        if not ok:
            sys.exit("the installer failed, its log is above")
        subprocess.run(["bsdtar", "-xf", str(out), "-C", str(work)], check=True)
        for name in ("kernel", "initramfs-linux.img", "packages.txt"):
            os.replace(work / name, LAB / name)
        os.replace(img, IMAGE)
    finally:
        shutil.rmtree(work, ignore_errors=True)


class Qmp:
    def __init__(self, path):
        for _ in range(200):
            try:
                self.sock = socket.socket(socket.AF_UNIX)
                self.sock.connect(path)
                break
            except OSError:
                time.sleep(0.05)
        else:
            raise SystemExit("QEMU did not open its control socket")
        self.file = self.sock.makefile("rw")
        self.file.readline()
        self("qmp_capabilities")

    def __call__(self, command, **arguments):
        self.file.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.file.flush()
        while True:
            reply = json.loads(self.file.readline())
            if "return" in reply or "error" in reply:
                return reply

    def job(self, command, **arguments):
        """Runs a background job to its end. Returns the error, if any."""
        reply = self(command, **{"job-id": command}, **arguments)
        while "error" not in reply:
            job = next(j for j in self("query-jobs")["return"] if j["id"] == command)
            if job["status"] == "concluded":
                self("job-dismiss", id=command)
                return job.get("error", "")
            time.sleep(0.05)
        return reply["error"]["desc"]

    def save(self, tag):
        """Stores memory, devices and disk under `tag` in the disk's own file, in place of an older one."""
        nodes = self("query-named-block-nodes", flat=True)["return"]
        if any(s["name"] == tag for n in nodes if n["node-name"] == "root" for s in n["image"].get("snapshots", [])):
            error = self.job("snapshot-delete", tag=tag, devices=["root"])
            if error:
                return error
        return self.job("snapshot-save", tag=tag, vmstate="root", devices=["root"])


def clone(src, dst):
    if MAC:
        subprocess.run(["/bin/cp", "-c", str(src), str(dst)], check=True)
    else:
        subprocess.run(["cp", "--reflink=auto", "--sparse=always", str(src), str(dst)], check=True)


taken = 0


def take(path, size):
    """Passes on the next `size` bytes the guest wrote to its picture port, raw, without a JSON line."""
    global taken
    with open(path, "rb") as f:
        deadline = time.time() + 20
        while os.fstat(f.fileno()).st_size < taken + size:
            if time.time() > deadline:
                raise SystemExit("the guest sent fewer picture bytes than it said")
            time.sleep(0.005)
        f.seek(taken)
        sys.stdout.buffer.write(f.read(size))
        sys.stdout.buffer.flush()
    taken += size


def graphics(gl, gpus):
    """The guest's graphics cards. With two there is one output on each, and with `gl` the second stays
    a plain one: QEMU can drive one accelerated card, and a card that only shows is the harder case."""
    def card(driver, outputs):
        return ["-device", json.dumps({"driver": driver, "max_outputs": outputs, "xres": 3024, "yres": 1964,
                                       "max_hostmem": 1 << 30})]
    first = "virtio-gpu-gl-pci" if gl else "virtio-gpu-pci"
    return card(first, 2) if gpus == 1 else card(first, 1) + card("virtio-gpu-pci", 1)


def up(args):
    cold = args.cold or args.gl or args.gpus > 1 or not HOST["snapshot"]
    RUNS.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="vm-", dir=RUNS))
    # A unix socket path has to stay under 104 bytes on macOS.
    sockdir = tempfile.mkdtemp(prefix="lab-", dir="/tmp")
    proc = None
    # Held by the thread that cleans up first, and the process ends before another gets it. A signal can
    # arrive in that same thread meanwhile, which then does it twice, harmlessly.
    ending = threading.RLock()
    expected = threading.Event()

    def clean(*_):
        ending.acquire()
        expected.set()
        if proc and proc.poll() is None:
            proc.kill()
            proc.wait()
        shutil.rmtree(work, ignore_errors=True)
        shutil.rmtree(sockdir, ignore_errors=True)
        os._exit(0)

    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, clean)
    try:
        img = work / "image.qcow2"
        clone(IMAGE, img)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        display = f"egl-headless,rendernode={HOST['gl']}" if args.gl else "none"
        cmd = base(display=display) + ["-kernel", str(LAB / "kernel"), "-initrd", str(LAB / "initramfs-linux.img"), "-append",
                        " ".join([f"root=/dev/vda rw quiet console={CONSOLE}", *OUTPUTS]),
                        "-serial", f"file:{work}/serial.log", "-qmp", f"unix:{sockdir}/qmp,server=on,wait=off",
                        # The guest reaches nothing, and only this host's loopback reaches the guest.
                        "-netdev", f"user,id=net,restrict=on,hostfwd=tcp:127.0.0.1:{port}-:22",
                        "-device", "virtio-net-pci,netdev=net,mac=52:54:00:12:34:56",
                        "-rtc", "base=2026-12-24T10:00:00,clock=vm"]
        cmd += graphics(args.gl, args.gpus)
        cmd += ["-device", "virtio-serial-pci", "-chardev", f"file,id=pictures,path={work}/pictures",
                "-device", "virtserialport,chardev=pictures,name=lab"]
        cmd += disk(img, "qcow2", "root")
        if not cold:
            cmd += ["-loadvm", "ready"]
        proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=sys.stderr)
        qmp = Qmp(f"{sockdir}/qmp")
        print(json.dumps({"port": port, "pid": proc.pid, "dir": str(work)}), flush=True)

        def watch():
            proc.wait()
            if not expected.is_set():
                print(f"QEMU ended with {proc.returncode}", file=sys.stderr, flush=True)
                clean()

        threading.Thread(target=watch, daemon=True).start()
        if not MAC:
            threading.Thread(target=follow_owner, daemon=True).start()
        for line in sys.stdin:
            verb, _, arg = line.strip().partition(" ")
            if verb == "save":
                print(json.dumps({"save": qmp.save(arg)}), flush=True)
            elif verb == "keep":
                expected.set()
                qmp("quit" if HOST["snapshot"] else "system_powerdown")
                proc.wait(60)
                os.replace(img, IMAGE)
                print(json.dumps({"keep": IMAGE.stat().st_blocks * 512}), flush=True)
                break
            elif verb == "reset":
                # As the button does it: what the guest had not written to its disk is gone.
                print(json.dumps({"reset": qmp("system_reset")}), flush=True)
            elif verb == "take":
                take(work / "pictures", int(arg))
            elif verb == "serial":
                print(json.dumps({"serial": (work / "serial.log").read_text(errors="replace")[-20000:]}), flush=True)
    finally:
        clean()


def stop():
    # Every VM of the lab has its private copy of the image on its command line, and no other QEMU has.
    ours = f"qemu-system-{ARCH}.*{RUNS}/"
    subprocess.run(["pkill", "-f", ours])
    time.sleep(0.5)
    left = out_of("pgrep", "-f", ours)
    for d in RUNS.glob("*-*"):
        shutil.rmtree(d, ignore_errors=True)
    print(json.dumps({"left": left.split()}))


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("dir")
    p.add_argument("verb", choices=["install", "up", "stop"])
    for flag in ("--cold", "--gl", "--timed"):
        p.add_argument(flag, action="store_true")
    p.add_argument("--gpus", type=int, default=1)
    args = p.parse_args()
    if args.verb == "stop":
        stop()
    else:
        behave(args.timed)
        install() if args.verb == "install" else up(args)
