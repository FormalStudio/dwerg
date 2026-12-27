"""A reader and a Touch ID for the tests of the lock in the virtual machine: `net.reactivated.Fprint` on the system's bus as
far as pam_fprintd asks it, and the socket that pam_aurora_touchid hands a right password to.

  fprintd.py <folder> <password>

The folder has `wants` while the reader takes no finger, with the result that says why, and `finger` for one that is put on it,
with what comes of that. What happened is a line each in `log`."""
import socket
import sys
from pathlib import Path

from gi.repository import Gio, GLib

FOLDER, PASSWORD = Path(sys.argv[1]), sys.argv[2]
SOCKET = Path("/run/aurora-touchid-rearm.sock")
MANAGER = "/net/reactivated/Fprint/Manager"
DEVICE = "/net/reactivated/Fprint/Device/0"
INTERFACES = {
    MANAGER: """<node><interface name="net.reactivated.Fprint.Manager">
  <method name="GetDevices"><arg type="ao" direction="out"/></method>
  <method name="GetDefaultDevice"><arg type="o" direction="out"/></method>
</interface></node>""",
    DEVICE: """<node><interface name="net.reactivated.Fprint.Device">
  <method name="ListEnrolledFingers"><arg type="s" direction="in"/><arg type="as" direction="out"/></method>
  <method name="Claim"><arg type="s" direction="in"/></method>
  <method name="Release"/>
  <method name="VerifyStart"><arg type="s" direction="in"/></method>
  <method name="VerifyStop"/>
  <signal name="VerifyStatus"><arg type="s"/><arg type="b"/></signal>
  <signal name="VerifyFingerSelected"><arg type="s"/></signal>
  <property name="scan-type" type="s" access="read"/>
  <property name="name" type="s" access="read"/>
  <property name="finger-present" type="b" access="read"/>
</interface></node>""",
}


class Reader:
    def __init__(self, bus):
        self.bus, self.reads, self.touched = bus, False, False
        for path, xml in INTERFACES.items():
            bus.register_object(path, Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0], self.asked, self.has, None)
        GLib.timeout_add(20, self.look)

    def has(self, bus, who, path, interface, name):
        if name == "finger-present":
            return GLib.Variant("b", self.touched)
        return GLib.Variant("s", {"scan-type": "press", "name": "Apple secure enclave fingerprint sensor"}[name])

    def touches(self, touched):
        if touched != self.touched:
            self.touched = touched
            changed = ("net.reactivated.Fprint.Device", {"finger-present": GLib.Variant("b", touched)}, [])
            self.bus.emit_signal(None, DEVICE, "org.freedesktop.DBus.Properties", "PropertiesChanged", GLib.Variant("(sa{sv}as)", changed))

    def note(self, what):
        with open(FOLDER / "log", "a") as log:
            log.write(what + "\n")

    def says(self, signal, values):
        self.bus.emit_signal(None, DEVICE, "net.reactivated.Fprint.Device", signal, values)

    def ends(self, result):
        self.reads = False
        self.note(result)
        self.says("VerifyStatus", GLib.Variant("(sb)", (result, True)))

    def asked(self, bus, who, path, interface, method, values, call):
        answers = {"GetDevices": GLib.Variant("(ao)", ([DEVICE],)), "GetDefaultDevice": GLib.Variant("(o)", (DEVICE,)), "ListEnrolledFingers": GLib.Variant("(as)", (["right-index-finger"],))}
        call.return_value(answers.get(method))
        if method == "VerifyStart":
            GLib.timeout_add(20, self.starts)
        elif method in ("VerifyStop", "Release"):
            self.reads = False

    def starts(self):
        wants = FOLDER / "wants"
        if wants.exists():
            self.ends(wants.read_text().strip())
        else:
            self.reads = True
            self.note("reads")
            self.says("VerifyFingerSelected", GLib.Variant("(s)", ("right-index-finger",)))

    def look(self):
        finger = FOLDER / "finger"
        if self.reads and finger.exists() and (result := finger.read_text().strip()):
            finger.unlink()
            self.touches(True)
            if result == "touches":
                return True
            self.ends(result)
            self.touches(False)
        return True

    def password(self, listener, _):
        """One request, which ends where the other side stops to write."""
        way, _ = listener.accept()
        with way, way.makefile("rb") as said:
            _, _, fields = said.read().partition(b"\n")
            right = fields.split(b"\0")[1].decode() == PASSWORD
            if right:
                (FOLDER / "wants").unlink(missing_ok=True)
            self.note("armed" if right else "a wrong password")
            way.sendall(b"ok rearmed\n" if right else b"refused password\n")
        return True


reader = Reader(Gio.bus_get_sync(Gio.BusType.SYSTEM))
SOCKET.unlink(missing_ok=True)
listener = socket.socket(socket.AF_UNIX)
listener.bind(str(SOCKET))
SOCKET.chmod(0o666)
listener.listen()
GLib.io_add_watch(listener.fileno(), GLib.IO_IN, lambda *_: reader.password(listener, None))
Gio.bus_own_name_on_connection(reader.bus, "net.reactivated.Fprint", Gio.BusNameOwnerFlags.NONE, lambda *_: reader.note("ready"), None)
GLib.MainLoop().run()
