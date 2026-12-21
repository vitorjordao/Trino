#!/usr/bin/env python3
"""Generate tiny synthetic media assets for tools/unity/fixture (zero external licenses)."""

import math
import os
import struct
import subprocess
import tempfile
import wave
import zlib

FIXTURE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEX_DIR = os.path.join(FIXTURE, "Assets", "Textures")
AUDIO_DIR = os.path.join(FIXTURE, "Assets", "Audio")
os.makedirs(TEX_DIR, exist_ok=True)
os.makedirs(AUDIO_DIR, exist_ok=True)


def write_png_rgba(path, width, height, pixels_rgba):
    def chunk(tag, data):
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter None
        row_start = y * width * 4
        raw.extend(pixels_rgba[row_start : row_start + width * 4])

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )
    with open(path, "wb") as f:
        f.write(png)


def generate_sprite_sheet():
    # 32x16 RGBA PNG: left 16x16 red-framed tile, right 16x16 blue-framed tile.
    w, h = 32, 16
    px = bytearray(w * h * 4)
    for y in range(h):
        for x in range(w):
            i = (y * w + x) * 4
            if x < 16:
                border = x < 2 or x >= 14 or y < 2 or y >= 14
                px[i : i + 4] = bytes([220, 60, 40, 255] if border else [250, 200, 120, 255])
            else:
                lx = x - 16
                border = lx < 2 or lx >= 14 or y < 2 or y >= 14
                px[i : i + 4] = bytes([40, 90, 220, 255] if border else [140, 210, 250, 220])
    write_png_rgba(os.path.join(TEX_DIR, "SpriteSheet.png"), w, h, px)


def generate_big_sprite_sheet():
    # 64x32 RGBA PNG, two 32x32 tiles. The importer's maximum size is set below it (32), so the
    # imported texture is 32x16 and the sprites' rects must still be in the source's pixels.
    w, h = 64, 32
    px = bytearray(w * h * 4)
    for y in range(h):
        for x in range(w):
            i = (y * w + x) * 4
            lx = x % 32
            border = lx < 3 or lx >= 29 or y < 3 or y >= 29
            if x < 32:
                px[i : i + 4] = bytes([230, 170, 40, 255] if border else [60, 160, 90, 255])
            else:
                px[i : i + 4] = bytes([140, 60, 200, 255] if border else [250, 240, 120, 230])
    write_png_rgba(os.path.join(TEX_DIR, "SheetBig.png"), w, h, px)


def generate_tga():
    # 16x16 uncompressed 32-bit Targa (bottom-left origin): a diagonal gradient with alpha.
    w, h = 16, 16
    header = struct.pack("<BBBHHBHHHHBB", 0, 0, 2, 0, 0, 0, 0, 0, w, h, 32, 8)
    body = bytearray()
    for y in range(h):
        for x in range(w):
            r = x * 17
            g = y * 17
            b = (x + y) * 8
            a = 255 if (x + y) % 5 else 160
            body.extend([b & 255, g & 255, r & 255, a])
    with open(os.path.join(TEX_DIR, "Gradient.tga"), "wb") as f:
        f.write(header + bytes(body))


def generate_exr():
    # 16x8 OpenEXR, uncompressed, 32-bit float RGB: values from 0 to 8, so a reader that clamps
    # to [0, 1] shows. Written by hand (the format is a header, an offset table and scanlines).
    w, h = 16, 8

    def attr(name, kind, payload):
        return name.encode() + b"\0" + kind.encode() + b"\0" + struct.pack("<i", len(payload)) + payload

    chans = b""
    for c in ("B", "G", "R"):
        chans += c.encode() + b"\0" + struct.pack("<iBBBBii", 2, 0, 0, 0, 0, 1, 1)
    chans += b"\0"
    box = struct.pack("<iiii", 0, 0, w - 1, h - 1)
    header = b"\x76\x2f\x31\x01" + struct.pack("<I", 2)
    header += attr("channels", "chlist", chans)
    header += attr("compression", "compression", b"\0")
    header += attr("dataWindow", "box2i", box)
    header += attr("displayWindow", "box2i", box)
    header += attr("lineOrder", "lineOrder", b"\0")
    header += attr("pixelAspectRatio", "float", struct.pack("<f", 1.0))
    header += attr("screenWindowCenter", "v2f", struct.pack("<ff", 0.0, 0.0))
    header += attr("screenWindowWidth", "float", struct.pack("<f", 1.0))
    header += b"\0"
    line_size = w * 3 * 4
    table_start = len(header)
    first_line = table_start + 8 * h
    offsets = b"".join(struct.pack("<Q", first_line + y * (8 + line_size)) for y in range(h))
    lines = b""
    for y in range(h):
        r = [8.0 * x / (w - 1) for x in range(w)]
        g = [8.0 * y / (h - 1)] * w
        b = [0.25 + 0.5 * ((x + y) % 2) for x in range(w)]
        row = b"".join(struct.pack("<%df" % w, *chan) for chan in (b, g, r))
        lines += struct.pack("<ii", y, len(row)) + row
    with open(os.path.join(TEX_DIR, "Sky.exr"), "wb") as f:
        f.write(header + offsets + lines)


def generate_package_pixel():
    # 8x8 PNG in the fixture's own package (tools/unity/fixture-package): a texture whose asset
    # path ("Packages/...") is not where its file lives, like one from a registry package.
    w, h = 8, 8
    px = bytearray(w * h * 4)
    for y in range(h):
        for x in range(w):
            i = (y * w + x) * 4
            px[i : i + 4] = bytes([30 * x + 10, 30 * y + 10, 200, 255])
    out_dir = os.path.join(os.path.dirname(os.path.dirname(FIXTURE)), "unity", "fixture-package", "Textures")
    os.makedirs(out_dir, exist_ok=True)
    write_png_rgba(os.path.join(out_dir, "PackagePixel.png"), w, h, px)


def generate_brick_jpeg():
    # 16x16 brick pattern via PNG -> ffmpeg JPEG (deterministic).
    w, h = 16, 16
    px = bytearray(w * h * 4)
    for y in range(h):
        for x in range(w):
            i = (y * w + x) * 4
            mortar = (y % 8 == 0) or ((x + (4 if (y // 8) % 2 else 0)) % 8 == 0)
            px[i : i + 4] = bytes([200, 195, 190, 255] if mortar else [170, 75, 55, 255])
    with tempfile.NamedTemporaryFile(suffix=".png", delete=False) as tmp:
        tmp_png = tmp.name
    try:
        write_png_rgba(tmp_png, w, h, px)
        out_jpg = os.path.join(TEX_DIR, "Brick.jpg")
        subprocess.run(
            ["ffmpeg", "-y", "-loglevel", "error", "-i", tmp_png, "-q:v", "4", out_jpg],
            check=True,
        )
    finally:
        os.unlink(tmp_png)


def generate_beep_ogg():
    # 0.2 s 440 Hz sine wave, 22050 Hz mono -> Ogg Vorbis.
    sr = 22050
    n = int(sr * 0.2)
    with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
        tmp_wav = tmp.name
    try:
        with wave.open(tmp_wav, "wb") as wf:
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(sr)
            samples = bytearray()
            for i in range(n):
                env = min(1.0, i / 200.0, (n - 1 - i) / 200.0)
                val = int(16000 * env * math.sin(2.0 * math.pi * 440.0 * i / sr))
                samples.extend(struct.pack("<h", val))
            wf.writeframes(samples)
        out_ogg = os.path.join(AUDIO_DIR, "Beep.ogg")
        subprocess.run(
            [
                "ffmpeg",
                "-y",
                "-loglevel",
                "error",
                "-i",
                tmp_wav,
                "-c:a",
                "libvorbis",
                "-q:a",
                "2",
                out_ogg,
            ],
            check=True,
        )
    finally:
        os.unlink(tmp_wav)


if __name__ == "__main__":
    import sys

    # `generate_media.py v2` writes only what export version 2 added, so the files of the first
    # fixture stay byte for byte as they are (an encoder's version can change a JPEG or an Ogg).
    only_v2 = "v2" in sys.argv[1:]
    if not only_v2:
        generate_sprite_sheet()
        generate_brick_jpeg()
        generate_beep_ogg()
    generate_big_sprite_sheet()
    generate_tga()
    generate_exr()
    generate_package_pixel()
    print("Generated the fixture's media" + (" (version 2 additions only)" if only_v2 else ""))
