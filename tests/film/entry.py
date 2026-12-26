"""A line of text with the caret of a real app for the emoji picker."""

import sys
import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk


def write(app):
    Gtk.Settings.get_default().set_property("gtk-application-prefer-dark-theme", sys.argv[1] == "dark")
    window = Gtk.ApplicationWindow(application=app, decorated=False, default_width=590, default_height=70)
    entry = Gtk.Entry(text="Yes ", margin_start=16, margin_end=16, margin_top=16, margin_bottom=16)
    window.set_child(entry)
    window.present()
    entry.grab_focus()
    entry.set_position(-1)


app = Gtk.Application()
app.connect("activate", write)
app.run([])
