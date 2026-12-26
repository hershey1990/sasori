"""Draws the placeholder Sasori icon (assets/icons/sasori.ico): an accent "S" on
the base surface. Replace it once final art with confirmed rights exists."""

from pathlib import Path
import struct
import zlib

BASE = (0x0C, 0x10, 0x15, 255)
ACCENT = (0xD2, 0xF3, 0x6B, 255)
CLEAR = (0, 0, 0, 0)

# A 5x7 "S", scaled into the middle of the tile.
GLYPH = [" ### ", "#   #", "#    ", " ### ", "    #", "#   #", " ### "]


def pixels(size):
    radius = size * 0.2
    cell = max(1, int(size * 0.6 // 7))
    left, top = (size - cell * 5) // 2, (size - cell * 7) // 2
    for y in range(size):
        for x in range(size):
            dx = max(radius - x - 0.5, x + 0.5 - (size - radius), 0)
            dy = max(radius - y - 0.5, y + 0.5 - (size - radius), 0)
            if dx * dx + dy * dy > radius * radius:
                yield CLEAR
                continue
            col, row = (x - left) // cell, (y - top) // cell
            lit = 0 <= col < 5 and 0 <= row < 7 and GLYPH[row][col] == "#"
            yield ACCENT if lit else BASE


def png(size):
    data = list(pixels(size))
    raw = b"".join(b"\0" + bytes(c for p in data[y * size:(y + 1) * size] for c in p) for y in range(size))
    chunk = lambda kind, body: struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = [png(s) for s in sizes]
    offset = 6 + 16 * len(sizes)
    entries = b""
    for size, image in zip(sizes, images):
        entries += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(image), offset)
        offset += len(image)
    path = Path(__file__).resolve().parent.parent / "assets" / "icons" / "sasori.ico"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(struct.pack("<HHH", 0, 1, len(sizes)) + entries + b"".join(images))
    print(path)


if __name__ == "__main__":
    main()
