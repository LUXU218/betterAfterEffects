"""One thing done to three layers is one Ctrl+Z (Windows): with real keys and a real mouse.

    python tools/windows/one_undo.py path/to/bae.exe out_folder project.aep

Three layers are selected. Alt+Shift+P gives each a keyframe; a click on the stopwatch of one turns on
those of all three; Layer ▸ Track Matte gives each a matte. After each the Edit menu says what would be
undone, one Ctrl+Z brings the project back to the letter, and Ctrl+Shift+Z does it again. Until 0.2.6 it
took a Ctrl+Z for each layer. What After Effects does: docs/reference/ae/interaction/undo-steps.md. See
bae_window.py: only for a computer nobody uses.
"""

import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bae_window import Bae, Results, until  # noqa: E402
from press_keys import FIND, press  # noqa: E402
from use_mouse import Mouse  # noqa: E402

NAMES = ("One", "Two", "Three")
SCENE = """
var c = app.project.items.addComp("KEYS", 400, 300, 1, 4, 25);
var names = ["Under", "Three", "Two", "One", "Over"];
for (var i = 0; i < names.length; i++) c.layers.addSolid([i / 5, 0.5, 0.2], names[i], 60, 60, 1, 4).property("Position").setValue([60 + 60 * i, 150]);
c.openInViewer(); c.time = 1.2; "made";
"""
SELECT = "; ".join(f'c.layer("{n}").selected = true' for n in NAMES)
# How many keyframes Position has, and whether there is a matte, of each of the three.
KEYFRAMES = FIND + f"""var o = []; {"; ".join(f'o.push(c.layer("{n}").property("Position").numKeys)' for n in NAMES)}; o.join(" ");"""
MATTES = FIND + f"""var o = []; {"; ".join(f'o.push(c.layer("{n}").trackMatteType != TrackMatteType.NO_TRACK_MATTE ? 1 : 0)' for n in NAMES)}; o.join(" ");"""


def main():
    exe, out = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    os.makedirs(out, exist_ok=True)
    settings = {"startup_repair.enable_home_screen": False, "previews.cache_frames_when_idle": False}
    bae, results = Bae(exe, out, settings), Results()
    until(bae.endpoint, 60, "endpoint")
    bae.prepared()
    bae.front()
    d = Mouse(bae, "")
    print("scene:", d.script(SCENE)[:200], flush=True)
    until(lambda: d.rects("“Two”"), 40, "layers in the Timeline")
    d.pace()

    def said(source):
        """What a script says of the three layers: `1 1 1`."""
        found = re.search(r'"result":\s*"([\d ]+)"', d.script(source))
        return found.group(1) if found else None

    def undo_says():
        """The line of the Edit menu that undoes, as it is read there."""
        d.hand.click(d.middle("^Edit$", (0, 20, 700, 50)))
        lines = until(lambda: [n[0] for w in d.menus() for n in d.inside(w) if re.match("(Undo|Can.t Undo|撤消|无法撤消)", n[0])], 8, None)
        bae.shot("the Edit menu")
        press("Esc")
        press("Esc")
        d.settle()
        return lines[0].split("\t")[0] if lines else "no such line"

    def once(what, do, ask, called):
        d.ready(SELECT, 1.2)
        # (The keys belong to the Timeline; a click on its tab changes nothing else.)
        d.hand.click(d.tab("timeline"))
        d.settle()
        before, had = d.project(), said(ask)
        results.add(had == "0 0 0", f"{what}: none of the three has it to begin with ({had})")
        do()
        done = until(lambda: said(ask) == "1 1 1", 20, None)
        bae.shot(what)
        results.add(bool(done), f"{what}: all three have it ({said(ask)})")
        if not done:
            return
        name = undo_says()
        results.add(called is None or name == f"Undo {called}", f"{what}: the Edit menu says “{name}”")
        press("Ctrl+Z")
        back = until(lambda: d.project() == before, 20, None)
        bae.shot(what + ", undone")
        results.add(bool(back), f"{what}: one Ctrl+Z and the project is what it was ({said(ask)})")
        press("Ctrl+Shift+Z")
        again = until(lambda: said(ask) == "1 1 1", 20, None)
        results.add(bool(again), f"{what}: done again by one Ctrl+Shift+Z ({said(ask)})")
        # For the next one, however many it takes.
        for _ in range(4):
            if d.project() == before:
                break
            press("Ctrl+Z")
            time.sleep(1.5)

    def stopwatch():
        name = "“Two”.*Position.*Time-Vary Stopwatch$"
        # (P hides Position where Alt+Shift+P has shown it.)
        if not d.rects(name):
            press("P")
        assert until(lambda: d.rects(name), 20, None), "no stopwatch of Position under Two"
        d.hand.click(d.middle(name))
        d.settle()

    once("Alt+Shift+P", lambda: press("Alt+Shift+P"), KEYFRAMES, "Toggle Keyframes")
    once("a click on one stopwatch", stopwatch, KEYFRAMES, "Enable Stop Watch(es)")
    once("Layer, Track Matte, Alpha Matte", lambda: d.menu("Layer", "Track Matte", "Alpha Matte"), MATTES, None)
    results.end(bae)


if __name__ == "__main__":
    main()
