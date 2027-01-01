#!/usr/bin/env python3
"""Makes the Windows icons from the pictures the other apps use. Run it again only when Chunky changes.
Needs nothing but Python: app-windows/make_icons.py"""
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "Heavy.App" / "Assets"


def read_png(path):
    """Width, height and premultiplied RGBA rows of an 8-bit RGBA picture."""
    data, at, packed = path.read_bytes(), 8, b""
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        if kind == b"IHDR":
            width, height, depth, color, _, _, interlaced = struct.unpack(">IIBBBBB", body)
            assert (depth, color, interlaced) == (8, 6, 0), f"{path} isn't a plain 8-bit RGBA picture"
        if kind == b"IDAT":
            packed += body
        at += size + 12
    raw, stride, rows, above = zlib.decompress(packed), width * 4, [], bytearray(width * 4)
    for y in range(height):
        how, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            left, up = line[i - 4] if i > 3 else 0, above[i]
            corner = above[i - 4] if i > 3 else 0
            guess = left + up - corner
            paeth = min((left, up, corner), key=lambda v: abs(guess - v))
            line[i] = (line[i] + [0, left, up, (left + up) // 2, paeth][how]) & 255
        rows.append(line)
        above = line
    return width, height, [[(r * a / 255, g * a / 255, b * a / 255, a) for r, g, b, a in zip(*[iter(row)] * 4)] for row in rows]


def shares(source, target):
    """For each target pixel, which source pixels it covers and how much of each."""
    scale = source / target
    result = []
    for i in range(target):
        start, end, list_ = i * scale, (i + 1) * scale, []
        at = int(start)
        while at < end - 1e-9 and at < source:
            list_.append((at, (min(end, at + 1) - max(start, at)) / scale))
            at += 1
        result.append(list_)
    return result


def shrink(picture, size):
    """Fits the picture in the middle of a square."""
    width, height, rows = picture
    w, h = (size, max(1, round(size * height / width))) if width >= height else (max(1, round(size * width / height)), size)
    across = shares(width, w)
    narrow = [[[sum(row[x][c] * part for x, part in xs) for c in range(4)] for xs in across] for row in rows]
    small = [[[sum(narrow[y][x][c] * part for y, part in ys) for c in range(4)] for x in range(w)] for ys in shares(height, h)]
    clear = [0, 0, 0, 0]
    left, top = (size - w) // 2, (size - h) // 2
    return [[small[y - top][x - left] if 0 <= y - top < h and 0 <= x - left < w else clear for x in range(size)] for y in range(size)]


def write_png(pixels):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    raw = b""
    for row in pixels:
        raw += b"\0"
        for r, g, b, a in row:
            raw += bytes(round(min(255, v * 255 / a)) if a else 0 for v in (r, g, b)) + bytes([round(a)])
    size = len(pixels)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) \
        + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def write_bitmap(pixels):
    """The older form, which everything that reads icons understands."""
    size = len(pixels)
    body = b"".join(bytes(round(min(255, v * 255 / a)) if a else 0 for v in (b, g, r)) + bytes([round(a)])
                    for row in reversed(pixels) for r, g, b, a in row)
    mask = bytes((size + 31) // 32 * 4 * size)
    return struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, len(body), 0, 0, 0, 0) + body + mask


def write_icon(name, picture, sizes, change=lambda pixel: pixel):
    images = []
    for size in sizes:
        pixels = [[change(p) for p in row] for row in shrink(picture, size)]
        images.append((size, write_png(pixels) if size == 256 else write_bitmap(pixels)))
    at = 6 + 16 * len(images)
    head = struct.pack("<HHH", 0, 1, len(images))
    for size, body in images:
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(body), at)
        at += len(body)
    (OUT / name).write_bytes(head + b"".join(body for _, body in images))


def tint(shade, strength=1.0):
    """The menu bar cats are black; the taskbar needs them black or white, and faded while Heavy is off."""
    return lambda p: (shade * p[3] * strength, shade * p[3] * strength, shade * p[3] * strength, p[3] * strength)


resources = HERE.parent / "app-macos" / "Resources"
write_icon("Heavy.ico", read_png(resources / "Chunky.png"), [16, 20, 24, 32, 40, 48, 64, 256])
calm, full = (read_png(resources / f"MenuBar{name}@3x.png") for name in ("Calm", "Full"))
for shade, color in ((0, "Black"), (1, "White")):
    for name, picture, strength in (("Calm", calm, 1.0), ("Full", full, 1.0), ("Off", calm, 0.35)):
        write_icon(f"Tray{name}{color}.ico", picture, [16, 20, 24, 32, 40, 48], tint(shade, strength))
print(f"Made the icons in {OUT}")
