#!/usr/bin/env python3
"""charts.py 的测试。只用标准库：

    python3 tools/readme-charts/test_charts.py

产物都写在临时目录，不会落进 assets/readme/ 或 README。

Tests for charts.py. Everything is written to a temporary directory.
"""

from __future__ import annotations

import importlib.util
import json
import re
import statistics
import sys
import tempfile
import unittest
from unittest import mock
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import charts  # noqa: E402

spec = importlib.util.spec_from_file_location("links", HERE.parent / "check-md-links.py")
links = importlib.util.module_from_spec(spec)
spec.loader.exec_module(links)

class ChartsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.glyphs = charts.Glyphs()
        cls.internal = json.loads((charts.BENCH / "bamboo-internal.json").read_text(encoding="utf-8"))

    def test_every_internal_number_has_a_source_that_exists(self):
        sources = [item["source"] for item in self.internal["items"]]
        sources += [self.internal["plugin"]["source"], self.internal["conditions_source"]]
        for source in sources:
            path, _, anchor = source.partition("#")
            document = charts.ROOT / path
            self.assertTrue(document.exists(), source)
            if anchor:
                self.assertIn(anchor, links.Document(document).anchors, source)

    def test_glyph_paths_cover_exactly_the_glyph_pixels(self):
        for char in "B竹性%":
            expected = set()
            for y, x, n, bits in self.glyphs.table[char][1]:
                for i, bit in enumerate(format(int(bits, 16), f"0{n}b")):
                    if bit == "1":
                        expected.add((x + i, y))
            covered = set()
            for x, y, w, h in _parse_rects(self.glyphs.path(char)):
                for dx in range(w):
                    for dy in range(h):
                        self.assertNotIn((x + dx, y + dy), covered)
                        covered.add((x + dx, y + dy))
            self.assertEqual(covered, expected, char)

    def test_generates_valid_svg(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            for path in charts.generate(out, self.internal, self.glyphs):
                ET.parse(path)
            for lang in charts.LANGS:
                for theme in charts.THEMES:
                    for name in ("internal", "plugin", "architecture"):
                        self.assertTrue((out / f"{name}-{lang}-{theme}.svg").exists())
                        self.assertTrue((out / f"{name}-{lang}-narrow-{theme}.svg").exists())

    def test_readme_markers(self):
        with tempfile.TemporaryDirectory() as directory:
            readme = Path(directory) / "README.md"
            readme.write_text(f"前\n\n{charts.MARK_START}\n旧内容\n{charts.MARK_END}\n\n后\n", encoding="utf-8")
            charts.update_readme(readme, "zh", None)
            text = readme.read_text(encoding="utf-8")
            self.assertIn("还在测量", text)
            self.assertNotIn("旧内容", text)
            self.assertTrue(text.startswith("前\n") and text.endswith("后\n"))
            results = charts.load_json(charts.BENCH / "results.json")
            groups = charts.load_json(charts.BENCH / "stress.json")
            if not results or not groups:
                self.skipTest("no benchmark records")
            results["stress"] = groups
            charts.update_readme(readme, "zh", results)
            once = readme.read_text(encoding="utf-8")
            self.assertIn("### 性能亮点", once)
            self.assertNotIn("还在测量", once)
            charts.update_readme(readme, "zh", results)
            self.assertEqual(readme.read_text(encoding="utf-8"), once, "idempotent")

    def test_readme_summary_uses_measured_cpu(self):
        results = charts.load_json(charts.BENCH / "results.json")
        groups = charts.load_json(charts.BENCH / "stress.json")
        if not results or not groups:
            self.skipTest("no benchmark records")
        results["stress"] = groups
        crowd = next(g for g in groups if g["kind"] == "crowd" and g["count"] == 5000)
        case = next(c for c in crowd["cases"] if c["server"] == "bamboo")
        cores = statistics.median(r["cpu_cores"] for r in case["runs"])
        for lang in charts.LANGS:
            text = charts.vs_section(results, lang)
            self.assertIn(f"{cores:.2f}", text)
            self.assertIn(f"{cores * 100 / results['machine']['cores']:.1f}%", text)

    def test_array_capacity_uses_every_round_for_the_reported_stable_load(self):
        results = charts.load_json(charts.BENCH / "results.json")
        groups = charts.load_json(charts.BENCH / "stress.json")
        loads = charts.load_json(charts.BENCH / "array-limits.json")
        if not (results and groups and loads):
            self.skipTest("no measured capacity series")
        results.update(stress=groups, array_limits=loads)
        for lang in charts.LANGS:
            text = charts.vs_section(results, lang)
            self.assertNotIn("p99", text)
            self.assertNotIn("| 512 |", text)
            high = max(loads, key=lambda g: g["count"])
            cells = [f'{high["count"]:,}'] + [f'{c["median_tps"]:.2f}' for c in high["cases"]]
            cells[1] = f"**{cells[1]}**"
            self.assertIn("| " + " | ".join(cells) + " |", text)
            self.assertIn("docs/benchmarks.md", text)
            # A median rounding to 20 can hide a single slower run.
            stable = max(g["count"] for g in loads if min(r["tps"] for r in g["cases"][0]["runs"]) >= 19.9)
            self.assertIn(f"Bamboo {stable:,}" if lang == "zh" else f"{stable:,} arrays for Bamboo", text)
            self.assertIn("docs/bench/array-limits.svg", text)

    def test_rank_colors_follow_metric_direction_and_ties(self):
        self.assertEqual(charts.rank_series([20, 3.7, 3.56]), ["rank_first", "rank_second", "rank_third"])
        self.assertEqual(charts.rank_series([2.29, 1.12, 1.13], "lower"), ["rank_third", "rank_first", "rank_second"])
        self.assertEqual(charts.rank_series([20, 20, 19.85]), ["rank_first", "rank_first", "rank_third"])
        self.assertEqual(charts.rank_series([None, 5, 6], "lower"), [None, "rank_first", "rank_second"])

    def test_clock_memory_highlight_uses_median_peak_rss(self):
        results = charts.load_json(charts.BENCH / "results.json")
        groups = charts.load_json(charts.BENCH / "stress.json")
        clocks = charts.load_json(charts.BENCH / "clock-pressure.json")
        if not (results and groups and clocks):
            self.skipTest("no measured clocks")
        results.update(stress=groups, clock_pressure=clocks)
        group = next(g for g in clocks if g["count"] == 8000)
        for lang in charts.LANGS:
            text = charts.vs_section(results, lang)
            for case in group["cases"]:
                peak = statistics.median(r["rss_mib_peak"] for r in case["runs"])
                self.assertIn(f"{peak:,.0f} MiB", text)

    def test_real_readmes_have_markers(self):
        for name in ("README.md", "README.en.md"):
            text = (charts.ROOT / name).read_text(encoding="utf-8")
            self.assertIn(charts.MARK_START, text, name)
            self.assertIn(charts.MARK_END, text, name)

    def test_text_stays_inside_charts(self):
        overflow = []
        original = charts.Svg.text

        def checked(svg, x, top, text, scale=2, color=None, anchor="start"):
            width = original(svg, x, top, text, scale, color, anchor)
            left = x - (width / 2 if anchor == "middle" else width if anchor == "end" else 0)
            if left < 0 or left + width > svg.width:
                overflow.append((text, left, width))
            return width

        with mock.patch.object(charts.Svg, "text", checked), tempfile.TemporaryDirectory() as directory:
            charts.generate(Path(directory), self.internal, self.glyphs)
        self.assertEqual(overflow, [])

    def test_narrow_charts_are_readable_and_nothing_overlaps(self):
        # 320 宽的手机上网站和 README 的内容区只有 250 多像素，字不能小于 12px；375 上不小于 15px。
        self.assertGreaterEqual(self.glyphs.size * 255 / charts.NARROW, 12)
        self.assertGreaterEqual(self.glyphs.size * 309 / charts.NARROW, 15)
        original = charts.Svg.text

        for lang in charts.LANGS:
            for chart in (
                lambda: charts.narrow_internal(self.glyphs, self.internal, lang, "dark"),
                lambda: charts.narrow_plugin(self.glyphs, self.internal, lang, "dark"),
                lambda: charts.narrow_architecture(self.glyphs, lang, "dark"),
            ):
                boxes = []

                def record(svg, x, top, text, scale=2, color=None, anchor="start"):
                    width = original(svg, x, top, text, scale, color, anchor)
                    left = x - (width / 2 if anchor == "middle" else width if anchor == "end" else 0)
                    boxes.append((left, top, left + width, top + self.glyphs.size * scale, text))
                    return width

                with mock.patch.object(charts.Svg, "text", record):
                    chart()
                self.assertGreater(len(boxes), 10)
                for i, a in enumerate(boxes):
                    for b in boxes[i + 1 :]:
                        apart = a[2] <= b[0] or b[2] <= a[0] or a[3] <= b[1] or b[3] <= a[1]
                        self.assertTrue(apart, (a, b))

    def test_wrap_keeps_punctuation_off_line_edges(self):
        for lang in charts.LANGS:
            t = charts.ARCH[lang]
            for text in (t["master"][1], t["conn"][1], t["islands_note"], self.internal[f"conditions_{lang}"]):
                for width in range(120, 260, 7):
                    for line in charts.wrap(self.glyphs, text, width):
                        self.assertNotIn(line[0], "，。、；：）", (width, line))
                        self.assertNotEqual(line[-1], "（", (width, line))

    def test_readmes_offer_narrow_charts_without_breaking_theme_choice(self):
        # GitHub 会把含有「(prefers-color-scheme: dark)」的整条 media 换成恒真或恒假，好听从用户在网站上选的主题。
        # 窄版的条件要是也这么写（带空格），选了深色主题的桌面用户就会看到手机图，所以那里不留空格。
        for name, lang in (("README.md", "zh"), ("README.en.md", "en")):
            text = (charts.ROOT / name).read_text(encoding="utf-8")
            pictures = [p for p in re.findall(r"<picture>.*?</picture>", text, re.S) if "-narrow-" in p]
            self.assertEqual(len(pictures), 3, name)
            for picture in pictures:
                sources = re.findall(r'<source media="([^"]+)" srcset="([^"]+)">', picture)
                chart = re.search(r'<img src="([^"]+)-light\.svg"', picture).group(1)
                self.assertEqual(
                    sources,
                    [
                        ("(max-width: 640px) and (prefers-color-scheme:dark)", f"{chart}-narrow-dark.svg"),
                        ("(max-width: 640px)", f"{chart}-narrow-light.svg"),
                        ("(prefers-color-scheme: dark)", f"{chart}-dark.svg"),
                    ],
                )
                self.assertTrue(chart.endswith(f"-{lang}"), chart)
                for _, path in sources:
                    self.assertTrue((charts.ROOT / path).exists(), path)

    def test_site_reserves_the_real_size_of_every_chart(self):
        html = (charts.ROOT / "site/index.html").read_text(encoding="utf-8")
        sizes = re.findall(r'(?:src|srcset)="gen/([\w-]+-dark\.svg)" width="(\d+)" height="(\d+)"', html)
        self.assertEqual(len(sizes), 12)
        for name, width, height in sizes:
            head = (charts.ASSETS / name).read_text(encoding="utf-8")[:200]
            self.assertIn(f'width="{width}" height="{height}"', head, name)

    def test_committed_charts_are_up_to_date(self):
        with tempfile.TemporaryDirectory() as directory:
            for path in charts.generate(Path(directory), self.internal, self.glyphs):
                committed = charts.ASSETS / path.relative_to(directory)
                self.assertEqual(path.read_text(encoding="utf-8"), committed.read_text(encoding="utf-8"), path.name)

    def test_chart_coordinates_are_whole_pixels(self):
        with tempfile.TemporaryDirectory() as directory:
            written = charts.generate(Path(directory), self.internal, self.glyphs)
            for path in written:
                if path.suffix != ".svg":
                    continue
                body = re.sub(r"<(title|desc)[^>]*>.*?</\1>", "", path.read_text(encoding="utf-8"), flags=re.S)
                fractions = re.findall(r'<[^>]*?="[^"]*\d\.\d[^"]*"[^>]*>', body)
                self.assertEqual(fractions[:3], [], path.name)

    def test_site_font_covers_site_text(self):
        import site_font

        wanted = set(site_font.wanted_chars(site_font.site_text()))
        have = set((site_font.FONTS / "subset.txt").read_text(encoding="utf-8").rstrip("\n"))
        self.assertEqual("".join(sorted(wanted - have)), "", "网页文字改了：重跑 python3 tools/readme-charts/site_font.py")

    def test_wrap_breaks_by_pixel_width(self):
        lines = charts.wrap(self.glyphs, "一二三四五六七八九十", 12 * 4)
        self.assertEqual(lines, ["一二三四", "五六七八", "九十"])
        lines = charts.wrap(self.glyphs, "alpha beta gamma delta", self.glyphs.width("alpha beta "))
        self.assertEqual(lines[0], "alpha beta")


def _parse_rects(path: str):
    for x, y, w, h, back in re.findall(r"M(-?\d+) (-?\d+)h(\d+)v(\d+)h-(\d+)z", path):
        assert w == back
        yield int(x), int(y), int(w), int(h)


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[1] == "--render":
        # 把图画到给出的目录，方便肉眼检查排版。
        out = Path(sys.argv[2])
        out.mkdir(parents=True, exist_ok=True)
        internal = json.loads((charts.BENCH / "bamboo-internal.json").read_text(encoding="utf-8"))
        written = charts.generate(out, internal, charts.Glyphs())
        print(f"{len(written)} files in {out}")
        sys.exit(0)
    unittest.main()
