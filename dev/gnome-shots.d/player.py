"""A made-up MPRIS player: `player.py <name on the bus> <state as JSON>`. org.example.Mock.Set changes its state.

With "cider" as its name it also answers on the port of Cider's own API, so likes, shuffle and repeat show, and it
refuses every request there while its state has "locked". With "sound" it plays that file through PipeWire while it is
playing, under its own name."""
import json
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

PATH = "/org/mpris/MediaPlayer2"
ROOT = "org.mpris.MediaPlayer2"
PLAYER = ROOT + ".Player"

name = sys.argv[1]
state = {"status": "Playing", "position": 0, "artist": "", "album": "", "art": "", "length": 0, "track": 1,
         "liked": True, "shuffle": True, "repeat": 2, "locked": False, "seek": True, "next": True, "previous": True,
         **json.loads(sys.argv[2])}


class Player(dbus.service.Object):
    sound = None

    def props(self, iface):
        if iface == ROOT:
            return dbus.Dictionary({"Identity": state["identity"], "DesktopEntry": state["desktop"],
                                    "CanRaise": False}, signature="sv")
        metadata = {"mpris:trackid": dbus.ObjectPath(f"/track/{state['track']}"), "xesam:title": state["title"]}
        if state["artist"]:
            metadata["xesam:artist"] = dbus.Array([state["artist"]], signature="s")
        if state["album"]:
            metadata["xesam:album"] = state["album"]
        if state["art"]:
            metadata["mpris:artUrl"] = state["art"]
        if state["length"]:
            metadata["mpris:length"] = dbus.Int64(state["length"] * 1000000)
        return dbus.Dictionary({
            "PlaybackStatus": state["status"], "Metadata": dbus.Dictionary(metadata, signature="sv"),
            "Position": dbus.Int64(state["position"] * 1000000), "CanControl": True, "CanPlay": True,
            "CanPause": True, "CanSeek": state["seek"], "CanGoNext": state["next"],
            "CanGoPrevious": state["previous"]}, signature="sv")

    def changed(self):
        playing = state["status"] == "Playing" and "sound" in state
        if playing and not self.sound:
            self.sound = subprocess.Popen(
                ["pw-cat", "-p", "-P", json.dumps({"node.name": name, "application.name": name}), state["sound"]],
                stderr=subprocess.DEVNULL)
        elif not playing and self.sound:
            self.sound.terminate()
            self.sound = None

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, iface, prop):
        return self.props(iface)[prop]

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, iface):
        return self.props(iface)

    @dbus.service.signal(dbus.PROPERTIES_IFACE, signature="sa{sv}as")
    def PropertiesChanged(self, iface, changed, invalidated):
        pass

    @dbus.service.signal(PLAYER, signature="x")
    def Seeked(self, position):
        pass

    @dbus.service.method(PLAYER, in_signature="ox")
    def SetPosition(self, _track, position):
        state["position"] = int(position) // 1000000
        self.Seeked(position)

    @dbus.service.method(PLAYER)
    def PlayPause(self):
        self.Set(json.dumps({"status": "Paused" if state["status"] == "Playing" else "Playing"}))

    @dbus.service.method("org.example.Mock", in_signature="s")
    def Set(self, change):
        state.update(json.loads(change))
        self.changed()
        props = self.props(PLAYER)
        del props["Position"]
        self.PropertiesChanged(PLAYER, props, [])


class Cider(BaseHTTPRequestHandler):
    def answer(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        path = self.path.rsplit("/", 1)[-1]
        if path == "toggle-shuffle":
            state["shuffle"] = not state["shuffle"]
        elif path == "toggle-repeat":
            state["repeat"] = (state["repeat"] + 1) % 3
        elif path == "set-rating":
            state["liked"] = not state["liked"]
        body = json.dumps({"info": {
            "name": state["title"], "inFavorites": state["liked"], "shuffleMode": int(state["shuffle"]),
            "repeatMode": state["repeat"]}}).encode()
        self.send_response(403 if state["locked"] else 200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = answer

    def log_message(self, *_args):
        pass


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
if name == "cider":
    threading.Thread(target=HTTPServer(("127.0.0.1", 10767), Cider).serve_forever, daemon=True).start()
bus = dbus.SessionBus()
player = Player(bus, PATH)
bus_name = dbus.service.BusName(f"{ROOT}.{name}", bus)
player.changed()
GLib.MainLoop().run()
