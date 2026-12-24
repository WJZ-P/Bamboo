// 像素字体切得对不对：源码里写到的字都在、画得和原来一样、够小。
// The cut pixel font: covers what the sources write, draws like the original, and stays small.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { formatDate, formatDay, formatList, formatSpan } from "../src/i18n/format.ts";
import { setLanguage } from "../src/i18n/language.ts";
import { cutFont, describe, pixelSources, pixelText } from "./ui/font.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const full = readFileSync(new URL("../src/assets/fonts/fusion-pixel-12px-proportional-zh_hans.otf.woff2", import.meta.url));
const text = pixelText(pixelSources(root));
const cut = cutFont(full, text);

test("the cut font has every Chinese character the interface writes", () => {
  assert.deepEqual(cut.missing.filter((char) => /[\u3400-\u9fff\u3000-\u303f\uff00-\uff5e]/.test(char)), []);
  const have = new Set(cut.codes.map((code) => String.fromCodePoint(code)));
  setLanguage("zh");
  const now = new Date(2026, 11, 23, 21, 36).getTime();
  // Intl 自己写出来的字不在源码里，单独看一遍。 / Characters Intl produces are not in the sources.
  const made = [0, 1, 2, 40, 400].flatMap((days) => {
    const at = now - days * 86_400_000;
    return [formatDate(at), formatDay(at, now), formatSpan(now - at)];
  });
  for (const char of [...made, formatList(["a", "b", "c"])].join("")) assert.ok(have.has(char), `「${char}」不在切出来的字体里`);
});

test("a cut glyph is the original glyph", () => {
  const before = describe(full);
  const after = describe(cut.font);
  assert.equal(after.size, cut.codes.length);
  for (const [char, glyph] of after) assert.equal(glyph, before.get(char), char);
});

test("comments do not reach the font, addresses are not comments, and it stays small", () => {
  assert.ok(!pixelText(["// 注\n/* 释 */ t('字', 'x')"]).includes("注"));
  assert.ok(pixelText(["const a = 'https://x 址';"]).includes("址"));
  assert.ok(cut.font.length < 60_000, `${cut.font.length} 字节`);
});
