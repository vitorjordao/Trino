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
    generate_sprite_sheet()
    generate_brick_jpeg()
    generate_beep_ogg()
    print("Generated SpriteSheet.png, Brick.jpg, Beep.ogg")
