"""A window with a text field, in the version of GTK that is asked for."""

import sys

import gi

gi.require_version("Gtk", sys.argv[1])
from gi.repository import GLib, Gtk

GLib.set_prgname("gtk" + sys.argv[1][0])
loop = GLib.MainLoop()
if sys.argv[1] == "3.0":
    Gtk.init()
    window = Gtk.Window()
    window.connect("destroy", lambda *_: loop.quit())
    add = window.add
else:
    Gtk.init()
    window = Gtk.Window()
    window.connect("close-request", lambda *_: loop.quit())
    add = window.set_child
window.set_title("ready")
window.set_default_size(600, 300)
text = Gtk.TextView(left_margin=20, top_margin=20)
add(text)
if sys.argv[1] == "3.0":
    window.show_all()
else:
    window.present()
loop.run()
