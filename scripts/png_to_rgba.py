#!/usr/bin/env python3
# Shared by scripts/make-vst-logo.sh and scripts/make-stev-logo.sh, the About
# tab's pre-rendered logos. Standard library only.
#
#   python3 -I scripts/png_to_rgba.py <in.png> <out.rgba>
#
# Decodes an 8-bit RGBA, non-interlaced PNG (what resvg writes) to raw RGBA.
import struct, sys, zlib

src, dst = sys.argv[1], sys.argv[2]
data = open(src, "rb").read()
assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
pos, idat = 8, b""
while pos < len(data):
    length, kind = struct.unpack(">I4s", data[pos:pos + 8])
    body = data[pos + 8:pos + 8 + length]
    if kind == b"IHDR":
        width, height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", body)
        assert (depth, color, interlace) == (8, 6, 0), "expected 8-bit RGBA, not interlaced"
    elif kind == b"IDAT":
        idat += body
    pos += 12 + length
raw, bpp, stride = zlib.decompress(idat), 4, width * 4
out, prev = bytearray(), bytearray(stride)
for y in range(height):
    start = y * (stride + 1)
    kind, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
    for x in range(stride):
        a = line[x - bpp] if x >= bpp else 0
        b = prev[x]
        c = prev[x - bpp] if x >= bpp else 0
        if kind == 1:
            line[x] = (line[x] + a) & 0xFF
        elif kind == 2:
            line[x] = (line[x] + b) & 0xFF
        elif kind == 3:
            line[x] = (line[x] + (a + b) // 2) & 0xFF
        elif kind == 4:
            p = a + b - c
            pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
            pred = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
            line[x] = (line[x] + pred) & 0xFF
    out += line
    prev = line
open(dst, "wb").write(out)
print(f"wrote {dst} ({width}x{height})")
