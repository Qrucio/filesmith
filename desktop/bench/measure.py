"""Sample a row of the private compositor for the marker on the first page."""
import ctypes as c
from pathlib import Path
from statistics import median
import subprocess
import sys
from time import monotonic, sleep

x = c.CDLL("libX11.so.6")
ptr, integer, uint, word = c.c_void_p, c.c_int, c.c_uint, c.c_ulong
x.XOpenDisplay.restype = ptr
x.XDefaultRootWindow.argtypes = [ptr]
x.XDefaultRootWindow.restype = word
x.XGetImage.argtypes = [ptr, word, integer, integer, uint, uint, word, integer]
x.XGetImage.restype = ptr
x.XGetPixel.argtypes = [ptr, integer, integer]
x.XGetPixel.restype = word
x.XDestroyImage.argtypes = [ptr]
display = x.XOpenDisplay(None)
if not display:
    raise RuntimeError("Cannot open benchmark display")
root = x.XDefaultRootWindow(display)


def marker():
    row = x.XGetImage(display, root, 350, 445, 660, 1, -1, 2)
    if not row:
        raise RuntimeError("Cannot sample virtual desktop")
    try:
        pixels = [x.XGetPixel(row, i, 0) for i in range(0, 660, 12)]
        delta = [((p >> 16) & 255) - (p & 255) for p in pixels]
        if sum(v > 100 for v in delta) > 20:
            return "red"
        if sum(v < -100 for v in delta) > 20:
            return "blue"
    finally:
        x.XDestroyImage(row)


def measure(color, children):
    cmd = [sys.argv[1], "--files", str(Path.cwd() / (color + ".pdf"))]
    start = monotonic()
    children.append(subprocess.Popen(cmd, stdout=sys.stderr))
    while monotonic() - start < 5:
        if marker() == color:
            return round((monotonic() - start) * 1000, 1)
        sleep(.002)
    raise TimeoutError("No " + color + " page visible within five seconds")


results = []
print("run,new_process_ms,existing_window_ms")
for i in range(int(sys.argv[2])):
    children = []
    try:
        if marker():
            raise RuntimeError("Previous page still visible")
        first = measure("red", children)
        sleep(.46)
        second = measure("blue", children)
        if children[1].wait(timeout=2):
            raise RuntimeError("Open request failed")
        results.append((first, second))
        print(i + 1, first, second, sep=",", flush=True)
        sleep(.12)
    finally:
        for child in reversed(children):
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=2)
        sleep(.32)
print("median", *map(median, zip(*results)), sep=",")
