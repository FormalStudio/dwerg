"""A window of libadwaita's that has in its title how it looks."""

import gi

gi.require_version("Adw", "1")
gi.require_version("Gtk", "4.0")
from gi.repository import Adw, Gtk

app = Adw.Application(application_id="dwerg.look")


def activate(_):
    window = Adw.ApplicationWindow(application=app, default_width=600, default_height=300)
    window.set_content(Adw.ToolbarView())
    look = Adw.StyleManager.get_default()

    def tell(*_):
        said = ["dark" if look.get_dark() else "light", look.get_accent_color().value_nick]
        said += ["contrast"] if look.get_high_contrast() else []
        window.set_title("look: " + " ".join(said))

    for name in ("dark", "accent-color", "high-contrast"):
        look.connect("notify::" + name, tell)
    tell()
    window.present()


app.connect("activate", activate)
app.run()
