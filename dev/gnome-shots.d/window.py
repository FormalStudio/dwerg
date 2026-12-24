"""A plain window with a header bar, standing in for an app."""
import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, Gtk  # noqa: E402

app_id, title = sys.argv[1:3]
size = (int(sys.argv[3]), int(sys.argv[4])) if len(sys.argv) > 4 else (900, 600)


def activate(app):
    win = Gtk.ApplicationWindow(application=app, title=title, default_width=size[0], default_height=size[1])
    win.set_titlebar(Gtk.HeaderBar())
    win.set_child(Gtk.Label(label=title, css_classes=["title-1"]))
    win.present()


app = Gtk.Application(application_id=app_id, flags=Gio.ApplicationFlags.NON_UNIQUE)
app.connect("activate", activate)
app.run([])
