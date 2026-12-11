# -*- coding: utf-8 -*-
"""POC: 解析 WebM EBML，提取主 VP9 帧 + alpha VP9 帧(BlockAdditions/BlockMore)，
分别封装成 IVF，验证 alpha 帧是独立可解码的 VP9 灰度帧。仅开发期使用。"""
import os
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "resource-webm", "idle", "default.webm")
OUTDIR = os.path.join(ROOT, "target", "_alpha_poc")


def read_vint(d, p):
    b = d[p]
    if b == 0:
        raise ValueError("invalid vint")
    length, flag = 1, 0x80
    while length <= 8 and not (b & flag):
        flag >>= 1
        length += 1
    if length > 8:
        raise ValueError("vint too long")
    value = b & (flag - 1)
    for i in range(1, length):
        value = (value << 8) | d[p + i]
    return value, length, (1 << (7 * length)) - 1


def read_id(d, p):
    b = d[p]
    if b == 0:
        raise ValueError("invalid id")
    length, flag = 1, 0x80
    while length <= 4 and not (b & flag):
        flag >>= 1
        length += 1
    return int.from_bytes(d[p:p + length], "big"), length


def parse_elems(d, start, end):
    p, out = start, []
    while p < end:
        try:
            eid, il = read_id(d, p)
            size, sl, unknown = read_vint(d, p + il)
            ds = p + il + sl
            if size == unknown:
                size = end - ds
            if ds + size > end or size < 0:
                break
            out.append((eid, ds, size))
            p = ds + size
        except (ValueError, IndexError):
            break
    return out


def ivf(path, frames, w, h, fps=12):
    with open(path, "wb") as f:
        f.write(b"DKIF" + struct.pack("<HH", 0, 32) + b"VP90")
        f.write(struct.pack("<HH", w, h))
        f.write(struct.pack("<II", fps, 1))
        f.write(struct.pack("<I", len(frames)) + b"\0" * 4)
        for i, fr in enumerate(frames):
            f.write(struct.pack("<I", len(fr)) + struct.pack("<Q", i) + fr)


def main():
    d = open(SRC, "rb").read()
    os.makedirs(OUTDIR, exist_ok=True)
    top = parse_elems(d, 0, len(d))
    sp, ss = next((p, s) for e, p, s in top if e == 0x18538067)
    ch = parse_elems(d, sp, sp + ss)
    tp, ts = next((p, s) for e, p, s in ch if e == 0x1654AE6B)
    te = next((p, s) for e, p, s in parse_elems(d, tp, tp + ts) if e == 0xAE)
    vp, vs = next((p, s) for e, p, s in parse_elems(d, te[0], te[0] + te[1]) if e == 0xE0)
    video = {e: d[p:p + s] for e, p, s in parse_elems(d, vp, vp + vs)}
    print("Video 元素:", {hex(k): v.hex() for k, v in video.items()})
    alpha_mode = video.get(0x53C0, b"\x00")[0]
    w = int.from_bytes(video[0xB0], "big")
    h = int.from_bytes(video[0xBA], "big")
    print(f"AlphaMode={alpha_mode}  尺寸={w}x{h}")
    clusters = [(p, s) for e, p, s in ch if e == 0x1F43B675]

    main_frames, alpha_frames = [], []
    for cp, cs in clusters:
        for e, p, s in parse_elems(d, cp, cp + cs):
            if e != 0xA0:  # BlockGroup
                continue
            bg = parse_elems(d, p, p + s)
            for e2, p2, s2 in bg:
                if e2 == 0xA1:  # Block (主帧)
                    blk = d[p2:p2 + s2]
                    _, tvl, _ = read_vint(blk, 0)
                    main_frames.append(blk[tvl + 3:])
                elif e2 == 0x75A1:  # BlockAdditions
                    for e3, p3, s3 in parse_elems(d, p2, p2 + s2):
                        if e3 == 0xA6:  # BlockMore
                            bm = parse_elems(d, p3, p3 + s3)
                            data_el = next(((e4, p4, s4) for e4, p4, s4 in bm if e4 == 0xA5), None)
                            if data_el:
                                _, ds, dl = data_el
                                # BlockAddID 在 0xEE 元素里；0xA5 内容直接是 VP9 alpha 帧数据
                                alpha_frames.append(d[ds:ds + dl])
    print("main frames:", len(main_frames), "sizes:", [len(x) for x in main_frames[:5]])
    print("alpha frames:", len(alpha_frames), "sizes:", [len(x) for x in alpha_frames[:5]])
    if main_frames:
        ivf(os.path.join(OUTDIR, "main.ivf"), main_frames, w, h, 12)
    if alpha_frames:
        ivf(os.path.join(OUTDIR, "alpha.ivf"), alpha_frames, w, h, 12)
    print("输出目录:", OUTDIR)
    return 0


if __name__ == "__main__":
    sys.exit(main())
