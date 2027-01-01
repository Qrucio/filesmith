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
        bounds = (0, 0, round(1340 * scale), round(840 * scale))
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
