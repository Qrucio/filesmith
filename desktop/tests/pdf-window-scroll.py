#!/usr/bin/env python3
"""Sample real FileSmith frames on Linux. Requires Xvfb, xauth, xdotool and Pillow.

Run with the path to a release binary. Tests use a private display and session.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from PIL import Image, ImageChops, ImageGrab


# Keep the original 840px reader viewport below the persistent tab strip.
TAB_HEIGHT = 40
WINDOW_HEIGHT = 840 + TAB_HEIGHT
TOOLBAR_Y = str(TAB_HEIGHT + 22)


def make_pdf(path, annotated):
    # Unbroken colored rails should only disappear in the narrow inter-page gap.
    # The dashed column supplies a separate positive check for actual movement.
    count = 32
    kids = b" ".join(b"%d 0 R" % (4 + i * 2) for i in range(count))
    content = b"0.1 0.7 0.3 rg 180 0 45 792 re f 0.05 0.2 0.9 rg 395 0 45 792 re f\n"
    content += b" ".join(b"0.3 g 60 %d 80 6 re f" % y for y in range(10, 790, 24))
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count %d /Kids [%s] >>" % (count, kids),
        b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream",
    ]
    for i in range(count):
        ann = b"/Annots [%d 0 R]" % (5 + i * 2) if annotated else b""
        objects.append(b"<< /Type /Page /Parent 2 0 R /Resources << >> "
                       b"/MediaBox [0 0 612 792] /Contents 3 0 R " + ann + b" >>")
        objects.append(b"<< /Type /Annot /Subtype /Ink /Rect [5 2 591 790] "
                       b"/InkList [[306 16 306 776] [16 16 16 776 40 776 40 16] "
                       b"[560 16 560 776 580 776 580 16]] /C [1 0 0] /BS << /W 20 >> /F 4 >>")
    data = bytearray(b"%PDF-1.7\n")
    offsets = []
    for i, obj in enumerate(objects, 1):
        offsets.append(len(data))
        data += b"%d 0 obj\n" % i + obj + b"\nendobj\n"
    start = len(data)
    data += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    data += b"".join(b"%010d 00000 n \n" % off for off in offsets)
    data += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, start)
    path.write_bytes(data)


def exercise(app, zoom, scale, annotated):
    def grab():
        if app.poll() is not None:
            raise RuntimeError("FileSmith exited during scroll test")
        bounds = (0, round(TAB_HEIGHT * scale), round(1340 * scale), round(WINDOW_HEIGHT * scale))
        return ImageGrab.grab(bbox=bounds, xdisplay=os.environ["DISPLAY"]).resize(
            (1340, 840), Image.Resampling.NEAREST)

    def toolbar(im):
        # Exclude the changing page number and navigation state.
        return im.crop((400, 0, 1340, 44))

    def rails(im):
        def coverage(x, channel):
            strip = im.crop((x, 55, x + 1, 835)).tobytes()
            return sum(a > 130 and b < 110 and c < 110 for a, b, c in zip(
                strip[channel::3], strip[(channel+1)%3::3], strip[(channel+2)%3::3]))
        return (coverage(round(670 - 140*zoom), 1), coverage(round(670 + 150*zoom), 2),
                coverage(670, 0) if annotated else 780)

    window = subprocess.check_output(
        ["xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid)], text=True,
        timeout=15).splitlines()[-1]
    subprocess.run(["xdotool", "windowsize", window, str(round(1340 * scale)),
                    str(round(WINDOW_HEIGHT * scale))], check=True)
    deadline = time.monotonic() + 15
    while min(rails(grab())) < 700:
        if time.monotonic() >= deadline:
            raise RuntimeError("Initial page or ink missing")
        time.sleep(0.1)
    subprocess.run(["xdotool", "mousemove", "10", "300", "mousemove", "750", "450"], check=True)
    time.sleep(0.7)
    ref = toolbar(grab())
    if sum(ref.convert("L").histogram()[120:]) < 80:
        raise RuntimeError("No toolbar detected")
    samples = 0
    for delay in (65, 22):
        for button in (5, 4):
            motion = set()
            with subprocess.Popen(["xdotool", "click", "--repeat", "80", "--delay",
                                   str(delay), str(button)]) as wheel:
                end = time.monotonic() + 80 * delay / 1000 + 1.2
                while time.monotonic() < end:
                    im = grab()
                    samples += 1
                    x = round(670 - 275 * zoom)
                    motion.add(im.crop((x, 55, x + 1, 835)).tobytes())
                    changed = sum(ImageChops.difference(ref, toolbar(im)).convert("L").histogram()[45:])
                    coverage = rails(im)
                    # Allow the normal gap, rounded stroke ends and a few antialiased pixels.
                    if min(coverage) < 690 or changed > 30:
                        im.save("pdf-scroll-failure.png")
                        raise AssertionError(f"sample {samples}, page/ink coverage {coverage}, "
                                             f"{changed} changed toolbar pixels")
                    time.sleep(0.004)
                assert wheel.wait() == 0
            if len(motion) < 5:
                im.save("pdf-scroll-failure.png")
                raise AssertionError("Too little motion to test scrolling")
    print(f"{zoom=}, {scale=}, {annotated=}: {samples} samples passed", flush=True)


def exercise_grid(annotated):
    """Watch all four columns during a fast scroll in each direction."""
    subprocess.run(["xdotool", "mousemove", "20", "400"], check=True)
    time.sleep(0.5)
    samples = 0
    for button in (5, 4):
        motion = set()
        with subprocess.Popen(["xdotool", "click", "--repeat", "26", "--delay", "45",
                               str(button)]) as wheel:
            end = time.monotonic() + 1.9
            while time.monotonic() < end:
                im = ImageGrab.grab(bbox=(0, TAB_HEIGHT, 1800, WINDOW_HEIGHT), xdisplay=os.environ["DISPLAY"])
                samples += 1
                coverage = []
                for center in (230, 677, 1124, 1571):
                    # On the letter fixture the green rail is 42px left of the ink.
                    strip = im.crop((center - 42, 55, center - 41, 835)).tobytes()
                    motion.add(strip)
                    coverage.append(sum(g > 130 and r < 100 for r, g in zip(strip[::3], strip[1::3])))
                    if annotated:
                        ink = im.crop((center, 55, center + 1, 835)).tobytes()
                        coverage.append(sum(r > 130 and g < 100 for r, g in zip(ink[::3], ink[1::3])))
                # Three gutters and rounded stroke ends can fall within the sample.
                if min(coverage) < 620:
                    im.save("pdf-grid-failure.png")
                    raise AssertionError(f"grid sample {samples}, rail/ink coverage {coverage}")
                time.sleep(0.005)
            assert wheel.wait() == 0
        if len(motion) < 8:
            raise AssertionError("Too little movement to test grid scrolling")
    print(f"Grid {annotated=}: {samples} samples passed", flush=True)


def exercise_zoom(app, annotated):
    """Widen the window until two sheets could fit, then exercise each zoom control."""
    window = subprocess.check_output(
        ["xdotool", "search", "--onlyvisible", "--pid", str(app.pid)], text=True
    ).splitlines()[-1]

    def check(label, columns, *command):
        subprocess.run(["xdotool", *command], check=True)
        time.sleep(0.6)  # Let the grid animation settle before counting rails.
        deadline = time.monotonic() + 4
        while True:
            im = ImageGrab.grab(bbox=(0, TAB_HEIGHT, 1800, WINDOW_HEIGHT), xdisplay=os.environ["DISPLAY"])
            # Each sheet has one green rail. Probe several rows to skip page gaps.
            rows = []
            for y in (230, 420, 570):
                row = im.crop((0, y, 1800, y + 1)).tobytes()
                green = [r < 100 and g > 130 and b < 110
                         for r, g, b in zip(row[::3], row[1::3], row[2::3])]
                runs = sum(on and not prev for prev, on in zip([False] + green, green))
                rows.append((runs, sum(green)))
            count, pixels = max(rows)
            if count == columns:
                return pixels / count
            if time.monotonic() >= deadline:
                im.save("pdf-zoom-failure.png")
                raise AssertionError(f"{label}: expected {columns} columns, saw {rows}")
            time.sleep(0.1)

    check("resize at 108%", 1, "windowsize", window, "1800", str(WINDOW_HEIGHT),
          "windowfocus", window, "mousemove", "900", "400", "key", "Home")
    fit = check("fit page button", 1, "mousemove", "935", TOOLBAR_Y, "click", "1")
    bigger = check("zoom in from fit", 1, "key", "equal")
    assert bigger > fit + 4, (fit, bigger)
    back = check("stop at fit", 1, "key", "minus")
    assert abs(back - fit) <= 2, (fit, back)
    two = check("zoom past fit", 2, "key", "minus")
    assert two < fit - 3, (fit, two)
    check("zoom out button", 4, "mousemove", "798", TOOLBAR_Y, "click", "1")
    check("zoom in button", 2, "mousemove", "882", TOOLBAR_Y, "click", "1")
    back = check("wheel to fit", 1, "mousemove", "480", "400", "keydown", "Control_L",
                 "click", "4", "keyup", "Control_L")
    assert abs(back - fit) <= 2, (fit, back)
    check("grid button", 4, "mousemove", "1003", TOOLBAR_Y, "click", "1")
    back = check("restore from grid", 1, "click", "1")
    assert abs(back - fit) <= 2, (fit, back)
    check("reopen grid", 4, "click", "1")
    exercise_grid(annotated)
    check("open page after animation", 1, "mousemove", "680", "200",
          "click", "--repeat", "2", "--delay", "90", "1")
    print("Resize, fit, keyboard, wheel, grid button and page activation passed", flush=True)


def main(binary):
    version = subprocess.check_output([binary, "--version"], text=True).split()[0]
    assert version in ("filesmith", "filesmith-dev")
    for zoom, scale, annotated in [(1.08, 1, True), (1.08, 1.5, True),
                                    (1.25, 1, True), (1.08, 1, False)]:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "scroll.pdf"
            make_pdf(path, annotated)
            state = Path(tmp) / version
            state.mkdir()
            tab = {"path": str(path), "pdf": {"fit": {"Custom": zoom}}}
            (state / "session.json").write_text(json.dumps({"active": 0, "tabs": [tab]}))
            env = dict(os.environ, HOME=tmp, XDG_STATE_HOME=tmp, XDG_RUNTIME_DIR=tmp,
                       XDG_CACHE_HOME=tmp, XDG_CONFIG_HOME=tmp, FILESMITH_NO_UPDATE_CHECK="1",
                       WINIT_X11_SCALE_FACTOR=str(scale), RUNE_CPU_FIRST="0", RUNE_GPU_LOG="1")
            with subprocess.Popen([binary], env=env) as app:
                try:
                    exercise(app, zoom, scale, annotated)
                    if zoom == 1.08 and scale == 1:
                        exercise_zoom(app, annotated)
                finally:
                    app.terminate()


if __name__ == "__main__":
    if len(sys.argv) == 2:
        # Never send synthetic input to the caller's display or an existing instance.
        env = {"PATH": os.environ["PATH"], "LANG": "C.UTF-8", "LP_NUM_THREADS": "3"}
        sys.exit(subprocess.call(["xvfb-run", "-a", "-s", "-screen 0 2200x1400x24 -noreset -nolisten tcp",
                                 sys.executable, __file__, "--isolated", str(Path(sys.argv[1]).resolve())],
                                 env=env))
    if len(sys.argv) != 3 or sys.argv[1] != "--isolated":
        sys.exit("Usage: python3 desktop/tests/pdf-window-scroll.py /path/to/filesmith")
    main(sys.argv[2])
