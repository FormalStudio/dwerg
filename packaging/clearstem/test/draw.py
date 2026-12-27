"""Draws the same words with cairo, and with each of GTK's renderers, into the folder that it is given."""
import os
import subprocess
import sys

WORDS = "The quick brown fox jumps over the lazy dog 0123456789"
SIZES = (9, 11, 15, 24)
RENDERERS = {"gl": "GskGLRenderer", "vulkan": "GskVulkanRenderer", "cairo": "GskCairoRenderer"}


def with_cairo(folder):
    import cairo
    surface = cairo.ImageSurface(cairo.Format.ARGB32, 700, 260)
    context = cairo.Context(surface)
    options = cairo.FontOptions()
    options.set_antialias(cairo.Antialias.GRAY)
    options.set_hint_style(cairo.HintStyle.NONE)
    context.set_font_options(options)
    context.select_font_face("Adwaita Sans")
    for half, (paper, ink) in enumerate(((1, 0), (0, 1))):
        context.set_source_rgb(paper, paper, paper)
        context.rectangle(0, 130 * half, 700, 130)
        context.fill()
        context.set_source_rgb(ink, ink, ink)
        for row, size in enumerate(SIZES):
            context.set_font_size(size)
            context.move_to(10, 130 * half + 25 + row * 28)
            context.show_text(WORDS)
    surface.write_to_png(f"{folder}/cairo.png")


def with_gtk(folder, renderer):
    import gi
    gi.require_version("Gtk", "4.0")
    from gi.repository import GLib, Gtk
    Gtk.init()
    settings = Gtk.Settings.get_default()
    settings.props.gtk_font_rendering = Gtk.FontRendering.MANUAL
    settings.props.gtk_xft_antialias, settings.props.gtk_xft_hinting = 1, 0
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
    for paper, ink in (("white", "black"), ("black", "white")):
        for size in SIZES:
            label = Gtk.Label(xalign=0)
            label.set_markup(f"<span font='Adwaita Sans {size}px' foreground='{ink}' background='{paper}'>{WORDS}</span>")
            box.append(label)
    window = Gtk.Window(child=box, decorated=False)
    window.present()
    context = GLib.MainContext.default()
    while not box.get_width():
        context.iteration(True)
    paintable, snapshot = Gtk.WidgetPaintable(widget=box), Gtk.Snapshot()
    paintable.snapshot(snapshot, box.get_width(), box.get_height())
    drawn_by = window.get_renderer()
    assert drawn_by.__gtype__.name == RENDERERS[renderer], f"{renderer} is not there, but {drawn_by.__gtype__.name}"
    drawn_by.render_texture(snapshot.to_node(), None).save_to_png(f"{folder}/gtk-{renderer}.png")


if len(sys.argv) == 3:
    with_gtk(*sys.argv[1:])
else:
    with_cairo(sys.argv[1])
    for renderer in RENDERERS:
        # A process of its own for each, since GTK chooses only once.
        subprocess.run([sys.executable, __file__, sys.argv[1], renderer], check=True,
                       env=os.environ | {"GSK_RENDERER": renderer, "GDK_BACKEND": "x11", "LIBGL_ALWAYS_SOFTWARE": "1"})
