#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow"]
# ///
"""Put freshly rendered app panels into the store screenshots.

The background, headline and shadow of each picture stay; only the app panel
changes. Render the panels first:

  cargo run --manifest-path crates/slint-app/Cargo.toml --features gallery \
    --locked --example store -- <panels>
  uv run scripts/store-screenshots.py <panels>
"""
import sys
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent / "store/screenshots"
# Panel left, top, right, bottom and corner radius in each picture.
PANELS = {
    "iphone": (75, 414, 1245, 2745, 91),
    "play-phone": (124, 296, 956, 1820, 62),
    "ipad": (236, 278, 2516, 1958, 57),
    "play-tablet": (236, 278, 2516, 1958, 57),
    "mac": (300, 290, 2580, 1686, 57),
}


def rounded(size, radius):
    scale = 4
    mask = Image.new("L", (size[0] * scale, size[1] * scale))
    ImageDraw.Draw(mask).rounded_rectangle(
        (0, 0, size[0] * scale - 1, size[1] * scale - 1), radius * scale, fill=255)
    return mask.resize(size, Image.LANCZOS)


def main(panels):
    for device, (left, top, right, bottom, radius) in PANELS.items():
        size = (right - left, bottom - top)
        for number in range(1, 6):
            target = ROOT / device / f"{number:02}.png"
            picture = Image.open(target).convert("RGB")
            panel = Image.open(panels / f"{device}-{number:02}.png").convert("RGB")
            if abs(panel.width - size[0]) > 2 or abs(panel.height - size[1]) > 2:
                sys.exit(f"{device}-{number:02}: panel is {panel.size}, expected {size}")
            if panel.size != size:
                panel = panel.resize(size, Image.LANCZOS)
            picture.paste(panel, (left, top), rounded(size, radius))
            picture.save(target, optimize=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
