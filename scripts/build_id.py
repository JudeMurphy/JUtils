"""Set a content-derived LC_UUID on an unsigned, thin Mach-O before signing."""

import hashlib
import struct
import sys
import uuid
from pathlib import Path

binary = Path(sys.argv[1])
data = bytearray(binary.read_bytes())
magic, _, _, _, count, size = struct.unpack_from("<6I", data)
if magic != 0xFEEDFACF or 32 + size > len(data):
    raise ValueError("expected a 64-bit Mach-O")
pos = 32
offset = None
for _ in range(count):
    cmd, length = struct.unpack_from("<II", data, pos)
    if length < 8 or pos + length > 32 + size or cmd == 0x1D:
        raise ValueError("invalid or signed executable")
    if cmd == 0x1B and length == 24:
        offset = pos + 8
    pos += length
if offset is None:
    raise ValueError("missing LC_UUID")
data[offset : offset + 16] = bytes(16)
digest = hashlib.sha256(data).digest()
data[offset : offset + 16] = uuid.UUID(bytes=digest[:16], version=4).bytes
binary.write_bytes(data)
