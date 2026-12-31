"""What a screen reader finds in the apps on this display.

names                every name, its role and its place
find <name>          where it is, waiting up to 12 s: "x y width height", from the window's corner
find-last <name>     the same, of several the one in front
there <name>         ends well if it's there now
"""
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402


def everything(node, depth=0):
    if node is None or depth > 60:
        return
    yield node, depth
    for i in range(node.get_child_count()):
        try:
            yield from everything(node.get_child_at_index(i), depth + 1)
        except Exception:
            continue


def found():
    desk = Atspi.get_desktop(0)
    for i in range(desk.get_child_count()):
        app = desk.get_child_at_index(i)
        if app is None:
            continue
        for node, depth in everything(app):
            try:
                node.clear_cache_single()
                name = node.get_name() or ""
                yield node, depth, name, node.get_role_name()
            except Exception:
                continue


def where(node):
    box = node.get_component_iface()
    if box is None:
        return None
    at = box.get_extents(Atspi.CoordType.SCREEN)
    return (at.x, at.y, at.width, at.height)


def find(name, last=False):
    pressable = ("button", "radio button", "toggle button", "link", "entry", "text", "password text", "menu item",
                 "check box", "list item", "tree item", "tab", "page tab", "option")
    exact, starts, ends = [], [], []
    for node, _, said, role in found():
        if said == name:
            exact.append((role not in pressable, node))
        elif said.startswith(name):
            starts.append((role not in pressable, node))
        elif said.lower().endswith(", " + name.lower()):  # a tile: "alice's window, watch"
            ends.append((role not in pressable, node))
    for some in (exact, starts, ends):
        if last:  # what lies in front comes last: a popup's button, not the page's behind it
            some.reverse()
        some.sort(key=lambda x: x[0])
        for _, node in some:
            at = where(node)
            if at and at[2] > 0 and at[3] > 0:
                return node, at
    return None, None


what, name = sys.argv[1], " ".join(sys.argv[2:])
if what == "names":
    for node, depth, said, role in found():
        if said or role in ("entry", "text"):
            print(f"{'  ' * depth}{role}: {said!r} {where(node)}")
elif what in ("find", "find-last"):
    until = time.time() + 12
    while time.time() < until:
        node, at = find(name, what == "find-last")
        if node:
            print(*at)
            sys.exit(0)
        time.sleep(0.3)
    sys.exit(f"nothing is called {name!r}")
elif what == "there":
    sys.exit(0 if find(name)[0] else 1)
