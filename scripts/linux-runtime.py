"""Collect the transitive ELF dependencies of FileSmith's media and PDF tools."""
import json
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

os.chdir(sys.argv[1])
usr = Path("root/usr")
lib = usr / "lib/x86_64-linux-gnu"
runtime = Path("runtime")
runtime.mkdir(exist_ok=True)
paths = [lib, lib / "blas", lib / "lapack", lib / "pulseaudio", usr / "lib"]
# Use the host loader and glibc as a unit. Never include the build host's drivers.
system = {"ld-linux-x86-64.so.2", "libc.so.6", "libm.so.6", "libdl.so.2",
          "libpthread.so.0", "librt.so.1", "libresolv.so.2", "libutil.so.1"}
tools = {"ffmpeg", "pdftoppm", "pdftotext"}
pending = tools | {"libmpv.so.2", "libpoppler-glib.so.8", "libopenh264.so.8"}
packed = set()
while pending:
    name = pending.pop()
    if name in system or name in packed:
        continue
    candidates = [usr / "bin"] if name in tools else paths
    src = next((d / name for d in candidates if (d / name).is_file()), None)
    if not src or not src.resolve().is_relative_to(usr.resolve()):
        sys.exit(f"Missing runtime dependency in Ubuntu packages: {name}")
    dst = runtime / name
    shutil.copyfile(src, dst)
    needed = subprocess.check_output(["patchelf", "--print-needed", dst], text=True)
    pending.update(needed.splitlines())
    # Private lookup for each library, without modifying the desktop session's
    # LD_LIBRARY_PATH or the search paths of external applications.
    subprocess.run(["patchelf", "--set-rpath", "$ORIGIN", dst], check=True)
    dst.chmod(0o755 if name in tools else 0o644)
    packed.add(name)

# Minimal desktops may have no fontconfig configuration or fallback font.
shutil.copyfile(usr / "share/fonts/truetype/dejavu/DejaVuSans.ttf", runtime / "DejaVuSans.ttf")
(runtime / "fonts.conf").write_text(
    '<fontconfig><dir prefix="relative">.</dir>'
    '<cachedir prefix="xdg">fontconfig</cachedir></fontconfig>\n'
)

# Keep the package notices accessible to both ZIP and OTA installations.
with (runtime / "THIRD-PARTY.txt").open("wb") as out:
    out.write(b"Ubuntu runtime packages and corresponding source (including build recipes)\n")
    for deb in sorted([*Path("archives").glob("*.deb"), *Path(".").glob("*.deb")]):
        meta = subprocess.check_output(["dpkg-deb", "-f", deb, "Package", "Version", "Source"], text=True)
        fields = dict(line.split(": ", 1) for line in meta.splitlines())
        package = fields["Package"]
        source, _, revision = fields.get("Source", package).partition(" (")
        version = revision.rstrip(")") or fields["Version"]
        out.write(f"{package} {fields['Version']} https://launchpad.net/ubuntu/+source/{source}/{version}\n".encode())
    for notice in sorted((usr / "share/doc").glob("*/copyright")) + sorted(Path("/usr/share/common-licenses").glob("*")):
        if notice.is_file():
            out.write(f"\n\n--- {notice} ---\n".encode())
            out.write(notice.read_bytes())

with zipfile.ZipFile("runtime.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
    for name in sorted(packed | {"THIRD-PARTY.txt", "fonts.conf", "DejaVuSans.ttf"}):
        info = zipfile.ZipInfo(name)
        info.external_attr = (runtime / name).stat().st_mode << 16
        archive.writestr(info, (runtime / name).read_bytes(), compress_type=zipfile.ZIP_DEFLATED)
    # Keep lengths and execute bits together at the end of the executable so
    # repeat launches need no random reads across the 100 MiB compressed data.
    archive.comment = json.dumps([
        (item.file_size, bool(item.external_attr >> 16 & 0o111))
        for item in archive.infolist()
    ]).encode()
print(f"Bundled {len(packed)} executables and libraries, {Path('runtime.zip').stat().st_size:,} compressed bytes")
