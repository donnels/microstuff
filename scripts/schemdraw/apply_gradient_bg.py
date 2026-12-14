#!/usr/bin/env python3
"""Composite one or more transparent PNGs onto a #FFFFFF (top-left) -> #AAAAFF (bottom-right) gradient."""

import sys
import numpy as np
from PIL import Image


def composite_gradient(path: str) -> None:
    fg = Image.open(path).convert("RGBA")
    w, h = fg.size
    # Diagonal linear ramp t in [0, 1] from top-left (0, 0) to bottom-right (w-1, h-1)
    x = np.linspace(0.0, 1.0, w, dtype=np.float32)[None, :]
    y = np.linspace(0.0, 1.0, h, dtype=np.float32)[:, None]
    t = 0.5 * (x + y)

    # #FFFFFF (255, 255, 255) -> #AAAAFF (170, 170, 255)
    r = np.clip(np.round(255.0 - 85.0 * t), 0, 255).astype(np.uint8)
    g = np.clip(np.round(255.0 - 85.0 * t), 0, 255).astype(np.uint8)
    b = np.full((h, w), 255, dtype=np.uint8)
    a = np.full((h, w), 255, dtype=np.uint8)

    bg = Image.fromarray(np.dstack((r, g, b, a)), mode="RGBA")
    out = Image.alpha_composite(bg, fg).convert("RGB")
    out.save(path, format="PNG", optimize=True)


def main() -> None:
    for path in sys.argv[1:]:
        composite_gradient(path)


if __name__ == "__main__":
    main()
