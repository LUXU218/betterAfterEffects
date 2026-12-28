"""The pointer of every tool over the picture, as Windows has it (#2740).

    python tools/windows/tool_pointers.py path/to/bae.exe out_folder project.aep [--scales 100,150,200]

BAE gives its tools' pointers to the system. This takes each tool in BAE's real window, puts the pointer on
the composition (the paint and matte tools: on a layer) and asks Windows which pointer it shows: one of the
system's, by name, or a picture of BAE's. The pictures are kept, on white, grey and black, with the point
that clicks in red; `sheet_*.png` has all of one scale. The screen is not kept. Then: whether the system's
arrow is back with the Selection tool, beside the picture, over a menu and while a comp is rendered. Changes
the scale of this computer's display, or the size of its pointer where the display cannot be scaled that far,
and puts it back: only for a computer nobody uses.
"""

import argparse
import ctypes as C
import os
import re
import sys
import time
import traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bae_window import Bae, Results, U, W, until  # noqa: E402
from change_scale import scale  # noqa: E402
from press_keys import VK, press, send  # noqa: E402
from use_mouse import PROJECT, VIEWER, Hand, Mouse  # noqa: E402

G = C.WinDLL("gdi32", use_last_error=True)
P = C.c_void_p
for f, takes, gives in (
    (U.LoadCursorW, [P, P], P), (U.CopyIcon, [P], P), (U.GetIconInfo, [P, P], W.BOOL), (U.DestroyIcon, [P], W.BOOL),
    (U.DrawIconEx, [P, C.c_int, C.c_int, P, C.c_int, C.c_int, W.UINT, P, W.UINT], W.BOOL),
    (G.CreateCompatibleDC, [P], P), (G.DeleteDC, [P], W.BOOL), (G.SelectObject, [P, P], P), (G.DeleteObject, [P], W.BOOL),
    (G.GetObjectW, [P, C.c_int, P], C.c_int), (G.CreateDIBSection, [P, P, W.UINT, P, P, W.DWORD], P),
):
    f.argtypes, f.restype = takes, gives


class Now(C.Structure):
    _fields_ = [("size", W.DWORD), ("flags", W.DWORD), ("cursor", P), ("at", W.POINT)]


class Icon(C.Structure):
    _fields_ = [("icon", W.BOOL), ("x", W.DWORD), ("y", W.DWORD), ("mask", P), ("color", P)]


class Bitmap(C.Structure):
    _fields_ = [("type", W.LONG), ("w", W.LONG), ("h", W.LONG), ("row", W.LONG), ("planes", W.WORD), ("bits", W.WORD), ("data", P)]


class Head(C.Structure):
    _fields_ = [("size", W.DWORD), ("w", W.LONG), ("h", W.LONG), ("planes", W.WORD), ("bits", W.WORD), ("rest", W.DWORD * 6)]


NAMED = dict(arrow=32512, text=32513, wait=32514, cross=32515, no=32648, hand=32649, busy=32650, all=32646,
             resize_h=32644, resize_v=32645, resize_nwse=32642, resize_nesw=32643, up=32516, help=32651)
SYSTEMS = {U.LoadCursorW(None, number): name for name, number in NAMED.items()}


def handle():
    now = Now(C.sizeof(Now))
    assert U.GetCursorInfo(C.byref(now)), C.get_last_error()
    return (now.cursor or 0) if now.flags & 1 else 0


class Pointer:
    """What Windows shows: `name` of a pointer of the system's, `own` for a picture of the program's."""

    def __init__(self, cursor):
        self.name = SYSTEMS.get(cursor, "own") if cursor else "hidden"
        self.size, self.hot, self.on = (0, 0), (0, 0), {}
        copy = cursor and U.CopyIcon(cursor)
        if not copy:
            return
        info, bitmap = Icon(), Bitmap()
        assert U.GetIconInfo(copy, C.byref(info)), C.get_last_error()
        G.GetObjectW(info.color or info.mask, C.sizeof(bitmap), C.byref(bitmap))
        self.size = bitmap.w, bitmap.h if info.color else bitmap.h // 2
        self.hot = info.x, info.y
        for ground in (255, 128, 0):
            self.on[ground] = self.drawn(copy, ground)
        for bits in (info.color, info.mask):
            if bits:
                G.DeleteObject(bits)
        U.DestroyIcon(copy)

    def drawn(self, icon, ground):
        """Windows draws it on a ground of one grey."""
        from PIL import Image

        w, h = self.size
        data, head = P(), Head(C.sizeof(Head), w, -h, 1, 32)
        bits = G.CreateDIBSection(None, C.byref(head), 0, C.byref(data), None, 0)
        C.memset(data, ground, w * h * 4)
        dc = G.CreateCompatibleDC(None)
        old = G.SelectObject(dc, bits)
        assert U.DrawIconEx(dc, 0, 0, icon, w, h, 0, None, 3), C.get_last_error()
        G.GdiFlush()
        seen = Image.frombuffer("RGB", (w, h), C.string_at(data, w * h * 4), "raw", "BGRX", 0, 1).copy()
        G.SelectObject(dc, old)
        G.DeleteDC(dc)
        G.DeleteObject(bits)
        return seen

    def pixels(self, ground=128):
        return self.on[ground].tobytes() if self.on else b""

    def covers(self, ground):
        """How many pixels differ from the ground by enough to be seen."""
        return sum(abs(green - ground) > 80 for green in self.on[ground].tobytes()[1::3]) if self.on else 0

    def picture(self, times):
        """On the three grounds beside one another, larger, the point that clicks in red."""
        from PIL import Image, ImageDraw

        w, h = self.size
        all_ = Image.new("RGB", (3 * w * times + 2 * times, h * times), (200, 60, 200))
        for i, ground in enumerate((255, 128, 0)):
            one = self.on[ground].resize((w * times, h * times), Image.NEAREST)
            x, y = self.hot[0] * times, self.hot[1] * times
            ImageDraw.Draw(one).rectangle((x, y, x + times - 1, y + times - 1), outline=(255, 0, 0))
            all_.paste(one, (i * (w + 1) * times, 0))
        return all_

    def __str__(self):
        return f"{self.name}, {self.size[0]} x {self.size[1]}, clicks at {self.hot[0]}, {self.hot[1]}"


# The layers lie apart, and most of the comp is empty.
SCENE = """
for (var i = app.project.numItems; i > 0; i--) { try { app.project.item(i).remove(); } catch (gone) {} }
var c = app.project.items.addComp("POINTERS", 400, 300, 1, 4, 25);
var big = c.layers.addSolid([0.8, 0.2, 0.6], "Large", 400, 300, 1, 4); big.enabled = false;
var blue = c.layers.addSolid([0, 0, 1], "Blue", 60, 60, 1, 4); blue.property("Transform").property("Position").setValue([100, 80]);
var room = c.layers.addSolid([0, 1, 0], "Room", 40, 40, 1, 4); room.threeDLayer = true; room.property("Transform").property("Position").setValue([360, 40, 0]);
c.layers.addCamera("Camera", [200, 150]);
for (var i = 1; i <= c.numLayers; i++) c.layer(i).selected = false;
c.openInViewer(); c.time = 1; "made";
"""
COMP = 'var c = app.project.activeItem; for (var i = 1; i <= app.project.numItems; i++) if (app.project.item(i).name == "POINTERS") c = app.project.item(i); '
NONE = COMP + 'c.openInViewer(); for (var i = 1; i <= c.numLayers; i++) c.layer(i).selected = false; "set";'
SELECT = COMP + 'c.openInViewer(); for (var i = 1; i <= c.numLayers; i++) c.layer(i).selected = c.layer(i).name == "%s"; "set";'
LAYER = COMP + 'c.layer("Large").openInViewer(); "set";'
SLOW = """
var s = app.project.items.addComp("SLOW", 1920, 1080, 1, 60, 25);
for (var i = 0; i < 6; i++) { var l = s.layers.addSolid([i / 6, 1 - i / 6, 0.5], "S" + i, 1500, 900, 1, 60);
  var b = l.property("Effects").addProperty("ADBE Gaussian Blur 2"); b.property(1).setValueAtTime(0, 40); b.property(1).setValueAtTime(59, 300); l.opacity.setValue(50); }
var q = app.project.renderQueue.items.add(s); q.outputModule(1).file = new File(%r); "queued";
"""
# An empty place of the comp, and one on the blue layer.
EMPTY, BLUE = (250, 200), (100, 80)
TOOLBAR = (0, 45, 700, 80)
CAMERA = [["Orbit Around Cursor Tool", "Orbit Around Scene Tool", "Orbit Around Camera POI Tool"],
          ["Pan Under Cursor Tool", "Pan Camera POI Tool"],
          ["Dolly Towards Cursor Tool", "Dolly to Cursor Tool", "Dolly to Camera POI Tool"]]
SHAPES = ["Rectangle Tool", "Rounded Rectangle Tool", "Ellipse Tool", "Polygon Tool", "Star Tool"]
PENS = ["Pen Tool", "Add Vertex Tool", "Delete Vertex Tool", "Convert Vertex Tool", "Mask Feather Tool"]
TYPES = ["Horizontal Type Tool", "Vertical Type Tool"]
ROTO = ["Object Matte Tool", "Quick Selection Tool", "Selection Brush Tool", "Refine Edge Tool"]
GROUPS = [*CAMERA, SHAPES, PENS, TYPES, ROTO]


class Tools(Mouse):
    def __init__(self, bae, out, results):
        super().__init__(bae, os.path.join(out, "none.png"))
        self.out, self.results, self.seen, self.label = out, results, {}, ""

    def check(self, good, text):
        self.results.add(bool(good), f"{self.label}: {text}")

    def choose(self, tool):
        """Takes a tool as a hand does: its button in the bar, for the others of a group the list behind it."""
        group = next((g for g in GROUPS if tool in g), [tool])
        button = self.middle("^(" + "|".join(map(re.escape, group)) + ")$", TOOLBAR)
        if not self.taken(tool):
            self.hand.click(button)
            self.settle(3)
        if not self.rects(f"^{re.escape(tool)}$", TOOLBAR):
            self.hand.click(button, "right")
            row = until(lambda: [r for r in self.rects(f"^{re.escape(tool)}$") if r[1] > button[1] + 12 * self.bae.scale()], 10, None)
            assert row, f"{tool} is not in the list of its group"
            self.hand.click(((row[0][0] + row[0][2]) / 2, (row[0][1] + row[0][3]) / 2))
            self.settle(3)
        assert until(lambda: self.taken(tool), 10, None), f"{tool} is not taken"

    def taken(self, tool):
        """Whether the bar says that this tool is the one in use."""
        a = self.panels.a
        found = a.ElementFromHandle(self.bae.window).FindAll(4, a.CreatePropertyCondition(30005, tool))
        for i in range(found.Length):
            # (Selected, or switched on: how a button of a group says it.)
            if found.GetElement(i).GetCurrentPropertyValue(30079) is True or found.GetElement(i).GetCurrentPropertyValue(30086) == 1:
                return True
        return False

    def there(self, at, wants=None, seconds=12):
        """The pointer at a place, once it stays as it is (and is as `wants` says, or time is up)."""
        self.hand.put(at[0] + 3, at[1] + 2)
        time.sleep(0.1)
        self.hand.put(*at)
        end, last, since = time.time() + seconds, handle(), time.time()
        while time.time() < end:
            time.sleep(0.05)
            now = handle()
            if now != last:
                last, since = now, time.time()
            quiet = time.time() - since > max(1.0, 3 * Hand.frame)
            if quiet and (wants is None or wants(Pointer(now))):
                break
        return Pointer(handle())

    def keep(self, name, pointer):
        """Writes the pointer down under a name, and its picture."""
        self.seen[name] = pointer
        print("POINTER", self.label, "|", name, "|", pointer, flush=True)
        if pointer.on:
            file = f"{self.label}_{len(self.seen):02}_{re.sub(r'[^A-Za-z0-9]+', '_', name)}.png".replace(" ", "_")
            pointer.picture(max(1, 192 // max(pointer.size))).save(os.path.join(self.out, file))
        return pointer

    def own(self, name, at):
        """A tool's own picture, which must be seen on light and on dark."""
        got = self.keep(name, self.there(at, lambda p: p.name == "own"))
        light, dark = got.covers(255), got.covers(0)
        inside = 0 <= got.hot[0] < got.size[0] and 0 <= got.hot[1] < got.size[1]
        self.check(got.name == "own" and light > 8 and dark > 8 and inside, f"{name}: {got}; {light} pixels seen on white, {dark} on black")
        return got

    def systems(self, name, at, which=("arrow",)):
        """One of the system's own."""
        got = self.keep(name, self.there(at, lambda p: p.name in which))
        self.check(got.name in which, f"{name}: {got} (should be the system's {' or '.join(which)})")
        return got

    def held(self, name, at, *keys):
        """Its own picture while keys are down."""
        self.there(at)
        for k in keys:
            send(VK[k], False)
        try:
            return self.own(name, at)
        finally:
            for k in keys:
                send(VK[k], True)
            # (Alt alone takes the keys to the menu bar.)
            press("Esc")

    def differ(self, a, b, what):
        if a in self.seen and b in self.seen:
            self.check(self.seen[a].pixels() != self.seen[b].pixels(), what)

    def part_of(self, name, do):
        """One of the walks; what goes wrong in it is a result, and the next one is done all the same."""
        try:
            do()
        except Exception as e:  # noqa: BLE001
            print(traceback.format_exc(), flush=True)
            self.check(False, f"{name}: {e!r}")
            print("the window names:", [(n, round(l), round(t)) for n, l, t, *_ in self.panels.read()][:160], flush=True)
            press("Esc")

    def picture_in_front(self):
        """The composition's panel, with nothing selected: a layer's own panel may lie over it."""
        self.script(NONE)
        left, top, right, bottom = self.rect("^Composition POINTERS$")
        self.hand.click(((left + right) / 2, (top + bottom) / 2))
        self.view = None
        self.settle()

    # -- the walks

    def composition(self):
        empty, blue = self.comp(*EMPTY), self.comp(*BLUE)
        self.choose("Selection Tool")
        self.systems("Selection Tool", empty)
        self.choose("Hand Tool")
        self.own("Hand Tool", empty)
        self.choose("Zoom Tool")
        self.own("Zoom Tool", empty)
        self.held("Zoom Tool, Alt", empty, "Alt")
        self.differ("Zoom Tool", "Zoom Tool, Alt", "Alt changes the plus into a minus")
        for tool in ("Rotation Tool", "Pan Behind (Anchor Point) Tool"):
            self.choose(tool)
            self.own(tool, empty)
        for tool in SHAPES:
            self.script(NONE)
            self.choose(tool)
            self.own(f"{tool}, makes a shape", empty)
        self.script(SELECT % "Blue")
        self.own("Star Tool, makes a mask", empty)
        self.differ("Star Tool, makes a shape", "Star Tool, makes a mask", "a small star where a shape is made, none where a mask is")
        self.script(NONE)
        for tool in PENS:
            self.choose(tool)
            self.own(tool, empty)
        for a, b in zip(PENS, PENS[1:]):
            self.differ(a, b, f"{a} and {b} differ")
        self.choose("Horizontal Type Tool")
        self.systems("Horizontal Type Tool", empty, ("text",))
        self.choose("Vertical Type Tool")
        self.own("Vertical Type Tool", empty)

    def cameras(self):
        empty = self.comp(*EMPTY)
        for tool in sum(CAMERA, []):
            self.choose(tool)
            self.own(tool, empty)
        self.differ("Orbit Around Cursor Tool", "Pan Under Cursor Tool", "Orbit and Pan differ")
        self.differ("Pan Under Cursor Tool", "Dolly Towards Cursor Tool", "Pan and Dolly differ")

    def closing(self):
        """The Pen on the first point of its path."""
        self.script(NONE)
        self.choose("Pen Tool")
        first = self.comp(180, 180)
        for at in (first, self.comp(300, 180), self.comp(300, 260)):
            self.hand.click(at)
            self.settle(3)
        self.own("Pen Tool, on the first point", first)
        self.differ("Pen Tool", "Pen Tool, on the first point", "a small circle where a click closes the path")
        self.choose("Selection Tool")
        press("Ctrl+Z Ctrl+Z Ctrl+Z")
        self.settle()

    def back(self):
        """The system's arrow, wherever it is not the tool's place."""
        empty = self.comp(*EMPTY)
        left, top, right, bottom = self.part(PROJECT)
        beside = (left + right) / 2, bottom - 60 * self.bae.scale()
        for tool in ("Pen Tool", "Hand Tool"):
            self.choose(tool)
            self.there(empty, lambda p: p.name == "own")
            self.systems(f"{tool}, over the Project panel", beside)
        self.choose("Pen Tool")
        self.there(empty, lambda p: p.name == "own")
        # A menu of BAE's own, then one of the system's.
        self.hand.click(empty, "right")
        self.settle(3)
        self.systems("Pen Tool, over the menu of the right button", (empty[0] + 40 * self.bae.scale(), empty[1] + 30 * self.bae.scale()))
        press("Esc")
        self.settle(3)
        self.own("Pen Tool, the menu closed again", empty)
        self.hand.click(self.middle("^Edit$", (0, 20, 700, 50)))
        opened = until(self.menus, 6, None)
        assert opened, "the Edit menu does not open"
        r = W.RECT()
        U.GetWindowRect(opened[0], C.byref(r))
        self.systems("Pen Tool, over a menu of the menu bar", ((r.left + r.right) / 2, (r.top + r.bottom) / 2))
        press("Esc Esc")
        self.settle(3)
        self.choose("Selection Tool")
        self.systems("Selection Tool, taken again", empty)

    def on_layer(self):
        """The tools that work on a layer in its own panel. Their rings are as large as the brush."""
        print("the layer's panel:", self.script(LAYER)[:120], flush=True)
        self.settle()
        middle = until(self.large, 20, None)
        assert middle, "the layer is not to be seen in its panel"
        self.choose("Selection Tool")
        self.systems("Selection Tool, on a layer", middle)
        self.choose("Brush Tool")
        self.own("Brush Tool", middle)
        self.held("Brush Tool, Alt", middle, "Alt")
        for tool in ("Clone Stamp Tool", "Eraser Tool"):
            self.choose(tool)
            self.own(tool, middle)
        self.choose("Brush Tool")
        # A ring of 200 pixels is still the system's; one of more than 256 is drawn in the window.
        for ring in (200, 300):
            self.hand.drag(middle, (middle[0] + ring / 2, middle[1]), keys=("Ctrl",))
            self.settle(3)
            got = self.own(f"Brush Tool, {ring} pixels", middle)
            if ring < 256:
                self.check(abs(max(got.size) - ring) < 12, f"the ring of {ring} pixels is one of {max(got.size)}")
            else:
                self.check(max(got.size) < 100, f"in a ring of {ring} pixels a small pointer of {max(got.size)}")
                self.check(self.ring(middle, ring / 2), f"the ring of {ring} pixels is in the window")
        self.hand.drag(middle, (middle[0] + 25, middle[1]), keys=("Ctrl",))
        self.settle(3)
        for tool in ROTO:
            self.choose(tool)
            got = self.keep(tool, self.there(middle))
            # (Without a first stroke, some of these have nothing to do yet, and say so.)
            self.check(got.name in ("own", "no"), f"{tool}: {got}")
        self.choose("Object Matte Tool")
        for ring in (200, 300):
            self.hand.drag(middle, (middle[0] + ring / 2, middle[1]), keys=("Ctrl",))
            self.settle(3)
            self.own(f"Object Matte Tool, {ring} pixels", middle)
            if ring > 256:
                self.check(self.ring(middle, ring / 2), f"the ring of {ring} pixels is in the window")
        self.hand.drag(middle, (middle[0] + 25, middle[1]), keys=("Ctrl",))
        self.choose("Selection Tool")
        self.picture_in_front()

    def large(self):
        """The middle of the large layer's picture: nothing else has its colour."""
        from PIL import ImageGrab

        left, top, right, bottom = (int(v) for v in self.part(VIEWER))
        seen = ImageGrab.grab((left, top, right, bottom)).convert("RGB")
        w, raw = seen.size[0], seen.tobytes()
        places = [i for i in range(len(raw) // 3) if abs(raw[3 * i] - 204) < 6 and abs(raw[3 * i + 1] - 51) < 6 and abs(raw[3 * i + 2] - 153) < 6]
        if len(places) < 10000:
            return None
        xs, ys = [i % w for i in places], [i // w for i in places]
        return left + (min(xs) + max(xs)) / 2, top + (min(ys) + max(ys)) / 2

    def ring(self, middle, radius):
        """Whether the window has a light circle around a place."""
        import math

        from PIL import ImageGrab

        def there():
            half = int(radius + 12)
            box = tuple(int(v) for v in (middle[0] - half, middle[1] - half, middle[0] + half, middle[1] + half))
            seen, found = ImageGrab.grab(box).convert("L"), 0
            for step in range(72):
                a = step * math.pi / 36
                ray = [seen.getpixel((int(half + (radius + r) * math.cos(a)), int(half + (radius + r) * math.sin(a)))) for r in range(-5, 6)]
                found += max(ray) - min(ray) > 40
            return found > 54

        return until(there, 10, None)

    def rendering(self):
        """A comp that takes a while in the render queue, the Pen in the hand."""
        self.choose("Pen Tool")
        empty = self.comp(*EMPTY)
        self.there(empty, lambda p: p.name == "own")
        print("render queue:", self.script(SLOW % os.path.join(self.out, "slow.avi").replace("\\", "/"))[:200], flush=True)
        self.script(NONE)
        self.menu("Window", "Render Queue")
        self.hand.click(self.middle("^Render$"))
        time.sleep(4)
        left, top, right, bottom = self.part(PROJECT)
        self.keep("Pen Tool, on the picture while a comp is rendered", self.there(empty))
        self.systems("Pen Tool, over the Project panel while a comp is rendered", ((left + right) / 2, bottom - 60 * self.bae.scale()))
        going = os.path.exists(os.path.join(self.out, "slow.avi")) or any("Stop" == n[0] for n in self.panels.read())
        self.check(going, "a comp was being rendered meanwhile")

    def sheet(self):
        """All pictures of this scale on one."""
        from PIL import Image, ImageDraw

        rows = [(name, p, p.picture(max(1, 96 // max(p.size)))) for name, p in self.seen.items() if p.on]
        wide = max(p.width for *_, p in rows) + 20
        high = [max(p.height, 14) + 24 for *_, p in rows]
        columns = 3
        tall = [sum(high[i::columns]) for i in range(columns)]
        all_ = Image.new("RGB", (columns * wide, max(tall)), (90, 90, 90))
        at = [0] * columns
        for i, (name, p, picture) in enumerate(rows):
            x = i % columns
            ImageDraw.Draw(all_).text((x * wide + 4, at[x] + 4), f"{name}: {p.name} {p.size[0]}x{p.size[1]} @{p.hot[0]},{p.hot[1]}", fill=(255, 255, 255))
            all_.paste(picture, (x * wide + 4, at[x] + 18))
            at[x] += high[i]
        all_.save(os.path.join(self.out, f"sheet_{self.label}.png".replace(" ", "_")))


def pointer_size(side=None):
    """The size of the pointer in Windows' settings: 32 for the usual one."""
    import winreg

    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, r"Control Panel\Cursors") as key:
        if side is None:
            try:
                return winreg.QueryValueEx(key, "CursorBaseSize")[0]
            except FileNotFoundError:
                return 32
        winreg.SetValueEx(key, "CursorBaseSize", 0, winreg.REG_DWORD, side)


def main():
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    p = argparse.ArgumentParser()
    p.add_argument("exe")
    p.add_argument("out")
    p.add_argument("project")
    p.add_argument("--scales", default="100,150,200")
    a = p.parse_args()
    out, results = os.path.abspath(a.out), Results()
    os.makedirs(out, exist_ok=True)
    before, usual = scale(), pointer_size()
    # (The panels are where they are looked for on a screen of this size.)
    print("screen", U.GetSystemMetrics(0), U.GetSystemMetrics(1), "scale", before, "pointer", usual, flush=True)
    bae = Bae(os.path.abspath(a.exe), out, {"previews.cache_frames_when_idle": False})
    # (Of the screen nothing is kept.)
    bae.shot = lambda name: None
    try:
        until(bae.endpoint, 60, "endpoint")
        bae.prepared()
        bae.front()
        d = Tools(bae, out, results)
        print("comps:", d.open(os.path.abspath(a.project)))
        scales = [int(s) for s in a.scales.split(",")]
        for i, per_cent in enumerate(scales):
            d.label = f"{per_cent} %"
            def at():
                return U.GetDpiForWindow(W.HWND(bae.window)) * 100 // 96

            try:
                scale(per_cent)
                followed = until(lambda: at() == per_cent, 20, None)
            except AssertionError as e:
                print(e, flush=True)
                followed = None
            if not followed:
                # The same pictures, by the other way there is to them.
                print(f"{per_cent} % is not possible on this display ({at()} %): a pointer of that size instead", flush=True)
                scale(100)
                pointer_size(32 * per_cent // 100)
                d.label = f"100 %, pointer {per_cent} %"
                until(lambda: at() == 100, 20, "window at 100 %")
                # (BAE reads the size when its window comes to the front.)
                U.ShowWindow(W.HWND(bae.window), 6)
                time.sleep(2)
            time.sleep(6)
            bae.front()
            d.seen, d.view = {}, None
            print("scene:", d.script(SCENE)[:200], flush=True)
            d.picture_in_front()
            d.pace()
            walks = [d.composition, d.cameras, d.closing, d.back, d.on_layer] + [d.rendering] * (i == len(scales) - 1)
            for walk in walks:
                began = time.time()
                d.part_of(walk.__name__, walk)
                print(f"-- {walk.__name__}: {time.time() - began:.0f} s", flush=True)
            d.sheet()
    finally:
        pointer_size(usual)
        scale(before)
    results.end(bae)


if __name__ == "__main__":
    main()
