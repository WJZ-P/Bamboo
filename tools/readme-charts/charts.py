#!/usr/bin/env python3
"""README 和项目网页用的图，一条命令全部重新生成。只用 Python 标准库。

    python3 tools/readme-charts/charts.py

会做这些事：

1. 读 `docs/bench/bamboo-internal.json`（Bamboo 自己优化前后的实测，每项带出处），
   画 `assets/readme/internal-*.svg` 和 `assets/readme/plugin-*.svg`。
2. 画架构图 `assets/readme/architecture-*.svg`，以及标志、字标和几枚像素图标
   （都取自桌面 APP 自绘的像素画 `apps/desktop/src/art/`）。
3. 数一遍仓库：测试函数、对拍子命令、手写 Rust 行数，写 `docs/bench/project-stats.json`。
4. `docs/bench/results.json`（和 Paper、Folia 的同机实测）存在时，画 `assets/readme/vs-*.svg`，
   并把图和中位数表写进 README.md / README.en.md 里 `readme-charts:vs` 标记之间；
   不存在时那里只写一句「还在测」，不画任何图、不放任何数字。
5. 把 `docs/bench/*.json` 和 `assets/readme/` 拷进 `site/data/`、`site/gen/` 供本地预览网页
   （这两个目录不提交，部署时由 `.github/workflows/pages.yml` 同样拷贝）。

`results.json` 的格式（网页 `site/main.js` 读同一份）：

    {
      "generated": "2026-12-20",
      "machine": {"model": "...", "cpu": "...", "cores": 14, "memory_gib": 48, "os": "..."},
      "servers": {"bamboo": {"version": "<提交号>"}, "paper": {"version": "..."}, "folia": {"version": "..."}},
      "scenarios": [{
        "id": "spread", "title_zh": "...", "title_en": "...", "notes_zh": "...", "notes_en": "...",
        "metrics": [{
          "id": "tps", "title_zh": "...", "title_en": "...", "unit": "tick/s",
          "better": "higher",          # 或 "lower"
          "median": {"bamboo": 20.0, "paper": 12.5, "folia": null},   # null 表示没测
          "runs": {"bamboo": [20.0, 19.9], "paper": [12.0, 12.5], "folia": []}
        }]
      }]
    }

每张图出 `-zh` / `-en` 两种语言、`-light` / `-dark` 两种配色，README 用 `<picture>` 按
GitHub 的主题选。图里的文字用 Fusion Pixel 12px 的点阵（`glyphs.json.gz`）画成方块，
不依赖任何字体；字形表里没有的字退回系统字体并打印警告。

参数：
    --results PATH    换一份 results.json（测试用）
    --out DIR         图写到别的目录（测试用），同时不改 README、不同步网页、不写统计
    --no-readme       不改 README
    --no-site         不同步网页目录

Generate every README / website chart with one command, standard library only.
"""

from __future__ import annotations

import argparse
import gzip
import json
import math
import re
import shutil
import subprocess
import sys
from pathlib import Path
from xml.sax.saxutils import escape

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ASSETS = ROOT / "assets/readme"
BENCH = ROOT / "docs/bench"
PIXELS = ROOT / "apps/desktop/src/art/pixels.ts"
WORDMARK = ROOT / "apps/desktop/src/art/wordmark.ts"
REPO = "https://github.com/WJZ-P/Bamboo"

LANGS = ("zh", "en")
THEMES = ("light", "dark")

# --------------------------------------------------------------------------------------
# 配色。取自桌面 APP 的 theme.ts：墨色打底，竹子绿是主色，红石红表示变差，金色、青色点缀。
# 浅色是游戏里箱子界面那种浅灰面板，深色是 APP 的「屏幕」面板。
# --------------------------------------------------------------------------------------

PALETTE = {
    "light": {
        "bg": "#c6c6c6",
        "bevel_light": "#ffffff",
        "bevel_dark": "#555555",
        "outline": "#000000",
        "well": "#b4b4b4",
        "well_light": "#e0e0e0",
        "well_dark": "#8b8b8b",
        "text": "#1e1e22",
        "dim": "#3c3c44",
        "faint": "#55555c",
        "grid": "#a2a2a2",
        "axis": "#6f6f6f",
        "box": "#d6d6d6",
    },
    "dark": {
        "bg": "#12131b",
        "bevel_light": "#2b2d38",
        "bevel_dark": "#050609",
        "outline": "#000000",
        "well": "#0b0c12",
        "well_light": "#1f212b",
        "well_dark": "#000000",
        "text": "#f6f6f2",
        "dim": "#c4c7d2",
        "faint": "#9a9eae",
        "grid": "#23252f",
        "axis": "#4a4d5c",
        "box": "#1a1c26",
    },
}

# (面色, 亮边, 暗边)
SERIES = {
    "rank_first": ("#74c84a", "#9ce777", "#438429"),
    "rank_second": ("#ffcf32", "#ffe77c", "#b58512"),
    "rank_third": ("#ef6256", "#ff9589", "#aa3328"),
    "bamboo": ("#3f8f27", "#84d455", "#1d4f12"),
    "paper": ("#3b6fc4", "#82acef", "#1f3f78"),
    "folia": ("#c8901c", "#ffd83d", "#7a5410"),
    "stone": ("#6f6f6f", "#a9a9a9", "#3d3d3d"),
    "redstone": ("#b3271d", "#f0695b", "#5a100b"),
    "diamond": ("#1f9aa6", "#5fe3e8", "#0f5a62"),
    "violet": ("#6a3fc0", "#b48cff", "#3a2070"),
}
SERVER_NAMES = {"bamboo": "Bamboo", "paper": "Paper", "folia": "Folia"}
SERVER_ORDER = ("bamboo", "paper", "folia")

# --------------------------------------------------------------------------------------
# 点阵字
# --------------------------------------------------------------------------------------


class Glyphs:
    def __init__(self, path: Path = HERE / "glyphs.json.gz"):
        payload = json.loads(gzip.decompress(path.read_bytes()))
        self.size = payload["size"]
        self.table = payload["glyphs"]
        top = bottom = 0
        for advance, rows in self.table.values():
            for y, _x, _n, _bits in rows:
                top = min(top, y)
                bottom = max(bottom, y)
        # 从基线往上的高度和往下的深度（像素）。
        self.ascent = -top
        self.descent = bottom + 1
        self.missing: set[str] = set()

    def advance(self, char: str) -> int:
        glyph = self.table.get(char)
        if glyph is None:
            return self.size if ord(char) > 0x2E80 else self.size // 2
        return glyph[0]

    def width(self, text: str) -> int:
        return sum(self.advance(c) for c in text)

    def path(self, char: str) -> str:
        runs: dict[tuple[int, int], set[int]] = {}
        for y, x, n, bits in self.table[char][1]:
            row = format(int(bits, 16), f"0{n}b")
            start = None
            for i, bit in enumerate(row + "0"):
                if bit == "1" and start is None:
                    start = i
                elif bit == "0" and start is not None:
                    runs.setdefault((x + start, i - start), set()).add(y)
                    start = None
        return runs_to_path(runs)


def runs_to_path(runs: dict[tuple[int, int], set[int]]) -> str:
    """把 {(x, 宽): {行}} 里上下相邻、起点和宽度都相同的横条合成矩形，写成一条路径。"""
    parts = []
    for (x, width), rows in sorted(runs.items(), key=lambda item: (min(item[1]), item[0])):
        ordered = sorted(rows)
        start = previous = ordered[0]
        for y in ordered[1:] + [None]:
            if y is not None and y == previous + 1:
                previous = y
                continue
            parts.append(f"M{x} {start}h{width}v{previous - start + 1}h-{width}z")
            if y is not None:
                start = previous = y
    return "".join(parts)


def pixels_to_paths(colors: list[list[str | None]]) -> str:
    """一张像素图（每格一个颜色或 None）按颜色合成路径。"""
    by_color: dict[str, dict[tuple[int, int], set[int]]] = {}
    for y, row in enumerate(colors):
        x = 0
        while x < len(row):
            color = row[x]
            end = x
            while end < len(row) and row[end] == color:
                end += 1
            if color:
                by_color.setdefault(color, {}).setdefault((x, end - x), set()).add(y)
            x = end
    return "".join(f'<path fill="{color}" d="{runs_to_path(runs)}"/>' for color, runs in by_color.items())


def wrap(glyphs: Glyphs, text: str, width: int) -> list[str]:
    """按像素宽度折行：中文任意处可断，拉丁文在空格处断。"""
    lines: list[str] = []
    for paragraph in text.split("\n"):
        tokens = re.findall(r"[A-Za-z0-9.,:;%()/+\-×→≈µ'_#@&*=<>\[\]\"]+\s*|\s+|.", paragraph)
        line = ""
        for token in tokens:
            if glyphs.width(line + token.rstrip()) <= width:
                line += token
            else:
                if line.strip():
                    lines.append(line.rstrip())
                line = token.lstrip()
        if line.strip():
            lines.append(line.rstrip())
    return lines


# --------------------------------------------------------------------------------------
# SVG
# --------------------------------------------------------------------------------------


def fmt(value: float) -> str:
    text = f"{value:.2f}".rstrip("0").rstrip(".")
    return "0" if text == "-0" else text


class Svg:
    def __init__(self, glyphs: Glyphs, width: int, theme: str):
        self.glyphs = glyphs
        self.width = width
        self.height = 0
        self.theme = theme
        self.colors = PALETTE[theme]
        self.parts: list[str] = []
        self.used: dict[str, str] = {}

    # 基本图元 -------------------------------------------------------------------------

    def rect(self, x: float, y: float, w: float, h: float, fill: str, extra: str = "") -> None:
        if w <= 0 or h <= 0:
            return
        self.parts.append(f'<rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(w)}" height="{fmt(h)}" fill="{fill}"{extra}/>')

    def notched(self, x: float, y: float, w: float, h: float, fill: str, notch: int = 2) -> None:
        """四角各缺一个像素的矩形，像游戏界面的窗框。"""
        self.rect(x + notch, y, w - 2 * notch, h, fill)
        self.rect(x, y + notch, notch, h - 2 * notch, fill)
        self.rect(x + w - notch, y + notch, notch, h - 2 * notch, fill)

    def bevel(self, x, y, w, h, face, light, dark, edge=2) -> None:
        self.rect(x, y, w, h, face)
        self.rect(x, y, w - edge, edge, light)
        self.rect(x, y, edge, h - edge, light)
        self.rect(x + edge, y + h - edge, w - edge, edge, dark)
        self.rect(x + w - edge, y + edge, edge, h - edge, dark)

    def block(self, x, y, w, h, series: str, outline=True) -> None:
        """柱子：黑描边、面色、上亮下暗。"""
        face, light, dark = SERIES[series]
        if outline:
            self.rect(x - 2, y - 2, w + 4, h + 4, self.colors["outline"])
        if w < 4:
            self.rect(x, y, w, h, face)
            return
        self.rect(x, y, w, h, face)
        self.rect(x, y, w, 2, light)
        self.rect(x, y + h - 2, w, 2, dark)
        self.rect(x + w - 2, y + 2, 2, h - 4, dark)

    def panel(self, x, y, w, h) -> None:
        c = self.colors
        self.notched(x, y, w, h, c["outline"], 2)
        self.bevel(x + 2, y + 2, w - 4, h - 4, c["bg"], c["bevel_light"], c["bevel_dark"], 2)

    def well(self, x, y, w, h) -> None:
        """往下凹的一块：左上暗、右下亮。"""
        c = self.colors
        self.bevel(x, y, w, h, c["well"], c["well_dark"], c["well_light"], 2)

    def hline(self, x1, x2, y, color, thickness=2, dash: int = 0) -> None:
        if dash:
            middle = y + thickness / 2
            self.parts.append(
                f'<path d="M{fmt(x1)} {fmt(middle)}H{fmt(x2)}" stroke="{color}" stroke-width="{thickness}" stroke-dasharray="{dash} {dash}"/>'
            )
        else:
            self.rect(x1, y, x2 - x1, thickness, color)

    def vline(self, x, y1, y2, color, thickness=2, dash: int = 0) -> None:
        if dash:
            middle = x + thickness / 2
            self.parts.append(
                f'<path d="M{fmt(middle)} {fmt(y1)}V{fmt(y2)}" stroke="{color}" stroke-width="{thickness}" stroke-dasharray="{dash} {dash}"/>'
            )
        else:
            self.rect(x, y1, thickness, y2 - y1, color)

    def arrow_head(self, x, y, direction, color, size=8) -> None:
        """像素箭头，(x, y) 是箭尖。"""
        for i in range(0, size, 2):
            span = i + 2
            if direction == "down":
                self.rect(x - span / 2 - 1 + 1, y - i - 2, span, 2, color)
            elif direction == "up":
                self.rect(x - span / 2, y + i, span, 2, color)
            elif direction == "right":
                self.rect(x - i - 2, y - span / 2, 2, span, color)
            elif direction == "left":
                self.rect(x + i, y - span / 2, 2, span, color)

    def icon(self, name: str, x: float, y: float, scale: int) -> None:
        self.parts.append(f'<g transform="translate({fmt(x)} {fmt(y)}) scale({scale})">{pixels_to_paths(icon_colors(name))}</g>')

    # 文字 -----------------------------------------------------------------------------

    def text_width(self, text: str, scale: int = 2) -> int:
        return self.glyphs.width(text) * scale

    def text(self, x: float, top: float, text: str, scale: int = 2, color: str | None = None, anchor: str = "start") -> int:
        """以文字顶端 `top` 定位，返回宽度。"""
        color = color or self.colors["text"]
        width = self.text_width(text, scale)
        if anchor == "middle":
            x -= width / 2
        elif anchor == "end":
            x -= width
        x = round(x / scale) * scale
        baseline = top + self.glyphs.ascent * scale
        pieces = []
        cursor = 0
        for char in text:
            if char == " ":
                cursor += self.glyphs.advance(char)
                continue
            if char in self.glyphs.table:
                gid = self.used.setdefault(char, f"g{ord(char):x}")
                pieces.append(f'<use href="#{gid}" x="{cursor}"/>')
            else:
                self.glyphs.missing.add(char)
                pieces.append(
                    f'<text x="{cursor}" y="0" font-size="{self.glyphs.size}" '
                    f'font-family="PingFang SC,Microsoft YaHei,Noto Sans CJK SC,sans-serif">{escape(char)}</text>'
                )
            cursor += self.glyphs.advance(char)
        self.parts.append(
            f'<g transform="translate({fmt(x)} {fmt(baseline)}) scale({scale})" fill="{color}">' + "".join(pieces) + "</g>"
        )
        return width

    def line_height(self, scale: int = 2) -> int:
        return (self.glyphs.ascent + self.glyphs.descent + 2) * scale

    def paragraph(self, x, top, text, width, scale=1, color=None) -> float:
        """折行写一段，返回下一行的顶端。"""
        for line in wrap(self.glyphs, text, width // scale):
            self.text(x, top, line, scale, color)
            top += self.line_height(scale)
        return top

    # 输出 -----------------------------------------------------------------------------

    def render(self, title: str, description: str) -> str:
        defs = "".join(
            f'<path id="{gid}" d="{self.glyphs.path(char)}"/>' for char, gid in sorted(self.used.items(), key=lambda i: i[1])
        )
        height = math.ceil(self.height)
        # 坐标全是整数，原尺寸显示本来就清楚。不加 crispEdges：README 和网页把图缩小显示时，
        # crispEdges 会让一像素宽的笔画（比如「一」）整条消失，抗锯齿至少还留得下一道灰线。
        return (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {self.width} {height}" width="{self.width}" '
            f'height="{height}" role="img" aria-labelledby="t d">'
            f'<title id="t">{escape(title)}</title><desc id="d">{escape(description)}</desc>'
            f"<defs>{defs}</defs>" + "".join(self.parts) + "</svg>\n"
        )


# --------------------------------------------------------------------------------------
# 桌面 APP 的像素画
# --------------------------------------------------------------------------------------

_PIXELS: dict | None = None


def _load_pixels() -> dict:
    global _PIXELS
    if _PIXELS is None:
        source = PIXELS.read_text(encoding="utf-8")
        palette = dict(re.findall(r'^\s+([A-Za-z]): "(#[0-9a-fA-F]{6})",', source, re.M))
        items = {}
        block = source[source.index("export const ITEMS") :]
        for name, body in re.findall(r"^  (\w+): \[\n(.*?)^  \],", block, re.S | re.M):
            items[name] = re.findall(r'"([^"]+)"', body)
        _PIXELS = {"palette": palette, "items": items}
    return _PIXELS


def pixel_palette() -> dict:
    return _load_pixels()["palette"]


def pixel_items() -> dict:
    return _load_pixels()["items"]


def icon_colors(name: str) -> list[list[str | None]]:
    palette = pixel_palette()
    return [[None if char in ".#" else palette[char] for char in row] for row in pixel_items()[name]]


def icon_svg(name: str, scale: int = 1) -> str:
    size = len(pixel_items()[name])
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size * scale}" height="{size * scale}" '
        f'shape-rendering="crispEdges">' + pixels_to_paths(icon_colors(name)) + "</svg>\n"
    )


def wordmark_svg() -> str:
    """照 `wordmark.ts` 的画法出 SVG：5×7 点阵字母，每点一小块竹绿方块，带厚度和黑描边。"""
    source = WORDMARK.read_text(encoding="utf-8")
    letters = {k: re.findall(r'"([.#]+)"', v) for k, v in re.findall(r"^\s+([A-Z]): \[(.*?)\],", source, re.M)}
    face_rows = re.findall(r'"(#[0-9a-f]{6})"', re.search(r"const FACE = \[(.*?)\];", source).group(1))
    cell, gap, depth, rows, columns = 5, 5, 3, 7, 5
    text = "BAMBOO"
    width = len(text) * columns * cell + (len(text) - 1) * gap + depth + 2
    height = rows * cell + depth + 2
    layer = [[0] * width for _ in range(height)]
    row_of = [[0] * width for _ in range(height)]
    for index, letter in enumerate(text):
        left = 1 + index * (columns * cell + gap)
        for gy, line in enumerate(letters[letter]):
            for gx, mark in enumerate(line):
                if mark != "#":
                    continue
                for y in range(cell):
                    for x in range(cell):
                        px, py = left + gx * cell + x, 1 + gy * cell + y
                        layer[py][px] = 1
                        row_of[py][px] = gy
    face = [r[:] for r in layer]
    for y in range(height):
        for x in range(width):
            if face[y][x] == 1:
                continue
            for step in range(1, depth + 1):
                if x - step >= 0 and y - step >= 0 and face[y - step][x - step] == 1:
                    layer[y][x] = 2
                    break
    solid = [r[:] for r in layer]

    def filled(x, y):
        return 0 <= x < width and 0 <= y < height and solid[y][x] != 0

    for y in range(height):
        for x in range(width):
            if solid[y][x] == 0 and (filled(x - 1, y) or filled(x + 1, y) or filled(x, y - 1) or filled(x, y + 1)):
                layer[y][x] = 3

    def at(x, y):
        return 0 if x < 0 or y < 0 or x >= width or y >= height else layer[y][x]

    colors = [[None] * width for _ in range(height)]
    for y in range(height):
        for x in range(width):
            kind = layer[y][x]
            if kind == 0:
                continue
            color = "#06140a"
            if kind == 2:
                color = "#1f5a14" if at(x - 1, y) == 1 or at(x - 1, y - 1) == 1 else "#174a0f"
            elif kind == 1:
                gy = row_of[y][x]
                color = face_rows[gy]
                if at(x, y - 1) != 1:
                    color = "#e2fbb0"
                elif at(x - 1, y) != 1:
                    color = "#c4f08a"
                elif at(x, y + 1) != 1 or at(x + 1, y) != 1:
                    color = "#35781f"
                elif gy in (2, 5) and (y - 1) % cell == 0:
                    color = "#3f8f27"
            colors[y][x] = color
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width * 3}" height="{height * 3}" '
        f'shape-rendering="crispEdges" role="img" aria-label="BAMBOO">' + pixels_to_paths(colors) + "</svg>\n"
    )


# --------------------------------------------------------------------------------------
# 文字
# --------------------------------------------------------------------------------------

TEXT = {
    "zh": {
        "internal_title": "Bamboo 自己的优化：改前 → 改后",
        "internal_axis": "改后是改前的几倍好（对数刻度，范围取下限）",
        "plugin_title": "插件监听实体事件，不再拖慢实体阶段",
        "source": "出处",
        "data": "数据",
        "arch_title": "按岛并行：每份可变状态同一时刻只有一个所有者",
        "vs_overview_title": "Bamboo 对 Paper、Folia：每项指标差几倍",
        "vs_overview_axis": "← Bamboo 落后|Bamboo 领先 →",
        "vs_against": "对 {name}",
        "higher": "越高越好",
        "lower": "越低越好",
        "missing": "未测",
        "runs_note": "竖线是各轮的最小到最大，柱长是中位数",
        "machine": "机器",
        "median": "中位数",
        "pending": "和 Paper、Folia 的同机对比还在测量，结果落地后由 `python3 tools/readme-charts/charts.py` 生成到这里，测量方法和每轮原始数字随结果一起写在 `docs/benchmarks.md`。",
        "table_scenario": "场景",
        "table_metric": "指标",
        "details": "每个场景的详细图",
        "bench_setup": "线程数对齐：Paper / Folia 的区块工作线程 13 条、Folia 的 tick 线程 7 条，和 Bamboo 缺省一样；Java 堆初始 1 GB、上限 10 GB、不预触；每个场景 3 轮取中位数；假玩家和服务端在同一台机器上",
        "memory_note": "常驻内存三家用同一方法量。Java 两家的堆初始 1 GB、上限 10 GB、不预触：G1 会让堆长大、攒一批垃圾再回收，空出来的内存也不急着还给系统；堆上限设小一点，Java 的常驻内存会更小，GC 更频繁，这次没有量",
        "heap_note": "只有 Java 有：GC 后还在用的堆，用来看 Java 两家的常驻内存里有多少是实际要用的",
        "no_heap": "没有 Java 堆",
        "overview_memory": "常驻内存三家同一方法量；Java 两家 GC 后在用的堆：200 人时 6.6–6.9 GB，比 Bamboo 的常驻 5,571 MiB 还多，3000 只家畜时约 0.5 GB",
        "all_medians": "全部指标的中位数",
        "main_table": "线程数对齐、Java 堆初始 1 GB 上限 10 GB 不预触，每个场景 3 轮取中位数。「—」表示没有这一项：Bamboo 没有 Java 堆。",
        "appendix_summary": "附录：开箱线程数下的旧结果",
        "machine_line": "{cpu}，{cores} 核（{p} 个性能核 + {e} 个能效核），{mem} GB 内存，{os}",
    },
    "en": {
        "internal_title": "Bamboo's own optimizations: before → after",
        "internal_axis": "Times better after than before (log scale, lower bound of ranges)",
        "plugin_title": "Plugins listening to entity events no longer slow the entity phase",
        "source": "Source",
        "data": "Data",
        "arch_title": "Island parallelism: every piece of mutable state has one owner at a time",
        "vs_overview_title": "Bamboo vs Paper and Folia: ratio per metric",
        "vs_overview_axis": "← Bamboo behind|Bamboo ahead →",
        "vs_against": "vs {name}",
        "higher": "higher is better",
        "lower": "lower is better",
        "missing": "not measured",
        "runs_note": "Whiskers span the runs (min to max); bars are medians",
        "machine": "Machine",
        "median": "median",
        "pending": "The same-machine comparison with Paper and Folia is still being measured. Once the results land, `python3 tools/readme-charts/charts.py` renders the charts here; the method and the raw numbers of every run land with them in `docs/benchmarks.md`.",
        "table_scenario": "Scenario",
        "table_metric": "Metric",
        "details": "Detailed chart per scenario",
        "bench_setup": "Threads matched: Paper / Folia run 13 chunk workers and Folia 7 tick threads, Bamboo's defaults; Java heap starts at 1 GB, capped at 10 GB, not pre-touched; median of 3 runs per scenario; bots on the same machine",
        "memory_note": "Resident memory is measured the same way for all three. The Java heap starts at 1 GB, capped at 10 GB, not pre-touched: G1 lets it grow and collects garbage in batches, and is slow to hand freed memory back; a lower cap would shrink Java's footprint and collect more often, which was not measured",
        "heap_note": "Java only: heap still in use after GC, showing how much of the Java footprint is actually needed",
        "no_heap": "no Java heap",
        "overview_memory": "Resident memory is measured the same way for all three; Java heap in use after GC: 6.6–6.9 GB at 200 players, more than Bamboo's 5,571 MiB footprint, about 0.5 GB with 3000 animals",
        "all_medians": "Medians of every metric",
        "main_table": "Threads matched, Java heap 1 GB initial, 10 GB cap, not pre-touched; median of 3 runs per scenario. \"—\" means the metric does not apply: Bamboo has no Java heap.",
        "appendix_summary": "Appendix: older results with out-of-the-box thread counts",
        "machine_line": "{cpu}, {cores} cores ({p} performance + {e} efficiency), {mem} GB, {os}",
    },
}

W = 880
PAD = 28

# 总览图挑的指标：(场景 id, 指标 id, 中文标签, 英文标签)。领先的几项和落后的几项都放：
# 跑图 TPS 旁边就是跑图送区块，200 人 TPS 旁边就是命令往返。
OVERVIEW_PICKS = [
    ("startup-idle", "join_secs", "冷启动到能进服", "Cold start until joinable"),
    ("startup-idle", "idle_cpu", "空载 CPU", "Idle CPU"),
    ("startup-idle", "idle_memory", "空载常驻内存", "Idle resident memory"),
    ("explore-20", "tps", "20 人跑图：TPS", "20 exploring: TPS"),
    ("explore-20", "chunks_per_sec", "20 人跑图：每秒送达区块", "20 exploring: chunks/s"),
    ("spread-100", "tps", "100 人分散：TPS", "100 spread out: TPS"),
    ("spread-200", "tps", "200 人分散：TPS", "200 spread out: TPS"),
    ("spread-200", "command_rtt_p99", "200 人分散：命令往返 p99", "200 spread out: command p99"),
    ("spread-200", "memory", "200 人分散：常驻内存", "200 spread out: resident memory"),
    ("spread-50", "cpu", "50 人分散：CPU", "50 spread out: CPU"),
    ("spread-100", "cpu", "100 人分散：CPU", "100 spread out: CPU"),
    ("entities-1000", "command_rtt_p99", "1000 只家畜：命令往返 p99", "1000 farm animals: command p99"),
    ("entities-3000", "memory", "3000 只家畜：常驻内存", "3000 farm animals: resident memory"),
]

# 常驻内存：三家同一方法量。GC 后的堆：只有 Java 有，Bamboo 一栏是 null。
RESIDENT_MEMORY_METRICS = {"memory", "memory_at_join", "idle_memory"}
HEAP_METRICS = {"heap_after_gc", "idle_heap_after_gc"}


UNITS_ZH = {"% of one core": "% 单核"}


def unit_text(unit: str, lang: str) -> str:
    return UNITS_ZH.get(unit, unit) if lang == "zh" else unit


def appendix_scenarios(results: dict) -> list[dict]:
    return list((results.get("appendix_out_of_box") or {}).get("scenarios", []))


def is_resident_memory(metric: dict) -> bool:
    return metric.get("id") in RESIDENT_MEMORY_METRICS


def is_heap(metric: dict) -> bool:
    return metric.get("id") in HEAP_METRICS


def machine_text(results: dict, lang: str) -> str:
    machine = results.get("machine", {})
    if machine.get("performance_cores") and machine.get("efficiency_cores") and machine.get("cpu"):
        return TEXT[lang]["machine_line"].format(
            cpu=machine["cpu"],
            cores=machine.get("cores", ""),
            p=machine["performance_cores"],
            e=machine["efficiency_cores"],
            mem=machine.get("memory_gib", "?"),
            os=machine.get("os", ""),
        )
    line = ", ".join(str(machine[k]) for k in ("model", "cpu", "os") if machine.get(k))
    if machine.get("cores"):
        line += f", {machine['cores']} cores" if lang == "en" else f"，{machine['cores']} 核"
    if machine.get("memory_gib"):
        line += f", {machine['memory_gib']} GiB" if lang == "en" else f"，{machine['memory_gib']} GiB 内存"
    return line


def bench_footer(results: dict, lang: str, extra: list[str]) -> list[str]:
    t = TEXT[lang]
    machine_line = machine_text(results, lang)
    versions = ", ".join(
        f"{SERVER_NAMES[s]} {results.get('servers', {}).get(s, {}).get('version', '')}".strip() for s in SERVER_ORDER
    )
    lines = [f"{t['machine']}: {machine_line}" if machine_line else "", t["bench_setup"], *extra, versions]
    lines.append(f"{t['data']}: docs/bench/results.json · docs/benchmarks.md")
    return [line for line in lines if line]


def header(svg: Svg, title: str, subtitle: str | None = None) -> float:
    top = PAD + 4
    svg.icon("bamboo", PAD + 4, top - 4, 32 // len(pixel_items()["bamboo"]))
    # 标题放不下一行就按像素宽度折行，不能画出面板。
    for line in wrap(svg.glyphs, title, (W - 2 * PAD - 56) // 2):
        svg.text(PAD + 48, top, line, 2)
        top += svg.line_height(2) + 4
    if subtitle:
        top = svg.paragraph(PAD + 4, top, subtitle, W - 2 * PAD - 8, 1, svg.colors["dim"])
    return top + 12


def footer(svg: Svg, top: float, lines: list[str]) -> float:
    for line in lines:
        top = svg.paragraph(PAD + 4, top, line, W - 2 * PAD - 8, 1, svg.colors["faint"])
    return top


def nice_log_ticks(maximum: float) -> list[float]:
    ticks = [1.0]
    for decade in (1, 10, 100, 1000, 10000):
        for step in (2, 5, 10):
            value = float(decade * step)
            ticks.append(value)
            if value >= maximum:
                return sorted(set(ticks))
    return ticks


def tick_label(value: float) -> str:
    return (f"{value:g}" if value >= 1 else f"1/{1 / value:g}") + "×"


# --------------------------------------------------------------------------------------
# 图：Bamboo 自己的优化
# --------------------------------------------------------------------------------------


def chart_internal(glyphs: Glyphs, data: dict, lang: str, theme: str) -> str:
    t = TEXT[lang]
    svg = Svg(glyphs, W, theme)
    items = sorted(data["items"], key=lambda i: -i["speedup"])
    label_width = max(svg.text_width(i[f"title_{lang}"], 2) for i in items)
    bar_left = PAD + 12 + max(label_width, 300) + 20
    bar_right = W - PAD - 96
    ticks = nice_log_ticks(max(i["speedup"] for i in items))
    top_value = ticks[-1]

    def x_of(value: float) -> float:
        return bar_left + (bar_right - bar_left) * math.log(max(value, 1)) / math.log(top_value)

    top = header(svg, t["internal_title"], data.get(f"conditions_{lang}"))
    rows_top = top
    row_height = 58
    plot_bottom = rows_top + row_height * len(items)
    for value in ticks:
        x = x_of(value)
        svg.vline(round(x / 2) * 2, rows_top - 6, plot_bottom, svg.colors["grid"], 2, 4)
    for index, item in enumerate(items):
        y = rows_top + index * row_height
        svg.text(PAD + 12, y + 4, item[f"title_{lang}"], 2)
        svg.text(PAD + 12, y + 34, f"{item['before']} → {item['after']}", 1, svg.colors["dim"])
        bar_end = max(x_of(item["speedup"]), bar_left + 6)
        bar_width = round((bar_end - bar_left) / 2) * 2
        svg.block(bar_left, y + 6, bar_width, 22, "bamboo")
        svg.text(bar_left + bar_width + 10, y + 6, item["speedup_text"], 2)
    axis_top = plot_bottom + 4
    svg.hline(bar_left, bar_right + 2, axis_top, svg.colors["axis"])
    for value in ticks:
        svg.text(x_of(value), axis_top + 8, tick_label(value), 1, svg.colors["faint"], "middle")
    top = axis_top + 30
    top = svg.paragraph(bar_left, top, t["internal_axis"], int(W - PAD - 8 - bar_left), 1, svg.colors["dim"]) + 10
    sources = sorted({i["source"].split("#")[0] for i in items})
    top = footer(svg, top, [f"{t['source']}: " + ", ".join(sources)])
    svg.height = top + PAD
    panel = Svg(glyphs, W, theme)
    panel.panel(0, 0, W, svg.height)
    svg.parts = panel.parts + svg.parts
    description = "; ".join(f"{i[f'title_{lang}']}: {i['before']} → {i['after']} ({i['speedup_text']})" for i in items)
    return svg.render(t["internal_title"], description)


def rank_series(scores, better="higher"):
    """Competition ranks for rounded display values, matching site/rank.js."""
    colors = ("rank_first", "rank_second", "rank_third")
    def rank(value):
        if value is None:
            return None
        ahead = sum((other < value if better == "lower" else other > value)
                    for other in scores if other is not None)
        return colors[min(ahead, 2)]
    return [rank(value) for value in scores]


def chart_plugin(glyphs: Glyphs, data: dict, lang: str, theme: str) -> str:
    t = TEXT[lang]
    plugin = data["plugin"]
    svg = Svg(glyphs, W, theme)
    top = header(svg, plugin[f"title_{lang}"], plugin[f"detail_{lang}"])
    svg.text(PAD + 12, top, plugin[f"metric_{lang}"], 1, svg.colors["dim"])
    top += svg.line_height(1) + 10
    maximum = max(b["value"] for b in plugin["bars"])
    scale_top = math.ceil(maximum)
    left = PAD + 12
    right = W - PAD - 110
    series = rank_series([round(bar["value"], 2) for bar in plugin["bars"]], "lower")
    plot_top = top
    for value in range(0, scale_top + 1):
        x = left + (right - left) * value / scale_top
        svg.vline(round(x / 2) * 2, plot_top, plot_top + 62 * len(plugin["bars"]), svg.colors["grid"], 2, 4)
    for bar, color in zip(plugin["bars"], series):
        svg.text(left, top, bar[f"label_{lang}"], 2)
        top += svg.line_height(2) + 2
        width = max(round((right - left) * bar["value"] / scale_top / 2) * 2, 4)
        svg.block(left, top, width, 18, color)
        svg.text(left + width + 10, top + 2, f"{bar['value']:.2f} ms", 1)
        top += 34
    svg.hline(left, right + 2, top, svg.colors["axis"])
    for value in range(0, scale_top + 1):
        x = left + (right - left) * value / scale_top
        svg.text(x, top + 8, f"{value} ms" if value == scale_top else str(value), 1, svg.colors["faint"], "middle")
    top += 34
    top = footer(svg, top, [f"{t['source']}: {plugin['source']}"])
    svg.height = top + PAD
    panel = Svg(glyphs, W, theme)
    panel.panel(0, 0, W, svg.height)
    svg.parts = panel.parts + svg.parts
    description = "; ".join(f"{b[f'label_{lang}']}: {b['value']:.2f} ms" for b in plugin["bars"])
    return svg.render(plugin[f"title_{lang}"], description)


# --------------------------------------------------------------------------------------
# 图：架构
# --------------------------------------------------------------------------------------

ARCH = {
    "zh": {
        "conn": ("连接任务", "tokio 异步，每名玩家一个：协议阶段、编解码、心跳、登录准入"),
        "master": ("主控", "全局状态：时间天气、规则、计分板、数据包、插件调度、区块票、跨维度转移、存盘"),
        "island": ("岛", ["区块、方块实体", "玩家、实体", "光照、随机源"]),
        "islands_note": "相距远的玩家分成不同的岛，由岛线程并行推进；岛内实体再分批并行",
        "director": ("Director", ["每个维度一个", "票的传播", "区块加载流水线"]),
        "pool": ("计算池", "生成、解析、编码"),
        "files": ("文件线程", "Anvil 读写"),
        "in_out": "入站请求 / 出站数据",
        "dispatch": "派出 / 交回",
        "lend": "借出 / 召回",
        "deliver": "交付区块",
        "players": "玩家",
        "source": "出处：docs/design.md",
    },
    "en": {
        "conn": ("Connections", "tokio tasks, one per player: protocol states, codecs, keep-alive, login"),
        "master": ("Master", "Global state: time, weather, rules, scoreboard, datapacks, plugin scheduling, tickets, transfers, saving"),
        "island": ("Island", ["chunks, block", "entities, players", "mobs, light, RNG"]),
        "islands_note": "Far-apart players split into separate islands that island threads advance in parallel; entities inside run in parallel batches",
        "director": ("Director", ["one per dimension", "ticket propagation", "chunk load pipeline"]),
        "pool": ("Compute pool", "generate, parse, encode"),
        "files": ("File thread", "Anvil I/O"),
        "in_out": "requests in / packets out",
        "dispatch": "dispatch / return",
        "lend": "lend / recall",
        "deliver": "deliver chunks",
        "players": "Players",
        "source": "Source: docs/design.md",
    },
}


def arch_box(svg: Svg, x, y, w, h, series: str, title: str, icon: str | None) -> None:
    face, light, dark = SERIES[series]
    c = svg.colors
    svg.notched(x, y, w, h, c["outline"], 2)
    svg.bevel(x + 2, y + 2, w - 4, h - 4, c["box"], c["bevel_light"], c["bevel_dark"], 2)
    # 标题条用系列色。
    svg.bevel(x + 2, y + 2, w - 4, 30, face, light, dark, 2)
    room = w - 20
    if icon and svg.text_width(title, 2) + 24 <= room:
        svg.icon(icon, x + 10, y + 9, 1)
        svg.text(x + 34, y + 6, title, 2, "#ffffff")
    elif svg.text_width(title, 2) <= room:
        svg.text(x + 12, y + 6, title, 2, "#ffffff")
    else:
        svg.text(x + 12, y + 12, title, 1, "#ffffff")


def chart_architecture(glyphs: Glyphs, lang: str, theme: str) -> str:
    t = ARCH[lang]
    svg = Svg(glyphs, W, theme)
    c = svg.colors
    top = header(svg, TEXT[lang]["arch_title"])
    inner = W - 2 * PAD - 24
    left = PAD + 12

    # 玩家
    players_w = 120
    svg.notched(left, top, players_w, 34, c["outline"])
    svg.bevel(left + 2, top + 2, players_w - 4, 30, c["box"], c["bevel_light"], c["bevel_dark"])
    svg.text(left + players_w / 2, top + 8, t["players"], 2, c["text"], "middle")
    # 连接
    conn_x = left + players_w + 48
    conn_w = left + inner - conn_x
    arch_box(svg, conn_x, top, conn_w, 74, "stone", t["conn"][0], "signal")
    svg.paragraph(conn_x + 12, top + 42, t["conn"][1], conn_w - 24, 1, c["dim"])
    svg.hline(left + players_w + 4, conn_x - 10, top + 16, c["axis"])
    svg.arrow_head(conn_x - 4, top + 17, "right", c["axis"])
    svg.arrow_head(left + players_w + 4, top + 17, "left", c["axis"])
    top += 74
    # 连接 → 主控
    mid = left + inner / 2
    svg.vline(mid, top + 6, top + 44, c["axis"])
    svg.arrow_head(mid + 1, top + 50, "down", c["axis"])
    svg.text(mid + 14, top + 16, t["in_out"], 1, c["faint"])
    top += 52
    arch_box(svg, left, top, inner, 74, "folia", t["master"][0], "clock")
    svg.paragraph(left + 12, top + 42, t["master"][1], inner - 24, 1, c["dim"])
    top += 74
    # 主控 → 岛 / Director
    islands_w = round(inner * 0.5 / 2) * 2
    director_x = left + islands_w + 104
    director_w = left + inner - director_x
    island_mid = left + islands_w / 2
    director_mid = director_x + director_w / 2
    for x, label in ((island_mid, t["dispatch"]), (director_mid, t["lend"])):
        svg.vline(round(x / 2) * 2, top + 6, top + 44, c["axis"])
        svg.arrow_head(round(x / 2) * 2 + 1, top + 50, "down", c["axis"])
        svg.arrow_head(round(x / 2) * 2 + 1, top + 4, "up", c["axis"])
        svg.text(round(x / 2) * 2 + 14, top + 18, label, 1, c["faint"])
    top += 52
    gap = 12
    island_w = (islands_w - 2 * gap) // 3
    box_h = 122
    names = ["1", "2", "N"]
    for i in range(3):
        x = left + i * (island_w + gap)
        arch_box(svg, x, top, island_w, box_h, "bamboo", f"{t['island'][0]} {names[i]}", "sapling")
        line_top = top + 42
        for line in t["island"][1]:
            svg.text(x + 12, line_top, line, 1, c["dim"])
            line_top += svg.line_height(1) + 2
    arch_box(svg, director_x, top, director_w, box_h, "paper", t["director"][0], "relay")
    line_top = top + 42
    for line in t["director"][1]:
        svg.text(director_x + 12, line_top, line, 1, c["dim"])
        line_top += svg.line_height(1) + 2
    # Director ↔ 岛：交付区块
    arrow_y = top + box_h / 2 + 8
    svg.hline(left + islands_w + 8, director_x - 8, arrow_y, c["axis"])
    svg.arrow_head(left + islands_w + 6, arrow_y + 1, "left", c["axis"])
    svg.text((left + islands_w + director_x) / 2, arrow_y - 20, t["deliver"], 1, c["faint"], "middle")
    top += box_h + 8
    svg.paragraph(left, top + 4, t["islands_note"], int(islands_w), 1, c["dim"])
    # Director → 计算池、文件线程：先下到一条横线，再分两路。
    pool_x = left + islands_w + 24
    half = round((left + inner - pool_x - gap) / 4) * 2
    bus_y = top + 12
    pool_mid = round((pool_x + half / 2) / 2) * 2
    files_mid = round((pool_x + half + gap + (left + inner - pool_x - half - gap) / 2) / 2) * 2
    svg.vline(round(director_mid / 2) * 2, top - 6, bus_y, c["axis"])
    svg.hline(pool_mid, files_mid + 2, bus_y, c["axis"])
    for x in (pool_mid, files_mid):
        svg.vline(x, bus_y, top + 34, c["axis"])
        svg.arrow_head(x + 1, top + 40, "down", c["axis"])
    top += 42
    arch_box(svg, pool_x, top, half, 78, "violet", t["pool"][0], "chip")
    svg.paragraph(pool_x + 12, top + 42, t["pool"][1], int(half - 24), 1, c["dim"])
    arch_box(svg, pool_x + half + gap, top, left + inner - pool_x - half - gap, 78, "diamond", t["files"][0], "folder")
    svg.paragraph(pool_x + half + gap + 12, top + 42, t["files"][1], int(half - 24), 1, c["dim"])
    top += 78 + 16
    top = footer(svg, top, [t["source"]])
    svg.height = top + PAD
    panel = Svg(glyphs, W, theme)
    panel.panel(0, 0, W, svg.height)
    svg.parts = panel.parts + svg.parts
    description = " → ".join([t["players"], t["conn"][0], t["master"][0], t["island"][0], t["director"][0], t["pool"][0], t["files"][0]])
    return svg.render(TEXT[lang]["arch_title"], description)


# --------------------------------------------------------------------------------------
# 图：和 Paper、Folia 的同机实测
# --------------------------------------------------------------------------------------


def metric_value(metric: dict, server: str) -> float | None:
    value = (metric.get("median") or {}).get(server)
    if value is None or not isinstance(value, (int, float)) or isinstance(value, bool) or math.isnan(value):
        return None
    return float(value)


def metric_runs(metric: dict, server: str) -> list[float]:
    runs = (metric.get("runs") or {}).get(server) or []
    return [float(v) for v in runs if isinstance(v, (int, float)) and not isinstance(v, bool)]


def format_number(value: float) -> str:
    magnitude = abs(value)
    if magnitude >= 1000:
        return f"{value:,.0f}"
    if magnitude >= 100:
        return f"{value:.0f}"
    if magnitude >= 10:
        return f"{value:.1f}"
    return f"{value:.2f}"


def advantage(metric: dict, server: str) -> float | None:
    """Bamboo 比对方好几倍（大于 1 是 Bamboo 好）。"""
    ours = metric_value(metric, "bamboo")
    theirs = metric_value(metric, server)
    if ours is None or theirs is None or ours <= 0 or theirs <= 0:
        return None
    return ours / theirs if metric.get("better", "higher") == "higher" else theirs / ours


def chart_scenario(glyphs: Glyphs, results: dict, scenario: dict, lang: str, theme: str) -> str:
    t = TEXT[lang]
    svg = Svg(glyphs, W, theme)
    c = svg.colors
    top = header(svg, scenario.get(f"title_{lang}") or scenario["id"], scenario.get(f"notes_{lang}"))
    left = PAD + 12
    name_width = max(svg.text_width(n, 2) for n in SERVER_NAMES.values()) + 16
    bar_left = left + name_width
    bar_right = W - PAD - 150
    description = []
    for metric in scenario.get("metrics", []):
        title = metric.get(f"title_{lang}") or metric["id"]
        unit = unit_text(metric.get("unit", ""), lang)
        better = t["higher"] if metric.get("better", "higher") == "higher" else t["lower"]
        svg.text(left, top, title, 2)
        svg.text(left + svg.text_width(title, 2) + 12, top + 10, f"{unit} · {better}" if unit else better, 1, c["dim"])
        top += svg.line_height(2) + 6
        note = t["memory_note"] if is_resident_memory(metric) else t["heap_note"] if is_heap(metric) else None
        if note:
            top = svg.paragraph(left, top, note, W - PAD - 12 - left, 1, c["dim"]) + 6
        values = [metric_value(metric, s) for s in SERVER_ORDER]
        runs = {s: metric_runs(metric, s) for s in SERVER_ORDER}
        maximum = max([v for v in values if v is not None] + [x for r in runs.values() for x in r] + [0])
        maximum = maximum * 1.08 if maximum > 0 else 1
        scores = [float(format_number(v).replace(",", "")) if v is not None else None for v in values]
        for server, value, color in zip(SERVER_ORDER, values, rank_series(scores, metric.get("better"))):
            svg.text(left, top + 2, SERVER_NAMES[server], 2, c["text"])
            if value is None:
                missing = t["no_heap"] if is_heap(metric) and server == "bamboo" else t["missing"]
                svg.text(bar_left, top + 6, missing, 1, c["faint"])
                description.append(f"{title} {SERVER_NAMES[server]}: {missing}")
            else:
                width = max(round((bar_right - bar_left) * max(value, 0) / maximum / 2) * 2, 2)
                svg.block(bar_left, top + 2, width, 20, color)
                run_values = runs[server]
                if len(run_values) > 1:
                    low = bar_left + (bar_right - bar_left) * min(run_values) / maximum
                    high = bar_left + (bar_right - bar_left) * max(run_values) / maximum
                    svg.hline(round(low / 2) * 2, max(round(high / 2) * 2, round(low / 2) * 2 + 2), top + 11, c["text"], 2)
                    svg.vline(round(low / 2) * 2, top + 5, top + 19, c["text"])
                    svg.vline(round(high / 2) * 2, top + 5, top + 19, c["text"])
                end = max(bar_left + width, bar_left + (bar_right - bar_left) * max(run_values or [0]) / maximum)
                svg.text(end + 12, top + 6, f"{format_number(value)} {unit}".strip(), 1)
                description.append(f"{title} {SERVER_NAMES[server]}: {format_number(value)} {unit}")
            top += 30
        top += 14
    top = footer(svg, top, [t["runs_note"], *bench_footer(results, lang, [])])
    svg.height = top + PAD
    panel = Svg(glyphs, W, theme)
    panel.panel(0, 0, W, svg.height)
    svg.parts = panel.parts + svg.parts
    return svg.render(scenario.get(f"title_{lang}") or scenario["id"], "; ".join(description))


def chart_overview(glyphs: Glyphs, results: dict, lang: str, theme: str) -> str | None:
    t = TEXT[lang]
    picked = []
    by_id = {scenario["id"]: scenario for scenario in results.get("scenarios", [])}
    for scenario_id, metric_id, label_zh, label_en in OVERVIEW_PICKS:
        metric = next((m for m in by_id.get(scenario_id, {}).get("metrics", []) if m.get("id") == metric_id), None)
        if metric is not None:
            picked.append((label_zh if lang == "zh" else label_en, metric))
    if not picked:  # 数据里没有挑好的指标（例如测试数据），就放主结果里除 Java 堆以外的全部指标
        for scenario in results.get("scenarios", []):
            for metric in scenario.get("metrics", []):
                if not is_heap(metric):
                    title = f"{scenario.get(f'title_{lang}') or scenario['id']} · {metric.get(f'title_{lang}') or metric['id']}"
                    picked.append((title, metric))
    rows = []
    for label, metric in picked:
        ratios = {s: advantage(metric, s) for s in ("paper", "folia")}
        if any(r is not None for r in ratios.values()):
            rows.append((label, metric, ratios))
    if not rows:
        return None
    svg = Svg(glyphs, W, theme)
    c = svg.colors
    top = header(svg, t["vs_overview_title"])
    left = PAD + 12
    label_width = 330
    against_width = max(svg.text_width(t["vs_against"].format(name=n), 1) for n in ("Paper", "Folia")) + 12
    bar_left = left + label_width + against_width
    bar_right = W - PAD - 70
    center = round((bar_left + bar_right) / 4) * 2
    span = 3.0  # 1/8× 到 8×

    def x_of(ratio: float) -> float:
        value = max(-span, min(span, math.log2(ratio)))
        return center + (bar_right - center) * value / span

    plot_top = top
    row_height = 58
    plot_bottom = plot_top + row_height * len(rows)
    for power in range(-int(span), int(span) + 1):
        x = round(x_of(2.0**power) / 2) * 2
        svg.vline(x, plot_top - 4, plot_bottom, c["axis"] if power == 0 else c["grid"], 2, 0 if power == 0 else 4)
    description = []
    for row_label, metric, ratios in rows:
        scenario_title, metric_title = row_label, ""
        lines = wrap(glyphs, row_label, label_width // 1)
        line_top = top + 4
        for line in lines[:3]:
            svg.text(left, line_top, line, 1)
            line_top += svg.line_height(1)
        for index, server in enumerate(("paper", "folia")):
            y = top + 4 + index * 24
            svg.text(left + label_width, y + 2, t["vs_against"].format(name=SERVER_NAMES[server]), 1, c["dim"])
            ratio = ratios[server]
            if ratio is None:
                svg.text(center + 10, y + 2, t["missing"], 1, c["faint"])
                description.append(f"{scenario_title} {t['vs_against'].format(name=SERVER_NAMES[server])}: {t['missing']}")
                continue
            x = x_of(ratio)
            start, end = (center, x) if x >= center else (x, center)
            width = max(round((end - start) / 2) * 2, 2)
            svg.block(round(start / 2) * 2, y, width, 14, "bamboo" if ratio >= 1 else "redstone")
            label = f"{ratio:.2f}×" if ratio < 10 else f"{ratio:.0f}×"
            if ratio >= 1:
                svg.text(round(start / 2) * 2 + width + 8, y + 2, label, 1)
            elif round(start / 2) * 2 - 8 - svg.text_width(label, 1) < bar_left:
                svg.text(center + 8, y + 2, label, 1)  # 左边放不下就写在 1× 线右边
            else:
                svg.text(round(start / 2) * 2 - 8, y + 2, label, 1, c["text"], "end")
            description.append(f"{scenario_title} {t['vs_against'].format(name=SERVER_NAMES[server])}: {label}")
        top += row_height
    svg.hline(bar_left - 4, bar_right + 2, plot_bottom, c["axis"])
    for power in range(-int(span), int(span) + 1):
        svg.text(x_of(2.0**power), plot_bottom + 8, tick_label(2.0**power), 1, c["faint"], "middle")
    top = plot_bottom + 28
    behind, ahead = t["vs_overview_axis"].split("|")
    svg.text(center - 12, top, behind, 1, c["dim"], "end")
    svg.text(center + 12, top, ahead, 1, c["dim"])
    top += svg.line_height(1) + 12
    top = footer(svg, top, bench_footer(results, lang, [t["overview_memory"]]))
    svg.height = top + PAD
    panel = Svg(glyphs, W, theme)
    panel.panel(0, 0, W, svg.height)
    svg.parts = panel.parts + svg.parts
    return svg.render(t["vs_overview_title"], "; ".join(description))


# --------------------------------------------------------------------------------------
# 徽章
# --------------------------------------------------------------------------------------


def badge_svg(glyphs: Glyphs, label: str, value: str, series: str) -> str:
    """像素风徽章：左边深灰写名字，右边系列色写值，黑描边、缺角。"""
    svg = Svg(glyphs, 0, "dark")
    pad = 6
    label_w = glyphs.width(label) + 2 * pad
    value_w = glyphs.width(value) + 2 * pad
    width = label_w + value_w + 4
    height = 22
    svg.width = width
    svg.notched(0, 0, width, height, "#000000", 2)
    svg.bevel(2, 2, label_w, height - 4, "#3d3d3d", "#5f5f68", "#26262b", 2)
    face, light, dark = SERIES[series]
    svg.bevel(2 + label_w, 2, value_w, height - 4, face, light, dark, 2)
    top = (height - glyphs.ascent - 1) / 2
    svg.text(2 + pad, round(top), label, 1, "#ffffff")
    svg.text(2 + label_w + pad, round(top), value, 1, "#ffffff")
    svg.height = height
    return svg.render(f"{label}: {value}", f"{label}: {value}")


def badges(stats: dict) -> dict[str, str]:
    return {
        "minecraft": ("Minecraft", "Java 26.3", "bamboo"),
        "protocol": ("protocol", "777", "stone"),
        "rust": ("Rust", "1.96+", "folia"),
        "license": ("license", "AGPL-3.0", "paper"),
        # 完整验证（2026-12-15）实跑 cargo test 通过 7719 个；徽章写实跑数的下取整，不写源码里的属性个数。
        "tests": ("tests", "7700+", "bamboo"),
        "oracles": ("vanilla oracles", f"{stats['oracle_subcommands']}", "diamond"),
    }


# --------------------------------------------------------------------------------------
# README 里的对比图位
# --------------------------------------------------------------------------------------

MARK_START = "<!-- readme-charts:vs:start -->"
MARK_END = "<!-- readme-charts:vs:end -->"


def picture(name: str, lang: str, alt: str) -> str:
    return (
        "<picture>\n"
        f'  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/{name}-{lang}-dark.svg">\n'
        f'  <img src="assets/readme/{name}-{lang}-light.svg" alt="{escape(alt)}" width="100%">\n'
        "</picture>"
    )


def vs_section(results: dict | None, lang: str, chart_names: list[str]) -> str:
    t = TEXT[lang]
    if results is None:
        return t["pending"]
    blocks = []
    if "stress" in results:
        from performance import highlights
        return highlights(results, results["stress"], lang)
    if "vs-overview" in chart_names:
        blocks.append(picture("vs-overview", lang, t["vs_overview_title"]))

    def median_table(scenarios: list[dict]) -> str:
        header_cells = [t["table_scenario"], t["table_metric"]] + [SERVER_NAMES[s] for s in SERVER_ORDER]
        table = ["| " + " | ".join(header_cells) + " |", "|" + "---|" * 2 + "---:|" * 3]
        for scenario in scenarios:
            for metric in scenario.get("metrics", []):
                table.append(median_row(scenario, metric))
        return "\n".join(table)

    def median_row(scenario: dict, metric: dict) -> str:
        unit = unit_text(metric.get("unit", ""), lang)
        better = "↑" if metric.get("better", "higher") == "higher" else "↓"
        cells = [scenario.get(f"title_{lang}") or scenario["id"], f"{metric.get(f'title_{lang}') or metric['id']}（{unit} {better}）" if lang == "zh" else f"{metric.get(f'title_{lang}') or metric['id']} ({unit} {better})"]
        values = {s: metric_value(metric, s) for s in SERVER_ORDER}
        present = [v for v in values.values() if v is not None]
        best = (max(present) if metric.get("better", "higher") == "higher" else min(present)) if present else None
        shown = {format_number(v) for v in present}
        # 显示出来一样的不加粗（20.0 对 20.0）；GC 后的堆只有 Java 两家，不评高下
        bold = best is not None and len(shown) > 1 and not is_heap(metric)
        for server in SERVER_ORDER:
            value = values[server]
            if value is None:
                cells.append("—")
            else:
                text = format_number(value)
                cells.append(f"**{text}**" if bold and text == format_number(best) else text)
        return "| " + " | ".join(cells) + " |"

    medians = [f"<details>\n<summary>{t['all_medians']}</summary>\n", t["main_table"], "", median_table(results.get("scenarios", [])), ""]
    medians += [t["memory_note"] + ("。" if lang == "zh" else "."), "", "</details>"]
    blocks.append("\n".join(medians))
    details = [f"<details>\n<summary>{t['details']}</summary>\n"]
    for scenario in results.get("scenarios", []):
        name = f"vs-{scenario['id']}"
        if name in chart_names:
            details.append(picture(name, lang, scenario.get(f"title_{lang}") or scenario["id"]) + "\n")
    details.append("</details>")
    blocks.append("\n".join(details))
    return "\n\n".join(blocks)


def update_readme(path: Path, lang: str, results: dict | None, chart_names: list[str]) -> bool:
    if not path.exists():
        return False
    text = path.read_text(encoding="utf-8")
    if MARK_START not in text or MARK_END not in text:
        print(f"警告：{path.name} 里没有 {MARK_START} 标记，跳过", file=sys.stderr)
        return False
    before, rest = text.split(MARK_START, 1)
    _, after = rest.split(MARK_END, 1)
    new = before + MARK_START + "\n\n" + vs_section(results, lang, chart_names) + "\n\n" + MARK_END + after
    if new != text:
        path.write_text(new, encoding="utf-8")
        return True
    return False


# --------------------------------------------------------------------------------------
# 仓库统计
# --------------------------------------------------------------------------------------

NOT_ORACLES = {
    "generate": "从官方服务端生成版本数据",
    "extract": "用上次的报告重新导出数据",
    "core-registries": "导出核心注册表",
    "gamerules": "列出游戏规则",
    "wg-perf": "世界生成计时",
    "world-dir": "查看存档目录",
    "world-block": "查看存档里的一个方块",
    "chunk-dump": "导出一个区块",
    "seed-world": "准备测试用的世界",
}


def project_stats() -> dict:
    files = subprocess.run(["git", "ls-files", "*.rs"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.split()
    tests = 0
    lines = 0
    for name in files:
        text = (ROOT / name).read_text(encoding="utf-8", errors="replace")
        tests += len(re.findall(r"^\s*#\[(?:tokio::)?test\b", text, re.M))
        if "/generated/" not in name:
            lines += text.count("\n")
    main = (ROOT / "tools/mc-bamboo-vanilla/src/main.rs").read_text(encoding="utf-8")
    match_block = main[main.index("match args[..] {") :]
    commands = sorted(set(re.findall(r'^\s+\["([a-z0-9-]+)"', match_block, re.M)))
    oracles = [c for c in commands if c not in NOT_ORACLES]
    crates = sorted(p.parent.name for p in (ROOT / "crates").glob("*/Cargo.toml"))
    return {
        "about_zh": "由 tools/readme-charts/charts.py 数出来的仓库规模。测试数是 Rust 源码里 #[test] 和 #[tokio::test] 的个数；对拍子命令是 tools/mc-bamboo-vanilla 里调官方代码比对结果的子命令，不含 not_oracles 列出的辅助命令；代码行数是 git 跟踪的 .rs 文件行数，不含 generated/ 目录里由官方数据生成的文件。",
        "about_en": "Repository size counted by tools/readme-charts/charts.py. Tests are #[test] and #[tokio::test] attributes in Rust sources; oracle subcommands are tools/mc-bamboo-vanilla subcommands that check results against vanilla code, excluding the helpers in not_oracles; lines are tracked .rs lines, excluding files generated from vanilla data under generated/.",
        "tests": tests,
        "oracle_subcommands": len(oracles),
        "oracles": oracles,
        "not_oracles": NOT_ORACLES,
        "rust_lines": lines,
        "crates": len(crates),
    }


# --------------------------------------------------------------------------------------
# 入口
# --------------------------------------------------------------------------------------

ICONS = ("bamboo", "relay", "bolt", "shield", "chip", "plugin", "gem", "terminal", "sapling", "clock", "scroll", "gear", "signal", "memory", "folder", "link")


def write(path: Path, content: str, written: list[Path]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists() or path.read_text(encoding="utf-8") != content:
        path.write_text(content, encoding="utf-8")
    written.append(path)


def load_json(path: Path) -> dict | None:
    if not path.exists():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def generate(out: Path, results: dict | None, internal: dict, glyphs: Glyphs) -> tuple[list[Path], list[str]]:
    written: list[Path] = []
    write(out / "logo.svg", icon_svg("bamboo", 128 // len(pixel_items()["bamboo"])), written)
    write(out / "wordmark.svg", wordmark_svg(), written)
    for name in ICONS:
        write(out / "icons" / f"{name}.svg", icon_svg(name, 64 // len(pixel_items()[name])), written)
    chart_names: list[str] = []
    for lang in LANGS:
        for theme in THEMES:
            write(out / f"internal-{lang}-{theme}.svg", chart_internal(glyphs, internal, lang, theme), written)
            write(out / f"plugin-{lang}-{theme}.svg", chart_plugin(glyphs, internal, lang, theme), written)
            write(out / f"architecture-{lang}-{theme}.svg", chart_architecture(glyphs, lang, theme), written)
            if results is not None:
                overview = chart_overview(glyphs, results, lang, theme)
                if overview:
                    write(out / f"vs-overview-{lang}-{theme}.svg", overview, written)
                    chart_names.append("vs-overview")
                for scenario in results.get("scenarios", []):
                    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", scenario["id"]):
                        raise SystemExit(f"场景 id 只能用小写字母、数字和连字符：{scenario['id']!r}")
                    write(out / f"vs-{scenario['id']}-{lang}-{theme}.svg", chart_scenario(glyphs, results, scenario, lang, theme), written)
                    chart_names.append(f"vs-{scenario['id']}")
    # 上一次生成、这次不再生成的对比图删掉，免得 README 指向过期的图。
    for stale in out.glob("vs-*.svg"):
        if stale not in written:
            stale.unlink()
    return written, sorted(set(chart_names))


def sync_site() -> None:
    site = ROOT / "site"
    if not site.exists():
        return
    data = site / "data"
    data.mkdir(exist_ok=True)
    for old in data.glob("*.json"):
        old.unlink()
    for source in BENCH.glob("*.json"):
        shutil.copy2(source, data / source.name)
    generated = site / "gen"
    if generated.exists():
        shutil.rmtree(generated)
    shutil.copytree(ASSETS, generated)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--results", type=Path, default=BENCH / "results.json")
    parser.add_argument("--internal", type=Path, default=BENCH / "bamboo-internal.json")
    parser.add_argument("--out", type=Path, default=None)
    parser.add_argument("--no-readme", action="store_true")
    parser.add_argument("--no-site", action="store_true")
    args = parser.parse_args(argv)
    glyphs = Glyphs()
    results = load_json(args.results)
    if results is not None and args.results == BENCH / "results.json":
        groups = load_json(BENCH / "stress.json")
        if groups:
            results["stress"] = groups
            results["array_limits"] = load_json(BENCH / "array-limits.json")
            results["clock_pressure"] = load_json(BENCH / "clock-pressure.json")
            serial = load_json(BENCH / "entity-serial.json")
            if serial:
                results["serial"] = serial
    internal = load_json(args.internal)
    if internal is None:
        raise SystemExit(f"找不到 {args.internal}")
    out = args.out or ASSETS
    written, chart_names = generate(out, results, internal, glyphs)
    print(f"写了 {len(written)} 个文件到 {out}")
    if args.out is None:
        stats = project_stats()
        (BENCH / "project-stats.json").write_text(json.dumps(stats, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        for name, (label, value, series) in badges(stats).items():
            write(out / "badges" / f"{name}.svg", badge_svg(glyphs, label, value, series), written)
        print(f"仓库统计：{stats['tests']} 个测试，{stats['oracle_subcommands']} 个对拍子命令，{stats['rust_lines']} 行 Rust")
        if not args.no_readme:
            for name, lang in (("README.md", "zh"), ("README.en.md", "en")):
                if update_readme(ROOT / name, lang, results, chart_names):
                    print(f"更新了 {name} 的对比图位")
        if not args.no_site:
            sync_site()
    if results is None:
        print(f"没有 {args.results}：跳过和 Paper、Folia 的对比图")
    if glyphs.missing:
        print("警告：字形表里没有这些字，用系统字体代替：" + "".join(sorted(glyphs.missing)), file=sys.stderr)
        print("  可以运行 python3 tools/readme-charts/build_glyphs.py --add '<这些字>' 补进字形表", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
