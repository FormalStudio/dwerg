"""A window with a text field, in the version of GTK that is asked for. With a second word it is a field for that, `text` or
`password`, which says what is in it and what is being composed."""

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


def say(what, now):
    print(what, now, flush=True)


if sys.argv[2:] == ["password"]:
    text = Gtk.Entry(visibility=False, input_purpose=Gtk.InputPurpose.PASSWORD, valign=Gtk.Align.START)
    text.connect("changed", lambda _: say("text", text.get_text()))
    # What composes in GTK 4 is a part of the entry.
    composes = text if sys.argv[1] == "3.0" else text.get_delegate()
else:
    composes = text = Gtk.TextView(left_margin=20, top_margin=20)
    text.get_buffer().connect("changed", lambda buffer: say("text", buffer.get_property("text")))
if sys.argv[2:]:
    composes.connect("preedit-changed", lambda _, now: say("composes", now))
add(text)
if sys.argv[1] == "3.0":
    window.show_all()
else:
    window.present()
loop.run()
