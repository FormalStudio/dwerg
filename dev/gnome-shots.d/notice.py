"""Sends a notification as an app does: notice.py <json of what is in it>. It leaves the bus `stays` seconds later."""
import json
import sys
import time

import dbus

said = json.loads(sys.argv[1])
bus = dbus.SessionBus()
server = dbus.Interface(bus.get_object("org.freedesktop.Notifications", "/org/freedesktop/Notifications"),
                        "org.freedesktop.Notifications")
hints = {"urgency": dbus.Byte(said.get("urgency", 1))}
for name in ("desktop-entry", "image-path", "category"):
    if name in said:
        hints[name] = said[name]
for name in ("transient", "resident"):
    if name in said:
        hints[name] = dbus.Boolean(said[name])
actions = [word for label in said.get("actions", []) for word in (label.lower(), label)]
server.Notify(said.get("name", ""), 0, said.get("icon", ""), said["title"], said.get("body", ""),
              dbus.Array(actions, signature="s"), dbus.Dictionary(hints, signature="sv"), -1)
time.sleep(said.get("stays", 600))
