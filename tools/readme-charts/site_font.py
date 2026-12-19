#!/usr/bin/env python3
"""把字形表里网页用到的字做成一份 WOFF2 像素字体（Fusion Pixel 12px 的子集）。

    python3 tools/readme-charts/site_font.py

扫 `site/` 下的 HTML、JS、CSS、生成页面的模板及内置插件卡片，从 `glyphs.json.gz` 取点阵，把每个字的
像素描成 TrueType 轮廓（一个像素 16 个单位，只有横竖边），写成
`site/fonts/bamboo-pixel.woff2`，同时写出字表 `site/fonts/subset.txt` 并复制字体许可证。
WOFF2 的 Brotli 压缩借用 Node 自带的 zlib；其余只用 Python 标准库。网页文字改了就重跑一次，
字形表里没有的字先用 `build_glyphs.py --add` 补上。

Build the site's pixel web font: a subset of Fusion Pixel 12px traced from the glyph table
into TrueType outlines and packed as WOFF2 (Brotli via Node's built-in zlib).
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

from charts import Glyphs  # noqa: E402

SITE = ROOT / "site"
FONTS = SITE / "fonts"
FAMILY = "Bamboo Pixel"
POSTSCRIPT = "BambooPixel-Regular"
VERSION = "Version 1.000"
COPYRIGHT = "Copyright (c) 2022, TakWolf (https://takwolf.com). Subset of Fusion Pixel Font 12px."
LICENSE = "This Font Software is licensed under the SIL Open Font License, Version 1.1."
LICENSE_URL = "https://openfontlicense.org"
# 一个像素 16 个单位：一个字最高十几个像素，坐标差都能用一个字节存。
UNIT = 16
# 固定的时间戳，同样的输入每次生成同样的字节。
TIMESTAMP = 3_786_825_600  # 2024-01-01，从 1904-01-01 起算的秒数


def site_text() -> str:
    """网页上可能显示出来的文字：HTML、JS、CSS 去掉注释后的全部内容。"""
    parts = []
    pages = ROOT / "tools/pages"
    sources = [path for path in SITE.rglob("*")
               if path.suffix in {".html", ".js", ".css"} and "gen" not in path.relative_to(SITE).parts]
    # Templates live outside site/. Include their UI labels, not the test
    # fixtures or bundled JS dependencies copied into the generated site.
    sources.extend(pages / name for name in (
        "build.mjs", "catalog.mjs", "catalog-check.mjs", "api.mjs", "events.mjs", "layout.mjs",
    ))
    for path in sorted(sources):
        source = path.read_text(encoding="utf-8")
        source = re.sub(r"<!--.*?-->", "", source, flags=re.S)
        source = re.sub(r"/\*.*?\*/", "", source, flags=re.S)
        source = re.sub(r"(?m)^\s*//.*$", "", source)
        parts.append(source)
    # Community submissions need no font rebuild; additional scripts fall back
    # to the browser's other fonts, just like the full Markdown documents.
    for entry in json.loads((ROOT / "plugins/catalog.json").read_text(encoding="utf-8")):
        if entry["source"].startswith("plugins/"):
            parts.append(json.dumps(entry, ensure_ascii=False))
    return "".join(parts)


def wanted_chars(text: str) -> list[str]:
    chars = {chr(c) for c in range(0x20, 0x7F)}
    chars.update(c for c in text if ord(c) > 0x7E and c not in "﻿​")
    return sorted(chars, key=ord)


# --------------------------------------------------------------------------------------
# 点阵描边
# --------------------------------------------------------------------------------------


def glyph_pixels(rows: list) -> set[tuple[int, int]]:
    pixels = set()
    for y, x, n, bits in rows:
        row = format(int(bits, 16), f"0{n}b")
        for i, bit in enumerate(row):
            if bit == "1":
                pixels.add((x + i, y))
    return pixels


def trace(pixels: set[tuple[int, int]]) -> list[list[tuple[int, int]]]:
    """把像素的并集描成闭合轮廓：外圈顺时针、内圈逆时针（y 朝上），共线的点去掉。"""
    edges: dict[tuple[int, int], list[tuple[int, int]]] = {}
    present: set[tuple[tuple[int, int], tuple[int, int]]] = set()
    for x, y in pixels:
        # 第 y 行（向下数）在 y 朝上的坐标里占 [-y-1, -y]。
        x0, x1, y0, y1 = x, x + 1, -y - 1, -y
        corners = [(x0, y0), (x0, y1), (x1, y1), (x1, y0)]
        for a, b in zip(corners, corners[1:] + corners[:1]):
            if (b, a) in present:
                present.remove((b, a))
            else:
                present.add((a, b))
    for a, b in present:
        edges.setdefault(a, []).append(b)

    def direction(a, b):
        return (b[0] - a[0], b[1] - a[1])

    contours = []
    while edges:
        start = min(edges)
        points = [start]
        current = start
        heading = None
        while True:
            options = edges[current]
            if len(options) > 1 and heading is not None:
                # 两个像素只在角上相接：优先右转，轮廓贴着当前这块走。
                hx, hy = heading
                right = (hy, -hx)
                options.sort(key=lambda b: 0 if direction(current, b) == right else 1)
            following = options.pop(0)
            if not options:
                del edges[current]
            heading = direction(current, following)
            current = following
            if current == start:
                break
            points.append(current)
        contours.append(simplify(points))
    return contours


def simplify(points: list[tuple[int, int]]) -> list[tuple[int, int]]:
    kept = []
    count = len(points)
    for i, point in enumerate(points):
        before = points[i - 1]
        after = points[(i + 1) % count]
        if (before[0] == point[0] == after[0]) or (before[1] == point[1] == after[1]):
            continue
        kept.append(point)
    return kept


# --------------------------------------------------------------------------------------
# TrueType 表
# --------------------------------------------------------------------------------------


def encode_glyph(contours: list[list[tuple[int, int]]]) -> tuple[bytes, tuple[int, int, int, int], int]:
    if not contours:
        return b"", (0, 0, 0, 0), 0
    points = [(x * UNIT, y * UNIT) for contour in contours for x, y in contour]
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    box = (min(xs), min(ys), max(xs), max(ys))
    ends = []
    total = 0
    for contour in contours:
        total += len(contour)
        ends.append(total - 1)

    flags: list[int] = []
    xdata = bytearray()
    ydata = bytearray()
    px = py = 0
    for x, y in points:
        flag = 0x01
        for delta, short, same, data in ((x - px, 0x02, 0x10, xdata), (y - py, 0x04, 0x20, ydata)):
            if delta == 0:
                flag |= same
            elif -255 <= delta <= 255:
                flag |= short
                if delta > 0:
                    flag |= same
                data.append(abs(delta))
            else:
                data += struct.pack(">h", delta)
        flags.append(flag)
        px, py = x, y

    packed = bytearray()
    i = 0
    while i < len(flags):
        run = 1
        while i + run < len(flags) and flags[i + run] == flags[i] and run < 256:
            run += 1
        if run > 1:
            packed += bytes([flags[i] | 0x08, run - 1])
        else:
            packed.append(flags[i])
        i += run

    data = struct.pack(">h4h", len(contours), *box)
    data += struct.pack(f">{len(ends)}H", *ends)
    data += struct.pack(">H", 0)
    data += bytes(packed) + bytes(xdata) + bytes(ydata)
    if len(data) % 2:
        data += b"\0"
    return data, box, total


def checksum(data: bytes) -> int:
    data = data + b"\0" * (-len(data) % 4)
    return sum(struct.unpack(f">{len(data) // 4}I", data)) & 0xFFFFFFFF


def cmap_table(mapping: list[tuple[int, int]]) -> bytes:
    segments: list[list[int]] = []
    for code, gid in mapping:
        if segments and code == segments[-1][1] + 1 and gid - code == segments[-1][2]:
            segments[-1][1] = code
        else:
            segments.append([code, code, gid - code])
    segments.append([0xFFFF, 0xFFFF, 1])
    count = len(segments)
    search = 2 ** (count.bit_length() - 1)
    body = struct.pack(">HHHH", count * 2, search * 2, search.bit_length() - 1, count * 2 - search * 2)
    body += struct.pack(f">{count}H", *(s[1] for s in segments))
    body += struct.pack(">H", 0)
    body += struct.pack(f">{count}H", *(s[0] for s in segments))
    body += struct.pack(f">{count}H", *((s[2]) & 0xFFFF for s in segments))
    body += struct.pack(f">{count}H", *([0] * count))
    subtable = struct.pack(">HHH", 4, 6 + len(body), 0) + body
    return struct.pack(">HHHHI", 0, 1, 3, 1, 12) + subtable


def name_table() -> bytes:
    records = {
        0: COPYRIGHT,
        1: FAMILY,
        2: "Regular",
        3: f"{POSTSCRIPT};{VERSION}",
        4: f"{FAMILY} Regular",
        5: VERSION,
        6: POSTSCRIPT,
        13: LICENSE,
        14: LICENSE_URL,
    }
    strings = b""
    entries = b""
    for name_id, text in records.items():
        encoded = text.encode("utf-16-be")
        entries += struct.pack(">HHHHHH", 3, 1, 0x409, name_id, len(encoded), len(strings))
        strings += encoded
    return struct.pack(">HHH", 0, len(records), 6 + 12 * len(records)) + entries + strings


def build_font(glyphs: Glyphs, chars: list[str]) -> bytes:
    ascent = glyphs.ascent * UNIT
    descent = glyphs.descent * UNIT
    units_per_em = glyphs.size * UNIT

    order: list[tuple[str | None, bytes, tuple[int, int, int, int], int, int]] = []
    order.append((None, b"", (0, 0, 0, 0), 0, glyphs.size // 2 * UNIT))
    for char in chars:
        advance, rows = glyphs.table[char]
        contours = trace(glyph_pixels(rows))
        data, box, points = encode_glyph(contours)
        order.append((char, data, box, points, advance * UNIT))

    glyf = bytearray()
    offsets = []
    for _char, data, *_ in order:
        offsets.append(len(glyf))
        glyf += data
    offsets.append(len(glyf))
    long_loca = offsets[-1] > 0x1FFFE
    if long_loca:
        loca = struct.pack(f">{len(offsets)}I", *offsets)
    else:
        loca = struct.pack(f">{len(offsets)}H", *(o // 2 for o in offsets))

    hmtx = b"".join(struct.pack(">Hh", advance, box[0]) for _c, _d, box, _p, advance in order)
    inked = [box for _c, data, box, _p, _a in order if data]
    x_min = min(b[0] for b in inked)
    y_min = min(b[1] for b in inked)
    x_max = max(b[2] for b in inked)
    y_max = max(b[3] for b in inked)
    advance_max = max(item[4] for item in order)
    min_rsb = min(item[4] - item[2][2] for item in order if item[1])
    max_points = max(item[3] for item in order)
    max_contours = max(struct.unpack(">h", item[1][:2])[0] for item in order if item[1])
    count = len(order)

    head = struct.pack(
        ">IIIIHHqqhhhhHHhhh",
        0x00010000, 0x00010000, 0, 0x5F0F3CF5, 0x0009, units_per_em,
        TIMESTAMP, TIMESTAMP, x_min, y_min, x_max, y_max, 0, 8, 2, int(long_loca), 0,
    )
    hhea = struct.pack(
        ">IhhhHhhhhhh4hhH",
        0x00010000, ascent, -descent, 0, advance_max, min(b[0] for b in inked), min_rsb, x_max,
        1, 0, 0, 0, 0, 0, 0, 0, count,
    )
    maxp = struct.pack(">IHHHHHHHHHHHHHH", 0x00010000, count, max_points, max_contours, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0)
    codes = [ord(c) for c in chars]
    average = sum(item[4] for item in order if item[1]) // max(1, len(inked))
    os2 = struct.pack(
        ">HhHHHhhhhhhhhhhh10sIIII4sHHHhhhHHIIhhHHH",
        4, average, 400, 5, 0,
        5 * UNIT, 6 * UNIT, 0, 1 * UNIT,
        5 * UNIT, 6 * UNIT, 0, 5 * UNIT,
        UNIT, 4 * UNIT, 0,
        bytes(10), 0b111, 0, 0, 0, b"NONE",
        0x00C0, min(codes), min(max(codes), 0xFFFF),
        ascent, -descent, 0, ascent, descent,
        1 | (1 << 18), 0,
        5 * UNIT, 7 * UNIT, 0, 32, 0,
    )
    post = struct.pack(">IIhhIIIII", 0x00030000, 0, -UNIT, UNIT, 0, 0, 0, 0, 0)
    mapping = [(ord(char), gid) for gid, (char, *_rest) in enumerate(order) if char is not None]
    tables = {
        b"OS/2": os2,
        b"cmap": cmap_table(mapping),
        b"glyf": bytes(glyf),
        b"head": head,
        b"hhea": hhea,
        b"hmtx": hmtx,
        b"loca": loca,
        b"maxp": maxp,
        b"name": name_table(),
        b"post": post,
    }
    return sfnt(tables)


def sfnt(tables: dict[bytes, bytes]) -> bytes:
    count = len(tables)
    search = 2 ** (count.bit_length() - 1)
    header = struct.pack(">IHHHH", 0x00010000, count, search * 16, search.bit_length() - 1, count * 16 - search * 16)
    directory = b""
    body = b""
    offset = 12 + 16 * count
    for tag in sorted(tables):
        data = tables[tag]
        directory += struct.pack(">4sIII", tag, checksum(data), offset + len(body), len(data))
        body += data + b"\0" * (-len(data) % 4)
    font = bytearray(header + directory + body)
    head_offset = struct.unpack(">I", directory[sorted(tables).index(b"head") * 16 + 8:][:4])[0]
    adjustment = (0xB1B0AFBA - checksum(bytes(font))) & 0xFFFFFFFF
    font[head_offset + 8:head_offset + 12] = struct.pack(">I", adjustment)
    return bytes(font)


# --------------------------------------------------------------------------------------
# WOFF2
# --------------------------------------------------------------------------------------

KNOWN_TAGS = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm",
    b"glyf", b"loca", b"prep",
]

NODE_BROTLI = (
    "const z=require('zlib');const c=[];process.stdin.on('data',d=>c.push(d)).on('end',()=>{"
    "const b=Buffer.concat(c);const k=z.constants;process.stdout.write(z.brotliCompressSync(b,{params:{"
    "[k.BROTLI_PARAM_MODE]:k.BROTLI_MODE_FONT,[k.BROTLI_PARAM_QUALITY]:11,[k.BROTLI_PARAM_LGWIN]:22,"
    "[k.BROTLI_PARAM_SIZE_HINT]:b.length}}))})"
)


def base128(value: int) -> bytes:
    out = [value & 0x7F]
    value >>= 7
    while value:
        out.append(0x80 | (value & 0x7F))
        value >>= 7
    return bytes(reversed(out))


def woff2(font: bytes) -> bytes:
    count = struct.unpack(">H", font[4:6])[0]
    tables = []
    for i in range(count):
        tag, _sum, offset, length = struct.unpack(">4sIII", font[12 + 16 * i:28 + 16 * i])
        tables.append((tag, font[offset:offset + length]))
    directory = b""
    stream = b""
    for tag, data in tables:
        index = KNOWN_TAGS.index(tag)
        # glyf 和 loca 用「不变换」（版本 3），其余表的版本 0 本来就是不变换。
        version = 3 if tag in (b"glyf", b"loca") else 0
        directory += bytes([index | (version << 6)]) + base128(len(data))
        stream += data
    compressed = subprocess.run(["node", "-e", NODE_BROTLI], input=stream, capture_output=True, check=True).stdout
    total_sfnt = 12 + 16 * count + sum(len(d) + (-len(d) % 4) for _t, d in tables)
    body = directory + compressed
    length = 48 + len(body)
    padded = length + (-length % 4)
    header = struct.pack(
        ">4sIIHHIIHHIIIII",
        b"wOF2", 0x00010000, padded, count, 0, total_sfnt, len(compressed), 1, 0, 0, 0, 0, 0, 0,
    )
    return header + body + b"\0" * (padded - length)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out", type=Path, default=FONTS, help="输出目录，缺省 site/fonts")
    args = parser.parse_args()

    glyphs = Glyphs()
    chars = wanted_chars(site_text())
    missing = [c for c in chars if c not in glyphs.table]
    if missing:
        print(f"字形表里缺 {len(missing)} 个字：{''.join(missing)}", file=sys.stderr)
        print("先运行 python3 tools/readme-charts/build_glyphs.py --add '<这些字>'", file=sys.stderr)
        return 1
    font = build_font(glyphs, chars)
    packed = woff2(font)
    out: Path = args.out
    out.mkdir(parents=True, exist_ok=True)
    (out / "bamboo-pixel.woff2").write_bytes(packed)
    (out / "subset.txt").write_bytes(("".join(chars) + "\n").encode("utf-8"))
    licenses = out / "licenses"
    licenses.mkdir(exist_ok=True)
    for path in sorted((HERE / "licenses").iterdir()):
        shutil.copyfile(path, licenses / path.name)
    print(f"{len(chars)} 个字，TrueType {len(font)} 字节，WOFF2 {len(packed)} 字节 → {out / 'bamboo-pixel.woff2'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
