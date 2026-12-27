"""Asks to go on without a window, as GNOME's Clocks does, and says what the answer was."""

from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
loop = GLib.MainLoop()
token = "asks"
sender = bus.get_unique_name()[1:].replace(".", "_")
answers = []


def answered(_bus, _sender, _path, _interface, _signal, body):
    answers.append(body.unpack())
    loop.quit()


bus.signal_subscribe(
    "org.freedesktop.portal.Desktop", "org.freedesktop.portal.Request", "Response",
    f"/org/freedesktop/portal/desktop/request/{sender}/{token}", None, Gio.DBusSignalFlags.NONE, answered,
)
bus.call_sync(
    "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.host.portal.Registry",
    "Register", GLib.Variant("(sa{sv})", ("org.example.Alarm", {})), None, Gio.DBusCallFlags.NONE, 20000, None,
)
options = {"handle_token": GLib.Variant("s", token), "reason": GLib.Variant("s", "An alarm is set")}
bus.call_sync(
    "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Background",
    "RequestBackground", GLib.Variant("(sa{sv})", ("", options)), None, Gio.DBusCallFlags.NONE, 20000, None,
)
GLib.timeout_add_seconds(20, loop.quit)
loop.run()
assert answers and answers[0][0] == 0 and answers[0][1]["background"], answers
