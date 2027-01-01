#!/usr/bin/python3
"""What an assistive program sees of the desktop, and does.

  a11y.py tree [app]          every element: depth, role, name, place and states
  a11y.py find NAME [role]    the first one that is shown, as JSON
  a11y.py press NAME [role]   does its first action"""
import json
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib  # noqa: E402

STATES = ("SHOWING", "FOCUSED", "SELECTED", "ENABLED", "CHECKED")


def walk(node, depth=0):
    yield depth, node
    if depth < 40:
        for n in range(min(node.get_child_count(), 400)):
            try:
                child = node.get_child_at_index(n)
            except GLib.Error:
                continue
            if child:
                yield from walk(child, depth + 1)


def told(node):
    states = node.get_state_set()
    try:
        box = node.get_extents(Atspi.CoordType.SCREEN)
        place = [box.x, box.y, box.width, box.height]
    except GLib.Error:
        place = None
    return {"role": node.get_role_name(), "name": node.get_name(), "at": place,
            "states": [one for one in STATES if states.contains(getattr(Atspi.StateType, one))]}


def every(app=None):
    desktop = Atspi.get_desktop(0)
    for n in range(desktop.get_child_count()):
        try:
            one = desktop.get_child_at_index(n)
            if one and (not app or app.lower() in (one.get_name() or "").lower()):
                for depth, node in walk(one):
                    try:
                        yield depth, node, told(node)
                    except GLib.Error:
                        continue
        except GLib.Error:
            continue


def main():
    Atspi.init()
    Atspi.set_timeout(3000, 3000)
    verb, *rest = sys.argv[1:]
    if verb == "tree":
        for depth, _, one in every(*rest):
            print("  " * depth, one["role"], repr(one["name"]), one["at"], *one["states"])
        return
    name, role = rest[0], rest[1] if len(rest) > 1 else None
    for _, node, one in every():
        if one["name"] == name and "SHOWING" in one["states"] and role in (None, one["role"]):
            if verb == "press":
                one["done"] = node.get_action_iface().do_action(0)
            print(json.dumps(one))
            return
    sys.exit(f"nothing shown is called {name!r}")


main()
