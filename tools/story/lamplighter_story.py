#!/usr/bin/env python3
"""Paint and voice the engine's demo story, "the lamplighter" (issue #380).

Original art, drawn here from shapes (the character after
art/lamplighter/, issue #405), and a synthetic narrator (flite for
en-US, espeak-ng for pt-BR), both CC0-1.0. Run from anywhere:

    python3 tools/story/lamplighter_story.py [--art] [--voices]

Writes assets/shared/sprites/story/*.png (640x360), the N64's and 3DS's
overrides under assets/n64/ and assets/3ds/, and assets/shared/sounds/story_*.wav.
The committed files are the masters; a second run rewrites the same pixels.
"""

import argparse
import math
import random
import shutil
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets"
W, H = 640, 360
SS = 3  # supersampling

SKIES = {
    1: ((58, 49, 98), (214, 112, 78), (246, 177, 98)),
    2: ((30, 30, 74), (112, 70, 112), (214, 122, 92)),
    3: ((10, 14, 40), (30, 34, 74), (66, 56, 98)),
}
NIGHT_STONE = (52, 44, 66)
PLASTER = ((122, 98, 104), (101, 80, 96), (139, 112, 106), (92, 74, 98))
ROOF = (70, 42, 60)
BEAM = (46, 30, 44)
WINDOW_DARK = (38, 34, 60)
WINDOW_LIT = (255, 196, 108)
IRON = (27, 22, 34)
GLOW = (255, 190, 96)


def canvas(color=(0, 0, 0, 0)):
    return Image.new("RGBA", (W * SS, H * SS), color)


def pts(*p):
    return [(x * SS, y * SS) for x, y in p]


def done(img):
    return img.resize((W, H), Image.LANCZOS)


def lerp(a, b, u):
    return tuple(int(a[i] + (b[i] - a[i]) * u) for i in range(3))


def sky(n):
    top, mid, low = SKIES[n]
    img = Image.new("RGBA", (W, H))
    d = ImageDraw.Draw(img)
    for y in range(H):
        u = y / (H - 1)
        c = lerp(top, mid, min(u / 0.65, 1.0)) if u < 0.65 else lerp(mid, low, (u - 0.65) / 0.35)
        d.line([(0, y), (W, y)], fill=c + (255,))
    big = img.resize((W * SS, H * SS), Image.NEAREST)
    d = ImageDraw.Draw(big)
    rng = random.Random(380 + n)
    for _ in range({1: 14, 2: 50, 3: 110}[n]):
        x, y = rng.uniform(0, W), rng.uniform(0, H * (0.35 if n == 1 else 0.6))
        r = rng.choice((0.6, 0.8, 1.2))
        a = rng.randint(120, 230)
        d.ellipse(pts((x - r, y - r), (x + r, y + r)), fill=(255, 244, 220, a))
    mx, my, mr = {1: (500, 82, 17), 2: (478, 66, 21), 3: (150, 62, 24)}[n]
    halo = canvas()
    ImageDraw.Draw(halo).ellipse(
        pts((mx - mr * 2.2, my - mr * 2.2), (mx + mr * 2.2, my + mr * 2.2)),
        fill=(255, 226, 176, 60),
    )
    big.alpha_composite(halo.filter(ImageFilter.GaussianBlur(14 * SS)))
    d = ImageDraw.Draw(big)
    d.ellipse(pts((mx - mr, my - mr), (mx + mr, my + mr)), fill=(255, 238, 208, 255))
    # Far rooftops, a thread of town against the sky.
    rng = random.Random(900 + n)
    x = -10.0
    hill = lerp(top, mid, 0.55)
    while x < W + 20:
        w = rng.uniform(28, 62)
        h = rng.uniform(22, 58)
        base = 286
        d.polygon(
            pts((x, base), (x, base - h), (x + w / 2, base - h - rng.uniform(8, 22)), (x + w, base - h), (x + w, base)),
            fill=hill + (255,),
        )
        d.rectangle(pts((x, base), (x + w + 1, H)), fill=hill + (255,))
        x += w - 3
    return done(big)


def house(d, x, base, w, h, plaster, rng, lit, lean=0.0):
    """A crooked timber house standing on `base`."""
    top = base - h
    l = lean
    d.polygon(pts((x, base), (x + l, top), (x + w + l, top), (x + w, base)), fill=plaster + (255,))
    eave = 7
    peak = top - rng.uniform(34, 58)
    d.polygon(
        pts((x + l - eave, top + 4), (x + l + w * rng.uniform(0.4, 0.6), peak), (x + w + l + eave, top + 2)),
        fill=ROOF + (255,),
    )
    for k in (0.0, 0.48, 1.0):
        d.line(pts((x + w * k, base), (x + w * k + l, top)), fill=BEAM + (255,), width=4 * SS)
    mid = base - h * 0.47
    d.line(pts((x, mid), (x + w, mid - 3)), fill=BEAM + (255,), width=4 * SS)
    d.line(pts((x + 2, base - 3), (x + w * 0.46, mid)), fill=BEAM + (255,), width=3 * SS)
    # Windows, two floors.
    for row, y in enumerate((top + h * 0.17, mid + h * 0.12)):
        for k in (0.2, 0.68):
            wx = x + w * k + l * (1.0 - (y - top) / h)
            ww, wh = w * 0.16, h * 0.17
            on = lit(row, k)
            glow = WINDOW_LIT if on else WINDOW_DARK
            d.rectangle(pts((wx, y), (wx + ww, y + wh)), fill=glow + (255,), outline=BEAM + (255,), width=2 * SS)
            d.line(pts((wx + ww / 2, y), (wx + ww / 2, y + wh)), fill=BEAM + (255,), width=2 * SS)
    # The door.
    dx = x + w * 0.56
    d.rectangle(pts((dx, base - h * 0.24), (dx + w * 0.17, base)), fill=BEAM + (255,))


def lamp_post(img, x, base, height, lit, s=1.0):
    """An iron post with a lantern; a lit one glows."""
    d = ImageDraw.Draw(img)
    top = base - height
    d.polygon(pts((x - 2.4 * s, base), (x - 1.4 * s, top + 10 * s), (x + 1.4 * s, top + 10 * s), (x + 2.4 * s, base)), fill=IRON + (255,))
    d.rectangle(pts((x - 5 * s, base - 5 * s), (x + 5 * s, base)), fill=IRON + (255,))
    d.polygon(pts((x - 8 * s, top), (x + 8 * s, top), (x + 5.5 * s, top + 16 * s), (x - 5.5 * s, top + 16 * s)), fill=IRON + (255,))
    d.polygon(pts((x - 10 * s, top), (x, top - 9 * s), (x + 10 * s, top)), fill=IRON + (255,))
    pane = GLOW if lit else (70, 66, 92)
    d.polygon(pts((x - 5.5 * s, top + 2 * s), (x + 5.5 * s, top + 2 * s), (x + 3.5 * s, top + 14 * s), (x - 3.5 * s, top + 14 * s)), fill=pane + (255,))
    if lit:
        for r, a in ((56 * s, 34), (28 * s, 70), (13 * s, 120)):
            g = canvas()
            ImageDraw.Draw(g).ellipse(pts((x - r, top + 8 * s - r), (x + r, top + 8 * s + r)), fill=GLOW + (a,))
            img.alpha_composite(g.filter(ImageFilter.GaussianBlur(r * 0.45 * SS)))


def cobbles(d, horizon, n):
    d.polygon(pts((-10, H + 10), (250, horizon), (392, horizon), (W + 10, H + 10)), fill=(66, 55, 78, 255))
    rng = random.Random(77 + n)
    y = horizon + 3.0
    row = 0
    while y < H:
        u = (y - horizon) / (H - horizon)
        size = 5 + 22 * u
        left = 250 - 270 * u
        right = 392 + 270 * u
        x = left + (row % 2) * size * 0.5
        while x < right:
            c = lerp((80, 66, 92), (112, 92, 110), rng.random())
            d.ellipse(pts((x, y), (x + size * 0.92, y + size * 0.42)), fill=c + (255,))
            x += size * 1.08
        y += size * 0.5
        row += 1


def street(n):
    img = canvas()
    d = ImageDraw.Draw(img)
    rng = random.Random(500 + n)
    horizon = 232
    night = n == 3
    lit_windows = lambda row, k: night and rng.random() < 0.8 or n == 2 and rng.random() < 0.25
    # Pavements.
    d.polygon(pts((-10, H + 10), (-10, 250), (250, horizon), (150, H + 10)), fill=NIGHT_STONE + (255,))
    d.polygon(pts((W + 10, H + 10), (W + 10, 250), (392, horizon), (490, H + 10)), fill=NIGHT_STONE + (255,))
    cobbles(d, horizon, n)
    # Houses: farthest first, on both sides, leaning as they like.
    for x, base, w, h, lean, c in (
        (212, 236, 44, 70, 2, 1), (392, 236, 44, 76, -3, 3),
        (152, 244, 66, 108, 4, 0), (430, 244, 66, 100, -2, 2),
        (56, 262, 98, 152, -6, 2), (494, 262, 100, 158, 6, 0),
        (-52, 292, 112, 210, 3, 1), (590, 292, 112, 204, -4, 3),
    ):
        house(d, x, base, w, h, PLASTER[c], rng, lit_windows, lean)
    # Lamp posts up the street: which are lit tells the panel.
    posts = ((188, 296, 116, 1.15), (244, 252, 66, 0.72), (412, 258, 74, 0.8), (466, 310, 130, 1.28))
    lit = {1: (False,) * 4, 2: (False,) * 4, 3: (True,) * 4}[n]
    for (x, base, height, s), on in zip(posts, lit):
        lamp_post(img, x, base, height, on, s)
    return done(img)


def close_street(lit):
    """Panel 2: the first lamp, near, against a house front."""
    img = canvas()
    d = ImageDraw.Draw(img)
    rng = random.Random(222)
    d.polygon(pts((-10, H + 10), (-10, 284), (W + 10, 268), (W + 10, H + 10)), fill=NIGHT_STONE + (255,))
    y = 278.0
    row = 0
    while y < H:
        size = 18 + (y - 278) * 0.35
        x = -10 + (row % 2) * size * 0.5
        while x < W:
            c = lerp((70, 58, 84), (104, 86, 106), rng.random())
            d.ellipse(pts((x, y), (x + size * 0.92, y + size * 0.38)), fill=c + (255,))
            x += size * 1.06
        y += size * 0.46
        row += 1
    house(d, 376, 290, 250, 250, PLASTER[0], rng, lambda r, k: r == 1 and k < 0.4, 7)
    house(d, -90, 286, 210, 196, PLASTER[3], rng, lambda r, k: False, -5)
    lamp_post(img, 352, 298, 208, lit, 2.6)
    return done(img)


def man(img, x, base, h, pole_to=None, away=False, step=0.0):
    """The lamplighter of art/lamplighter/sheet.png: auburn hair, a long blue
    coat with ochre trim, a satchel, dark boots; and his pole."""
    d = ImageDraw.Draw(img)
    s = h / 100.0
    coat, dark, skin = (52, 82, 100), (46, 36, 38), (222, 168, 132)
    ochre, leather, hair = (224, 152, 62), (138, 88, 54), (158, 74, 46)
    trouser = (92, 72, 66)

    def P(*p):
        return pts(*((x + a * s, base + b * s) for a, b in p))

    def W_(v):
        return max(1, int(v * s * SS))

    # Legs, boots.
    d.polygon(P((-9, -34), (-2, -34), (-9 - step * 6, -2), (-15 - step * 6, -2)), fill=trouser + (255,))
    d.polygon(P((1, -34), (8, -34), (13 + step * 6, -2), (7 + step * 6, -2)), fill=trouser + (255,))
    for a in (-12 - step * 6, 10 + step * 6):
        d.polygon(P((a - 4, -16), (a + 4, -16), (a + 3.5, -1), (a - 3.5, -1)), fill=dark + (255,))
        d.ellipse(P((a - 5 + (0 if away else 2), -5), (a + 6 + (0 if away else 2), 1)), fill=dark + (255,))
    # Coat.
    d.polygon(P((-9, -72), (9, -72), (8, -52), (17, -20), (-17, -20), (-8, -52)), fill=coat + (255,))
    if not away:
        d.polygon(P((-3, -70), (5, -70), (3, -50), (-1, -50)), fill=(232, 220, 192, 255))
        d.line(P((0, -50), (3, -20)), fill=ochre + (255,), width=W_(1.4))
        d.polygon(P((-2, -71), (5, -71), (2, -61)), fill=ochre + (255,))
    # The satchel and its strap.
    d.line(P((-7, -71), (11, -44)), fill=leather + (255,), width=W_(2.6))
    d.rounded_rectangle(P((8, -47), (18, -34)), radius=3 * s * SS, fill=leather + (255,))
    d.line(P((8, -41), (18, -41)), fill=ochre + (255,), width=W_(1.2))
    # Head.
    face = 2
    d.ellipse(P((-8, -90), (8, -72)), fill=(skin if not away else hair) + (255,))
    if not away:
        d.ellipse(P((face + 1, -83), (face + 3.6, -79.6)), fill=(52, 92, 82, 255))
        d.polygon(P((face + 5, -80), (face + 9, -77), (face + 4, -76)), fill=skin + (255,))
        d.polygon(
            P((-9, -78), (-10, -89), (-3, -95), (6, -94), (10, -87), (8, -84), (4, -89), (0, -85), (-3, -88), (-4, -78)),
            fill=hair + (255,),
        )
    else:
        d.polygon(P((-9, -79), (-10, -89), (-2, -95), (7, -93), (10, -86), (8, -76), (-7, -76)), fill=hair + (255,))
    d.line(P((2, -94), (7, -100), (9, -93)), fill=hair + (255,), width=W_(1.8))
    d.polygon(P((-6, -73), (6, -73), (5, -69), (-5, -69)), fill=ochre + (255,))
    # The pole and the arm that holds it.
    hx, hy = x + (13 if not away else -13) * s, base - 50 * s
    tip = pole_to or (x + 30 * s, base - 130 * s)
    butt = (hx + (hx - tip[0]) * 0.5, min(base - 2, hy + (hy - tip[1]) * 0.5))
    d.line(pts(butt, tip), fill=(140, 104, 72, 255), width=max(2, int(2.2 * s * SS)))
    sx = x + (4 if not away else -4) * s
    ex, ey = (sx + hx) / 2, (base - 66 * s + hy) / 2
    d.line(pts((sx, base - 68 * s), (ex, ey)), fill=coat + (255,), width=W_(7))
    d.line(pts((ex, ey), (hx, hy)), fill=skin + (255,), width=W_(4))
    d.line(pts((ex - 1.5 * s, ey - 1.5 * s), (ex + 1.5 * s, ey + 1.5 * s)), fill=ochre + (255,), width=W_(6))
    d.ellipse(pts((hx - 3.2 * s, hy - 3.2 * s), (hx + 3.2 * s, hy + 3.2 * s)), fill=skin + (255,))
    # The little flame at the pole's end.
    r = 3.4 * s
    d.ellipse(pts((tip[0] - r, tip[1] - r), (tip[0] + r, tip[1] + r)), fill=GLOW + (255,))
    g = canvas()
    ImageDraw.Draw(g).ellipse(
        pts((tip[0] - r * 5, tip[1] - r * 5), (tip[0] + r * 5, tip[1] + r * 5)), fill=GLOW + (90,)
    )
    img.alpha_composite(g.filter(ImageFilter.GaussianBlur(r * 2 * SS)))


def hero(n):
    img = canvas()
    if n == 1:
        man(img, 262, 282, 118, step=1.0)
    elif n == 2:
        man(img, 270, 282, 156, pole_to=(352, 112), step=0.0)
    else:
        man(img, 318, 262, 66, away=True, step=0.6)
    return done(img)


def merged(back, street_layer):
    out = back.copy()
    out.alpha_composite(street_layer)
    return out


def crop_to(img, w, h):
    """The centre of `img` at `w:h`, resized to w x h."""
    want = w / h
    have = img.width / img.height
    if have > want:
        cw = int(img.height * want)
        box = ((img.width - cw) // 2, 0, (img.width - cw) // 2 + cw, img.height)
    else:
        ch = int(img.width / want)
        box = (0, (img.height - ch) // 2, img.width, (img.height - ch) // 2 + ch)
    return img.crop(box).resize((w, h), Image.LANCZOS)


def empty():
    return Image.new("RGBA", (4, 4))


def hard_alpha(img):
    """Palette formats keep one bit of alpha: cut it here, not in the bake."""
    r, g, b, a = img.split()
    a = a.point(lambda v: 255 if v >= 128 else 0)
    black = Image.new("RGB", img.size)
    rgb = Image.composite(Image.merge("RGB", (r, g, b)), black, a)
    return Image.merge("RGBA", (*rgb.split(), a))


def save(img, platform, name):
    path = ASSETS / platform / "sprites" / "story" / f"{name}.png"
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, optimize=True)
    print(f"{path.relative_to(ROOT)}  {path.stat().st_size} bytes")


def art():
    for n in (1, 2, 3):
        layers = {
            "sky": sky(n),
            "street": close_street(True) if n == 2 else street(n),
            "man": hero(n),
        }
        for name, img in layers.items():
            save(img, "shared", f"p{n}_{name}")
        # The N64 draws two layers at 160x120, CI8: the sky and the street
        # merged, and the man. Its copies of the other layers, and everyone
        # else's merged one, are empty, so nothing loads what it never draws.
        back = merged(layers["sky"], layers["street"])
        save(empty(), "shared", f"p{n}_back")
        save(crop_to(back, 160, 120), "n64", f"p{n}_back")
        save(hard_alpha(crop_to(layers["man"], 160, 120)), "n64", f"p{n}_man")
        save(empty(), "n64", f"p{n}_sky")
        save(empty(), "n64", f"p{n}_street")
        # The 3DS draws the three layers at its screen's size.
        for name, img in layers.items():
            save(crop_to(img, 400, 240), "3ds", f"p{n}_{name}")


LINES = {
    "en-US": (
        "At dusk, the lamplighter walks up the old street.",
        "He lifts his long pole, and the first lamp wakes.",
        "Lamp by lamp the street finds its light, and he goes home.",
    ),
    "pt-BR": (
        "Ao entardecer, o acendedor de lampiões sobe a velha rua.",
        "Ele ergue a longa vara, e o primeiro lampião desperta.",
        "Lampião a lampião a rua se ilumina, e ele volta para casa.",
    ),
}


def voices():
    out = ASSETS / "shared" / "sounds"
    for lang, lines in LINES.items():
        tag = "" if lang == "en-US" else "_pt"
        for n, text in enumerate(lines, 1):
            with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
                raw = Path(tmp) / "raw.wav"
                if lang == "en-US":
                    subprocess.run(["flite", "-voice", "rms", "-t", text, "-o", raw], check=True)
                else:
                    subprocess.run(["espeak-ng", "-v", "pt-br", "-s", "150", "-w", raw, text], check=True)
                path = out / f"story_p{n}{tag}.wav"
                subprocess.run(
                    ["ffmpeg", "-y", "-loglevel", "error", "-i", raw, "-af", "volume=0.85",
                     "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-fflags", "+bitexact",
                     "-map_metadata", "-1", path],
                    check=True,
                )
                print(f"{path.relative_to(ROOT)}  {path.stat().st_size} bytes")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--art", action="store_true")
    ap.add_argument("--voices", action="store_true")
    args = ap.parse_args()
    if args.art or not args.voices:
        art()
    if args.voices or not args.art:
        (ROOT / "target").mkdir(exist_ok=True)
        voices()


if __name__ == "__main__":
    main()
