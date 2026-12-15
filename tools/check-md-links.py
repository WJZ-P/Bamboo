#!/usr/bin/env python3
"""检查仓库里所有 Markdown 的相对链接和锚点。

用法（在仓库根目录）：

    python3 tools/check-md-links.py            # 只报失效的链接，有失效时退出码为 1
    python3 tools/check-md-links.py --stats    # 另外打印检查了多少个文件和链接
    python3 tools/check-md-links.py docs/x.md  # 只检查给出的文件

检查的范围：`[文字](目标)`、`![图](目标)`、引用式链接定义 `[名字]: 目标`，以及 HTML 的
`href`、`src`、`srcset`。`http(s):`、`mailto:` 这类外部地址不检查。目标是 Markdown 文件
或者只有 `#锚点` 时，按 GitHub 生成标题锚点的规则核对锚点；目标是别的文件或目录时只看它
是否存在。代码块和行内代码里的内容不算链接。只用 Python 标准库。

Check every relative link and anchor in the repository's Markdown files. Anchors are
derived from headings the way GitHub renders them. Standard library only.
"""

from __future__ import annotations

import os
import re
import sys
import unicodedata
from pathlib import Path
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parent.parent
SKIP_DIRS = {".git", "target", "node_modules", ".deps", "dist", ".idea", ".measure"}

FENCE = re.compile(r"^\s*(`{3,}|~{3,})(.*)$")
ATX = re.compile(r"^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$")
SETEXT = re.compile(r"^ {0,3}(=+|-+)[ \t]*$")
CODE_SPAN = re.compile(r"(`+)(.+?)(?<!`)\1(?!`)", re.S)
HTML_TAG = re.compile(r"<[^>]+>")
INLINE_LINK = re.compile(r"!?\[(?:[^\[\]]|\[[^\[\]]*\])*\]\(\s*(<[^>]*>|[^\s()]*(?:\([^\s()]*\)[^\s()]*)*)(?:\s+(?:\"[^\"]*\"|'[^']*'|\([^)]*\)))?\s*\)")
REF_DEF = re.compile(r"^ {0,3}\[[^\]]+\]:\s*(<[^>]*>|\S+)")
HTML_ATTR = re.compile(r"""\b(href|src|srcset)\s*=\s*("([^"]*)"|'([^']*)')""", re.I)
HTML_ID = re.compile(r"""<[a-zA-Z][^>]*\b(?:id|name)\s*=\s*("([^"]*)"|'([^']*)')""")
EXTERNAL = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")


def heading_text(raw: str) -> str:
    """标题渲染后的纯文本：去掉强调符号、链接地址和 HTML 标签，行内代码保留原文。"""
    parts = []
    last = 0
    for match in CODE_SPAN.finditer(raw):
        parts.append(("text", raw[last : match.start()]))
        parts.append(("code", match.group(2).strip() if match.group(2).strip() else match.group(2)))
        last = match.end()
    parts.append(("text", raw[last:]))
    out = []
    for kind, value in parts:
        if kind == "code":
            out.append(value)
            continue
        value = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", value)
        value = HTML_TAG.sub("", value)
        value = re.sub(r"\\(.)", r"\1", value)
        # 强调用的下划线：成对出现在词边界上的 _x_ 和 __x__ 不进入文本。
        value = re.sub(r"(?<![\w])(__|_)(?=\S)(.+?)(?<=\S)\1(?![\w])", r"\2", value)
        out.append(value)
    return "".join(out)


def keep_char(char: str) -> bool:
    if char in "- _":
        return True
    category = unicodedata.category(char)
    return category[0] in "LM" or category in ("Nd", "Pc")


def slugify(text: str) -> str:
    """GitHub 的规则：转小写，去掉除字母、数字、下划线、连字符和空格以外的字符，空格换成连字符。"""
    lowered = text.strip().lower()
    return "".join(c for c in lowered if keep_char(c)).replace(" ", "-")


def strip_code_spans(line: str) -> str:
    return CODE_SPAN.sub(lambda m: " " * len(m.group(0)), line)


class Document:
    def __init__(self, path: Path):
        self.path = path
        self.lines = path.read_text(encoding="utf-8").splitlines()
        self.anchors: set[str] = set()
        self.links: list[tuple[int, str]] = []
        self._scan()

    def _scan(self) -> None:
        seen: dict[str, int] = {}
        fence = None
        previous = ""
        previous_is_paragraph = False

        def add_heading(raw: str) -> None:
            slug = slugify(heading_text(raw))
            if slug in seen:
                seen[slug] += 1
                self.anchors.add(f"{slug}-{seen[slug]}")
            else:
                seen[slug] = 0
                self.anchors.add(slug)

        for number, line in enumerate(self.lines, 1):
            fence_match = FENCE.match(line)
            if fence:
                if (
                    fence_match
                    and fence_match.group(1)[0] == fence[0]
                    and len(fence_match.group(1)) >= len(fence)
                    and not fence_match.group(2).strip()
                ):
                    fence = None
                previous_is_paragraph = False
                continue
            if fence_match:
                fence = fence_match.group(1)
                previous_is_paragraph = False
                continue
            if line.startswith("    ") and not previous_is_paragraph and not line.lstrip().startswith(("-", "*", "+", "|")) and previous.strip() == "":
                # 缩进代码块。
                continue
            atx = ATX.match(line)
            setext = SETEXT.match(line)
            if atx:
                add_heading(atx.group(2) or "")
                previous_is_paragraph = False
            elif setext and previous_is_paragraph:
                add_heading(previous)
                previous_is_paragraph = False
            else:
                stripped = line.strip()
                previous_is_paragraph = bool(stripped) and not re.match(r"^([-*+>|]|\d+[.)]\s|<)", stripped)
            for match in HTML_ID.finditer(line):
                self.anchors.add(match.group(2) if match.group(2) is not None else match.group(3))
            plain = strip_code_spans(line)
            for match in INLINE_LINK.finditer(plain):
                self.links.append((number, match.group(1).strip("<>")))
            ref = REF_DEF.match(plain)
            if ref:
                self.links.append((number, ref.group(1).strip("<>")))
            for match in HTML_ATTR.finditer(plain):
                value = match.group(3) if match.group(3) is not None else match.group(4)
                if match.group(1).lower() == "srcset":
                    for candidate in value.split(","):
                        candidate = candidate.strip().split(" ")[0]
                        if candidate:
                            self.links.append((number, candidate))
                else:
                    self.links.append((number, value))
            previous = line


def markdown_files(arguments: list[str]) -> list[Path]:
    if arguments:
        return [Path(a).resolve() for a in arguments]
    files = []
    for directory, subdirectories, names in os.walk(ROOT):
        subdirectories[:] = sorted(d for d in subdirectories if d not in SKIP_DIRS)
        for name in sorted(names):
            if name.lower().endswith(".md"):
                files.append(Path(directory) / name)
    return files


def main() -> int:
    arguments = [a for a in sys.argv[1:] if not a.startswith("--")]
    show_stats = "--stats" in sys.argv
    cache: dict[Path, Document] = {}

    def document(path: Path) -> Document:
        if path not in cache:
            cache[path] = Document(path)
        return cache[path]

    broken = []
    checked = 0
    files = markdown_files(arguments)
    for path in files:
        source = document(path)
        for number, target in source.links:
            if not target or EXTERNAL.match(target) or target.startswith("//"):
                continue
            checked += 1
            raw_path, _, raw_anchor = target.partition("#")
            raw_path = unquote(raw_path.split("?")[0])
            anchor = unquote(raw_anchor)
            if raw_path:
                if raw_path.startswith("/"):
                    resolved = (ROOT / raw_path.lstrip("/")).resolve()
                else:
                    resolved = (path.parent / raw_path).resolve()
            else:
                resolved = path
            relative = os.path.relpath(path, ROOT)
            if not resolved.exists():
                broken.append(f"{relative}:{number}: 找不到文件 {target}")
                continue
            if anchor and resolved.is_file() and resolved.suffix.lower() == ".md":
                if anchor not in document(resolved).anchors:
                    broken.append(f"{relative}:{number}: 找不到锚点 {target}")
    for line in broken:
        print(line)
    if show_stats or broken:
        print(f"检查了 {len(files)} 个 Markdown 文件、{checked} 个相对链接，失效 {len(broken)} 个。")
    return 1 if broken else 0


if __name__ == "__main__":
    sys.exit(main())
