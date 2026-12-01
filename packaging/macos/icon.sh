#!/usr/bin/env bash
set -euo pipefail

packaging=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
sh "$packaging/extract-icon.sh" | python3 -c '
import struct
import sys

png = sys.stdin.buffer.read()
if png[:24] != bytes.fromhex("89504e470d0a1a0a0000000d494844520000010000000100"):
    sys.exit("Expected the original 256 x 256 PNG frame from app.ico.")
header = struct.pack(">4sI4sI", b"icns", len(png) + 16, b"ic08", len(png) + 8)
sys.stdout.buffer.write(header + png)
'
