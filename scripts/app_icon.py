"""Regenerate the app icon files from assets/icon/seiton.svg (the source of truth).

Writes, next to the SVG:

* png/seiton-<N>.png for N in 16, 24, 32, 48, 64, 128, 256, 512
* seiton.ico with 16..256 (exe icon via app/build.rs, installer, window and taskbar)
* seiton-32.rgba, raw 32x32 RGBA for the tray icon (seiton-platform::tray)

Every size is rendered from the SVG directly (no downscaling), so the small sizes stay
crisp. Needs resvg-py and Pillow; keep them in a virtual environment outside the repository:

    uv venv ~/.cache/seiton-icon-venv          (or: python -m venv ...)
    uv pip install --python ~/.cache/seiton-icon-venv resvg-py pillow
    ~/.cache/seiton-icon-venv/bin/python -I scripts/app_icon.py

On Windows the interpreter is ...\\seiton-icon-venv\\Scripts\\python.exe.
"""

import io
import pathlib

import resvg_py
from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
ICON_DIR = ROOT / "assets" / "icon"
SVG = ICON_DIR / "seiton.svg"
PNG_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
# 256 is the largest size an ICO entry can hold.
ICO_SIZES = (16, 24, 32, 48, 64, 128, 256)
TRAY_SIZE = 32


def render(size):
    png = bytes(resvg_py.svg_to_bytes(svg_path=str(SVG), width=size, height=size))
    image = Image.open(io.BytesIO(png)).convert("RGBA")
    assert image.size == (size, size), image.size
    return image


def main():
    images = {size: render(size) for size in PNG_SIZES}

    png_dir = ICON_DIR / "png"
    png_dir.mkdir(exist_ok=True)
    for size, image in images.items():
        image.save(png_dir / f"seiton-{size}.png", optimize=True)

    largest = images[max(ICO_SIZES)]
    largest.save(
        ICON_DIR / "seiton.ico",
        format="ICO",
        sizes=[(s, s) for s in ICO_SIZES],
        append_images=[images[s] for s in ICO_SIZES if s != max(ICO_SIZES)],
    )

    (ICON_DIR / f"seiton-{TRAY_SIZE}.rgba").write_bytes(images[TRAY_SIZE].tobytes())

    with Image.open(ICON_DIR / "seiton.ico") as ico:
        stored = sorted(ico.info["sizes"])
    print(f"wrote {len(images)} PNGs, seiton.ico {stored}, seiton-{TRAY_SIZE}.rgba")


if __name__ == "__main__":
    main()
