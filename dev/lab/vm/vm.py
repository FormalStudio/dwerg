#!/usr/bin/env python3
"""Owns the lab's QEMU process on the VM host (macOS, Apple silicon, or Linux with KVM).

  vm.py <lab dir> install          build the disk from the root filesystem, print the log
  vm.py <lab dir> up [--cold]      start a private copy of the image and serve it
  vm.py <lab dir> stop             end every VM and delete what they left

`up` prints one JSON line {"port": ...} when QEMU runs, then takes commands on stdin, one per line:
`save <tag>` (snapshot), `keep` (stop, and make the copy the new image), `serial` (the console log) and
`take <n>` (n bytes of pictures from the guest). Each is answered with a JSON line, `take` with the bytes. When stdin closes, which is also what happens when the ssh connection or the driver
dies, QEMU is killed and the private copy deleted. QEMU itself exits when this process does.
"""
import json, os, platform, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path

LAB = Path(sys.argv[1])
RUNS = LAB / "runs"
IMAGE = LAB / "image.qcow2"
MAC = platform.system() == "Darwin"
QEMU = LAB / "qemu/bin/qemu-system-aarch64"
CPUS, MEMORY = 6, 4096
OUTPUTS = ["video=Virtual-1:3024x1964@60", "video=Virtual-2:2560x1440@60e"]


def base(memory=MEMORY):
    return [str(QEMU), "-accel", "hvf", "-machine", "virt", "-cpu", "host",
            "-smp", str(CPUS), "-m", str(memory), "-nodefaults", "-display", "none",
            "-run-with", "exit-with-parent=on", "-device", "virtio-rng-pci"]


def disk(path, fmt, name, readonly=False):
    # Every disk is a throwaway copy or being built, so nothing waits for the platter.
    node = {"driver": fmt, "node-name": name, "read-only": readonly, "discard": "unmap", "cache": {"no-flush": True},
            "file": {"driver": "file", "filename": str(path), "cache": {"no-flush": True}}}
    return ["-blockdev", json.dumps(node), "-device", f"virtio-blk-pci,drive={name}"]


def pack_installer(work):
    """The tarball as an initramfs, without the parts an installer never opens, plus our files."""
    skip = ["./usr/lib/firmware", "./boot", "./usr/share/man", "./usr/share/doc", "./usr/share/locale",
            "./usr/share/vim", "./usr/include"]
    cpio = work / "initrd"
    tar = ["bsdtar"] if shutil.which("bsdtar") else ["tar"]
    with open(cpio, "wb") as out:
        subprocess.run([*tar, "-cf", "-", "--format", "newc", *[a for s in skip for a in ("--exclude", s)],
                        "@" + str(LAB / "src/alarm.tar.gz")], stdout=out, check=True)
        stage = work / "stage"
        shutil.copytree(LAB / "install", stage / "lab")
        shutil.copy(LAB / "install/init", stage / "init")
        os.chmod(stage / "init", 0o755)
        out.write(b"\0" * (-out.tell() % 512))
        subprocess.run([*tar, "-cf", "-", "--format", "newc", "--uid", "0", "--gid", "0", "-C", str(stage),
                        "init", "lab"], stdout=out, check=True)
    subprocess.run([*tar, "-xf", str(LAB / "src/alarm.tar.gz"), "-C", str(work), "./boot/Image"], check=True)
    return cpio, work / "boot/Image"


def install():
    RUNS.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="install-", dir=RUNS))
    try:
        cpio, kernel = pack_installer(work)
        img, out = work / "image.qcow2", work / "boot.tar"
        subprocess.run([str(LAB / "qemu/bin/qemu-img"), "create", "-q", "-f", "qcow2", str(img), "14G"], check=True)
        with open(out, "wb") as f:
            f.truncate(256 << 20)
        cache = LAB / "src/packages.qcow2"
        if not cache.exists():
            subprocess.run([str(LAB / "qemu/bin/qemu-img"), "create", "-q", "-f", "qcow2", str(cache), "8G"], check=True)
        cmd = base(6144) + ["-kernel", str(kernel), "-initrd", str(cpio), "-append",
                            "console=ttyAMA0 rdinit=/init panic=1", "-no-reboot", "-serial", "stdio",
                            "-nic", "user,model=virtio-net-pci"]
        cmd += disk(img, "qcow2", "root") + disk(LAB / "src/alarm.tar.gz", "raw", "src", True) + disk(out, "raw", "out")
        cmd += disk(cache, "qcow2", "packages")
        ok = False
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True, errors="replace") as p:
            for line in p.stdout:
                print(line.rstrip(), flush=True)
                ok = ok or "LAB-INSTALL ok" in line
        if not ok:
            sys.exit("the installer failed, its log is above")
        subprocess.run(["bsdtar", "-xf", str(out), "-C", str(work)], check=True)
        for name in ("Image", "initramfs-linux.img", "packages.txt"):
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


def up(cold):
    RUNS.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="vm-", dir=RUNS))
    # A unix socket path has to stay under 104 bytes on macOS.
    sockdir = tempfile.mkdtemp(prefix="lab-", dir="/tmp")
    proc = None

    def clean(*_):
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
        cmd = base() + ["-kernel", str(LAB / "Image"), "-initrd", str(LAB / "initramfs-linux.img"), "-append",
                        " ".join(["root=/dev/vda rw quiet console=ttyAMA0", *OUTPUTS]),
                        "-serial", f"file:{work}/serial.log", "-qmp", f"unix:{sockdir}/qmp,server=on,wait=off",
                        # The guest reaches nothing, and only this host's loopback reaches the guest.
                        "-netdev", f"user,id=net,restrict=on,hostfwd=tcp:127.0.0.1:{port}-:22",
                        "-device", "virtio-net-pci,netdev=net,mac=52:54:00:12:34:56",
                        "-rtc", "base=2026-12-24T10:00:00,clock=vm",
                        "-device", json.dumps({"driver": "virtio-gpu-pci", "max_outputs": 2, "xres": 3024,
                                               "yres": 1964, "max_hostmem": 1 << 30})]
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
            print(f"QEMU ended with {proc.returncode}", file=sys.stderr, flush=True)

        threading.Thread(target=watch, daemon=True).start()
        for line in sys.stdin:
            verb, _, arg = line.strip().partition(" ")
            if verb == "save":
                print(json.dumps({"save": qmp.save(arg)}), flush=True)
            elif verb == "keep":
                qmp("quit")
                proc.wait()
                os.replace(img, IMAGE)
                print(json.dumps({"keep": IMAGE.stat().st_blocks * 512}), flush=True)
                break
            elif verb == "take":
                take(work / "pictures", int(arg))
            elif verb == "serial":
                print(json.dumps({"serial": (work / "serial.log").read_text(errors="replace")[-20000:]}), flush=True)
    finally:
        clean()


def stop():
    subprocess.run(["pkill", "-f", f"{LAB}/qemu/bin/qemu-system-aarch64"])
    time.sleep(0.5)
    left = subprocess.run(["pgrep", "-f", f"{LAB}/qemu/bin/qemu-system-aarch64"], capture_output=True, text=True).stdout
    for d in RUNS.glob("*-*"):
        shutil.rmtree(d, ignore_errors=True)
    print(json.dumps({"left": left.split()}))


if __name__ == "__main__":
    verb = sys.argv[2]
    if verb == "install":
        install()
    elif verb == "up":
        up("--cold" in sys.argv)
    elif verb == "stop":
        stop()
