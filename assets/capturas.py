r"""Turns the raw snapshots the app writes in demo mode into PNG screenshots.

    set SOPLON_DEMO=%TEMP%\soplon-capturas
    target\release\soplon-app.exe
    python assets/capturas.py %TEMP%\soplon-capturas docs

Each .rgba file is width (u32 LE), height (u32 LE), then RGBA pixels.
"""
import struct
import sys
from pathlib import Path

from PIL import Image

src, dst = Path(sys.argv[1]), Path(sys.argv[2])
dst.mkdir(parents=True, exist_ok=True)
for raw in sorted(src.glob("*.rgba")):
    data = raw.read_bytes()
    w, h = struct.unpack("<II", data[:8])
    img = Image.frombytes("RGBA", (w, h), data[8:]).convert("RGB")
    out = dst / f"{raw.stem}.png"
    img.save(out, optimize=True)
    print(out, w, h)
