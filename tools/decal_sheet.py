#!/usr/bin/env python3
"""The starter decal sheet (issue #373): four marks as white on transparent,
laid out as a trim, one strip each, so that one material's tint colors them
and many decals share one draw. Original art, drawn by this script.

    python3 tools/decal_sheet.py assets/shared/sprites/decals.png

Strips of 16 rows in a 64x64 sheet, from the top: leak, crack, stain, line.
Each keeps 2 rows clear above and below, so no filter reads its neighbour.
"""

import sys

from PIL import Image

SIZE, STRIP, PAD = 64, 16, 2


def noise(x, y, seed):
    """0..255 from the place alone: no generator, the same everywhere."""
    h = (x * 374761393 + y * 668265263 + seed * 362437) & 0xFFFFFFFF
    h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
    return (h ^ (h >> 16)) & 255


def leak(x, y):
    # Runs down from the top, thinner as it goes.
    run = 0
    for i, cx in enumerate((12, 25, 33, 49)):
        reach = 7 + noise(cx, i, 1) % 6
        width = 4 - y * 3 // reach if y < reach else -1
        d = abs(x - cx - (noise(cx, y // 3, 2) % 3 - 1))
        if width >= 0 and d <= width:
            run = max(run, 255 - d * 50 - y * 12)
    head = 200 if y < 2 and 6 < x < 56 else 0
    return max(run, head)


def crack(x, y):
    at, best = 6, 0
    for step in range(x + 1):
        at = max(1, min(10, at + noise(step // 2, 0, 3) % 5 - 2))
    d = abs(y - at)
    if d == 0:
        best = 255
    elif d == 1 and noise(x, y, 4) > 120:
        best = 150
    # A branch.
    if 26 <= x < 44 and abs(y - (at + (x - 26) // 3)) == 0:
        best = max(best, 220)
    return best if 2 <= x < 62 else 0


def stain(x, y):
    dx, dy = (x - 31.5) / 30.0, (y - 5.5) / 6.0
    d = dx * dx + dy * dy + (noise(x // 4, y // 3, 5) - 128) / 400.0
    if d >= 1.0:
        return 0
    return max(0, min(255, int((1.0 - d) * 300) - noise(x, y, 6) % 60))


def line(x, y):
    # A painted line, worn.
    if not 3 <= y < 9:
        return 0
    worn = noise(x // 2, y // 2, 7)
    return 0 if worn > 225 else 255 - worn // 5


def main(path):
    img = Image.new("RGBA", (SIZE, SIZE), (255, 255, 255, 0))
    for strip, mark in enumerate((leak, crack, stain, line)):
        for row in range(STRIP - 2 * PAD):
            for x in range(SIZE):
                alpha = max(0, min(255, mark(x, row)))
                img.putpixel((x, strip * STRIP + PAD + row), (255, 255, 255, alpha))
    img.save(path)


if __name__ == "__main__":
    main(sys.argv[1])
