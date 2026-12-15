#!/usr/bin/env python3
"""从 Fusion Pixel 12px 导出点阵字形表，给 charts.py 把图里的文字画成像素方块。

平时不用跑：导出的 `glyphs.json.gz` 已经提交。只有图里要用到字形表里没有的字时才需要重跑，
那时 charts.py 会先用系统字体顶上并打印警告。需要本机装有 Google Chrome。

    python3 tools/readme-charts/build_glyphs.py              # 常用字符集
    python3 tools/readme-charts/build_glyphs.py --add 鑫龘    # 再加几个字

做法：生成一张内嵌字体的网页，用无头 Chrome 在 canvas 上以 12px 逐字绘制、读回像素，
不透明度过半的点记为 1。同一个字分别用两种不同的后备字体画一遍，结果不同说明字体里
没有这个字，跳过。字形表是字体的点阵渲染，许可证同字体（SIL OFL 1.1，见 licenses/）。

Export a bitmap glyph table from Fusion Pixel 12px with headless Chrome so charts.py can
draw text as pixel blocks without depending on any font. Rarely needed: the table is
committed. Licensed like the font (SIL OFL 1.1, see licenses/).
"""

from __future__ import annotations

import base64
import gzip
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
FONT = ROOT / "apps/desktop/src/assets/fonts/fusion-pixel-12px-proportional-zh_hans.otf.woff2"
OUTPUT = HERE / "glyphs.json.gz"
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")

EXTRA = "×·µ–—‘’“”…→←↑↓≤≥±°‰≈√∞←→↗↘▲▼■□●○★☆"


def charset(extra: str) -> list[str]:
    chars = {chr(c) for c in range(0x20, 0x7F)}
    chars.update(EXTRA)
    chars.update(chr(c) for c in range(0xFF01, 0xFF5F))
    # GB2312 第 1 区（标点符号）、第 3 区（全角字符）和一级汉字（16–55 区）。
    for row in [0xA1, 0xA3] + list(range(0xB0, 0xD8)):
        for cell in range(0xA1, 0xFF):
            try:
                chars.add(bytes([row, cell]).decode("gb2312"))
            except UnicodeDecodeError:
                pass
    chars.update(extra)
    if OUTPUT.exists():
        chars.update(json.loads(gzip.decompress(OUTPUT.read_bytes()))["glyphs"].keys())
    return sorted(c for c in chars if c.isprintable())


PAGE = """<!doctype html><meta charset="utf-8"><body><pre id="out">pending</pre><script>
const CHARS = %CHARS%;
const font = new FontFace("FP", Uint8Array.from(atob("%FONT%"), c => c.charCodeAt(0)));
font.load().then(f => {
  document.fonts.add(f);
  const W = 32, H = 24, X = 8, BASE = 16;
  const canvas = document.createElement("canvas");
  canvas.width = W; canvas.height = H;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  function draw(ch, fallback) {
    ctx.clearRect(0, 0, W, H);
    ctx.font = "12px FP, " + fallback;
    ctx.textBaseline = "alphabetic";
    ctx.fillStyle = "#000";
    ctx.fillText(ch, X, BASE);
    const data = ctx.getImageData(0, 0, W, H).data;
    const rows = [];
    for (let y = 0; y < H; y++) {
      let bits = "";
      for (let x = 0; x < W; x++) bits += data[(y * W + x) * 4 + 3] >= 128 ? "1" : "0";
      rows.push(bits);
    }
    return { rows, advance: Math.round(ctx.measureText(ch).width) };
  }
  const out = {};
  for (const ch of CHARS) {
    const a = draw(ch, "serif"), b = draw(ch, "monospace");
    if (a.rows.join() !== b.rows.join() || a.advance !== b.advance) continue;
    const glyph = [];
    a.rows.forEach((bits, y) => {
      if (bits.includes("1")) glyph.push([y - BASE, bits.indexOf("1") - X, bits.replace(/0+$/, "").slice(bits.indexOf("1"))]);
    });
    out[ch] = [a.advance, glyph];
  }
  document.getElementById("out").textContent = "BEGIN" + JSON.stringify(out) + "END";
});
</script>"""


def main() -> int:
    extra = ""
    if "--add" in sys.argv:
        extra = sys.argv[sys.argv.index("--add") + 1]
    chars = charset(extra)
    page = PAGE.replace("%CHARS%", json.dumps(chars, ensure_ascii=False)).replace(
        "%FONT%", base64.b64encode(FONT.read_bytes()).decode()
    )
    with tempfile.TemporaryDirectory() as directory:
        html = Path(directory) / "glyphs.html"
        html.write_text(page, encoding="utf-8")
        result = subprocess.run(
            [
                CHROME,
                "--headless=new",
                "--disable-gpu",
                "--force-device-scale-factor=1",
                "--virtual-time-budget=60000",
                f"--user-data-dir={directory}/profile",
                "--dump-dom",
                html.as_uri(),
            ],
            capture_output=True,
            text=True,
            timeout=300,
        )
    match = re.search(r"<pre id=\"out\">BEGIN(.*?)END</pre>", result.stdout, re.S)
    if not match:
        print(result.stdout[-2000:], result.stderr[-2000:], file=sys.stderr)
        print("Chrome 没有交回字形表", file=sys.stderr)
        return 1
    raw = json.loads(match.group(1).replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">"))
    glyphs = {}
    for char, (advance, rows) in raw.items():
        # 每行：[相对基线的 y, 起始 x, 从起始 x 开始的位串]，位串压成十六进制以节省体积。
        glyphs[char] = [advance, [[y, x, len(bits), format(int(bits, 2), "x")] for y, x, bits in rows]]
    payload = {
        "font": "Fusion Pixel 12px Proportional zh_hans",
        "source": os.path.relpath(FONT, ROOT),
        "license": "SIL Open Font License 1.1, see tools/readme-charts/licenses/",
        "size": 12,
        "glyphs": dict(sorted(glyphs.items())),
    }
    data = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode()
    OUTPUT.write_bytes(gzip.compress(data, compresslevel=9, mtime=0))
    print(f"{len(glyphs)} / {len(chars)} 个字符写入 {os.path.relpath(OUTPUT, ROOT)}（{OUTPUT.stat().st_size} 字节）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
