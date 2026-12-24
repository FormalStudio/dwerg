#!/usr/bin/env python3
"""Puts GNOME's screens the way the owner has them: each at its native size and highest rate, the 1440p one
first at scale 1, the LG DualUp to its right at 1.25. Runs inside the session, and lasts as long as it."""
import os
from gi.repository import Gio, GLib

WANT = os.environ.get("VRR_MODE", "")
HDMI = float(os.environ.get("HDMI_SCALE") or 1)
SCALE = {"HDMI-A-1": HDMI, "HDMI-1": HDMI, "DP-2": 1.25}

bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def call(method, args=None):
    return bus.call_sync("org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig",
                         "org.gnome.Mutter.DisplayConfig", method, args, None, 0, 10000, None).unpack()


serial, monitors, _, _ = call("GetCurrentState")
layout, x = [], 0
for (connector, *_), modes, _ in sorted(monitors, key=lambda m: not m[0][0].startswith("HDMI")):
    if connector not in SCALE:
        continue
    native = max((m for m in modes if m[6].get("is-preferred")), key=lambda m: m[1] * m[2])
    best = max((m for m in modes if m[1:3] == native[1:3] and m[6].get("refresh-rate-mode", "") == (WANT if any(x[6].get("refresh-rate-mode") == WANT for x in modes) else "")), key=lambda m: m[3])
    scale = min(best[5], key=lambda s: abs(s - SCALE[connector]))
    layout.append((x, 0, scale, 0, not layout, [(connector, best[0], {})]))
    x += round(best[1] / scale)
    print(connector, best[0], "scale", scale)
if layout:
    call("ApplyMonitorsConfig", GLib.Variant("(uua(iiduba(ssa{sv}))a{sv})", (serial, 1, layout, {})))
