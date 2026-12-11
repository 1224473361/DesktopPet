"""
把 resource-webm/favicon.ico 转成 32bpp BGRA DIB，供 Rust 端
CreateIconFromResourceEx 内嵌使用（输出 src/icon.dib）。

用法：python tools/build_icon.py
依赖：Pillow
"""
import struct
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "resource-webm" / "favicon.ico"
OUT = ROOT / "src" / "icon.dib"

im = Image.open(SRC).convert("RGBA")
w, h = im.size
px = im.load()

# BITMAPINFOHEADER: 40 字节, 32bpp, BI_RGB, biHeight = 2*h (XOR + AND mask)
header = struct.pack(
    "<IiiHHIIiiII",
    40, w, h * 2, 1, 32, 0, 0, 0, 0, 0, 0,
)
# XOR bitmap: BGRA, 自底向上
xor = bytearray()
for y in range(h - 1, -1, -1):
    for x in range(w):
        r, g, b, a = px[x, y]
        xor.extend((b, g, r, a))
# AND mask: 1bpp, 每行 4 字节对齐, 全 0（透明信息走 alpha 通道）
and_row = ((w + 31) // 32) * 4
dib = header + bytes(xor) + bytes(and_row * h)

OUT.write_bytes(dib)
print(f"生成 {OUT.name}: {len(dib)} bytes, {w}x{h}")
