"""A small libadwaita window. On its `dump` action it writes what it draws, as GTK's own render nodes, and where its
parts are, to /out/<name>.node and /out/<name>.json."""
import json
import os
import re
import sys

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gio, GLib, Gtk  # noqa: E402

app_id, title = sys.argv[1:3]
SCHEME = Adw.ColorScheme.FORCE_DARK if os.environ["SHOTS_SCHEME"] == "dark" else Adw.ColorScheme.FORCE_LIGHT


def css(widget):
    classes = "".join(f".{c}" for c in widget.get_css_classes())
    return f"{widget.get_css_name()}{classes}"


def nodes(widget):
    snapshot = Gtk.Snapshot()
    width, height = widget.get_width(), widget.get_height()
    Gtk.WidgetPaintable(widget=widget).snapshot(snapshot, width, height)
    node = snapshot.to_node()
    return node.serialize().get_data().decode() if node else ""


def number(block, name, default=0):
    found = re.search(rf"\b{name}: (-?[\d.]+);", block)
    return float(found[1]) if found else default


def drawn(text):
    """The window's own look and the fills of its buttons. A property GTK leaves out has its default."""
    text = re.sub(r"[ ]+", " ", text)
    look = {"shadow": [{"x": number(b, "dx"), "y": number(b, "dy"), "blur": number(b, "blur"), "spread": number(b, "spread"),
                        "color": re.search(r"color: ([^;]+);", b)[1]} for b in re.findall(r"outset-shadow \{(.*?)\}", text, re.S)]}
    fill = re.search(r"rounded-clip \{\s*clip: 0 0 [\d.]+ [\d.]+ / ([\d. /]+);.*?color: ([^;]+);", text, re.S)
    square = re.search(r"color \{\s*bounds: 0 0 [\d.]+ [\d.]+;\s*color: ([^;]+);", text)
    look["radius"], look["background"] = (fill[1], fill[2]) if fill else ("0", square and square[1])
    border = re.search(r"border \{(.*?)\}", text, re.S)
    if border:
        width = re.search(r"widths: ([^;]+);", border[1])
        look["border"] = {"color": re.search(r"colors: ([^;]+);", border[1])[1], "width": width[1] if width else "1"}
    # Around the whole header bar, which starts at -1. The icons in it have an opacity of their own.
    dimmed = re.search(r"opacity \{\s*(?:opacity: ([\d.]+);\s*)?child: transform \{\s*transform: translate\(-1, 0\)", text)
    if dimmed:
        look["headerOpacity"] = float(dimmed[1] or 0.5)
    fills = re.findall(r"clip: -4 -4 24 24 / 12;\s*child: color \{.*?color: ([^;]+);", text, re.S)
    return look, fills


def parts(window, look, fills):
    rows = []

    def walk(widget, level):
        if not widget.get_mapped():
            return
        ok, box = widget.compute_bounds(window)
        if ok:
            row = {"level": level, "id": css(widget), "x": round(box.get_x(), 2), "y": round(box.get_y(), 2),
                   "w": round(box.get_width(), 2), "h": round(box.get_height(), 2)}
            if isinstance(widget, Gtk.Label):
                row["text"] = widget.get_text()
                row["font"] = widget.get_pango_context().get_font_description().to_string()
                row["color"] = widget.get_color().to_string()
                ink, logical = widget.get_layout().get_pixel_extents()
                row["textWidth"] = logical.width
            if widget is window:
                row.update(look)
            if isinstance(widget, Gtk.Image) and fills:
                row.update(radius="12", background=fills.pop(0))
            rows.append(row)
        child = widget.get_first_child()
        while child:
            walk(child, level + 1)
            child = child.get_next_sibling()

    walk(window, 0)
    return rows


def activate(app):
    Adw.StyleManager.get_default().set_color_scheme(SCHEME)
    window = Adw.ApplicationWindow(application=app, title=title, default_width=460, default_height=300)
    view = Adw.ToolbarView()
    view.add_top_bar(Adw.HeaderBar())
    view.set_content(Gtk.Label(label="Content"))
    window.set_content(view)
    window.present()

    def dump(_action, name):
        text = nodes(window)
        with open(f"/out/{name.get_string()}.node", "w") as f:
            f.write(text)
        path = f"/out/{name.get_string()}.json"
        with open(f"{path}.part", "w") as f:
            json.dump(parts(window, *drawn(text)), f)
        os.rename(f"{path}.part", path)

    action = Gio.SimpleAction(name="dump", parameter_type=GLib.VariantType("s"))
    action.connect("activate", dump)
    app.add_action(action)


app = Adw.Application(application_id=app_id)
app.connect("activate", activate)
app.run([])
