# -*- coding: utf-8 -*-
"""预解码 WebM -> RGBA 帧 -> zlib 压缩 -> 生成 src/assets.bin（供 Rust include_bytes! 内嵌）。

用法：
    python tools/build_assets.py

原理：桌面宠物动画种类固定、体积要小，运行时不需要通用 VP9 解码器。
开发期用 ffmpeg 把选中的 WebM 解码成 RGBA 帧序列并压缩，运行时纯 Rust 解压+渲染，
彻底去掉 87MB 的 ffmpeg.exe 外挂，实现真正单文件 exe。
"""
from __future__ import annotations

import io
import os
import struct
import subprocess
import sys
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BUNDLED_FFMPEG = os.path.join(ROOT, "target", "release", "ffmpeg.exe")
IDLE = os.path.join(ROOT, "resource-webm", "idle")
CLICK = os.path.join(ROOT, "resource-webm", "click")
OUT = os.path.join(ROOT, "src", "assets.bin")

def _find_ffmpeg() -> str:
    """优先项目内 ffmpeg，其次系统 PATH。"""
    if os.path.isfile(BUNDLED_FFMPEG):
        return BUNDLED_FFMPEG
    from shutil import which
    found = which("ffmpeg")
    if found:
        return found
    return BUNDLED_FFMPEG

FFMPEG = _find_ffmpeg()

W, H, FPS = 282, 320, 12
FRAME_INTERVAL_MS = round(1000 / FPS)

# exe 只内置 1 段待机 + 1 段点击作为兜底，其余动画由用户在设置里选目录运行时加载。
IDLE_FILES = ["default.webm"]
CLICK_FILES = ["click.webm"]

MAGIC = b"DPET"
VERSION = 1
KIND_IDLE = 0
KIND_CLICK = 1


def decode_rgba(path: str) -> bytes:
    """用 ffmpeg 解码为 W x H RGBA 原始帧序列（直通 alpha）。"""
    cmd = [
        FFMPEG, "-v", "error", "-c:v", "libvpx-vp9", "-i", path,
        "-vf", f"scale={W}:{H},fps={FPS},format=rgba",
        "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1",
    ]
    r = subprocess.run(cmd, capture_output=True)
    if r.returncode != 0:
        raise RuntimeError(f"ffmpeg 失败: {path}\n{r.stderr.decode('utf-8', 'replace')[:300]}")
    frame = W * H * 4
    if len(r.stdout) < frame or len(r.stdout) % frame != 0:
        raise RuntimeError(f"帧数据异常: {path} 得到 {len(r.stdout)} 字节")
    return r.stdout


def put_anim(buf: bytearray, kind: int, name: str, rgba: bytes) -> None:
    """每帧单独压缩：避开 miniz_oxide 解压大块数据时的扩容问题，且切换/随机访问更快。"""
    frame = W * H * 4
    count = len(rgba) // frame
    nb = name.encode("utf-8")
    buf.extend(struct.pack("<I", kind))
    buf.extend(struct.pack("<I", len(nb)))
    buf.extend(nb)
    buf.extend(struct.pack("<IIII", W, H, FRAME_INTERVAL_MS, count))
    total = 0
    for i in range(count):
        comp = zlib.compress(rgba[i * frame:(i + 1) * frame], 9)
        buf.extend(struct.pack("<I", len(comp)))
        buf.extend(comp)
        total += len(comp)
    print(f"  [{kind}] {name:46} {count:3}帧  {total//1024:5}KB")


def main() -> int:
    if not os.path.isfile(FFMPEG):
        print(f"找不到 ffmpeg: {FFMPEG}", file=sys.stderr)
        return 1

    out = bytearray()
    out.extend(MAGIC)
    out.extend(struct.pack("<II", VERSION, len(IDLE_FILES) + len(CLICK_FILES)))

    print("解码待机动画:")
    for f in IDLE_FILES:
        rgba = decode_rgba(os.path.join(IDLE, f))
        put_anim(out, KIND_IDLE, f, rgba)

    print("解码点击动画:")
    for f in CLICK_FILES:
        rgba = decode_rgba(os.path.join(CLICK, f))
        put_anim(out, KIND_CLICK, f, rgba)

    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "wb") as fp:
        fp.write(out)
    print(f"\n已生成 {OUT}: {len(out)/1024/1024:.2f}MB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
