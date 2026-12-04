#!/usr/bin/env python3
"""Writes a Windows icon (.ico) holding one PNG picture, as Windows Vista and later read them:

    python3 -I packaging/windows/ico.py crates/szn-daemon/ui/icon.png sazanami.ico
"""

import struct
import sys

png = open(sys.argv[1], "rb").read()
if png[:8] != b"\x89PNG\r\n\x1a\n" or png[12:16] != b"IHDR":
    sys.exit(f"{sys.argv[1]}: not a PNG")
w, h = struct.unpack(">II", png[16:24])
if w > 256 or h > 256:
    sys.exit(f"{sys.argv[1]}: {w}x{h}, more than 256 pixels")
# ICONDIR (reserved, type 1 = icon, one image), then ICONDIRENTRY (0 means 256; colours 0; planes 1; 32 bits; size;
# offset of the picture, after the 6 + 16 bytes of headers).
head = struct.pack("<HHH", 0, 1, 1) + struct.pack("<BBBBHHII", w % 256, h % 256, 0, 0, 1, 32, len(png), 6 + 16)
with open(sys.argv[2], "wb") as f:
    f.write(head + png)
