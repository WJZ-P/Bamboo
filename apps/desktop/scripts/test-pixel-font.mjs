// 像素字体切得对不对：句子里的每个字都在、画得和原来一样、够小。
// The cut pixel font: covers every sentence, draws like the original, and stays small.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { setLanguage } from "../src/i18n/language.ts";
import { formatClock, formatDay, formatSpan, formatWhen } from "../src/i18n/format.ts";
import { pixel } from "../src/i18n/pixel.ts";
import { cutFont, describe, pixelText } from "./ui/font.mjs";

const read = (path, encoding) => readFileSync(new URL(path, import.meta.url), encoding);
const full = read("../src/assets/fonts/fusion-pixel-12px-proportional-zh_hans.otf.woff2");
const source = read("../src/i18n/pixel.ts", "utf8");
const cut = cutFont(full, pixelText(source));

const HOUR = 3_600_000;
const now = new Date(2026, 11, 23, 21, 36).getTime();
/** 会填进句子里的时刻和长短，每种写法都要有。 */
const times = [0, 1, 26, 24 * 9, 24 * 40, 24 * 100, 24 * 160, 24 * 250, 24 * 300, 24 * 400].map((h) => now - h * HOUR);
const spans = [4_000, 59_000, 120_000, 26 * 60_000, 3.4 * HOUR, 12 * HOUR, 50 * HOUR, 24 * HOUR];
/** 每个句子拿这些去填。 */
const samples = {
  calm: [[0], [1], [9], [1234]],
  lag: [[["Steve"]], [["Steve", "Panda_233"]], [["~a!b", "x", "y", "z"]], [["Steve"], 12], [[], 3]],
  lagShort: [["Steve"]],
  recovered: spans.map((ms) => () => [formatSpan(ms)]),
  failed: times.map((at) => () => [formatWhen(at, now)]),
  nobodyIn: [["overworld"], ["nether"], ["end"], ["other"]],
  at: [[-1024.5, 512]],
};

test("the cut font has every character the sentences can produce", () => {
  assert.deepEqual(cut.missing, []);
  const have = new Set(cut.codes.map((code) => String.fromCodePoint(code)));
  const check = (text) => {
    for (const char of text) assert.ok(have.has(char), `「${text}」里的「${char}」不在切出来的字体里`);
  };
  for (const language of ["zh", "en"]) {
    setLanguage(language);
    for (const [name, sentence] of Object.entries(pixel)) {
      assert.ok(sentence.length === 0 || samples[name], `${name} 要填东西，在这里给几个例子`);
      for (const args of samples[name] ?? [[]]) check(sentence(...(typeof args === "function" ? args() : args)));
    }
    // 时间轴的刻度。
    for (const at of times) check(`${formatClock(at)} ${formatDay(at, now)}`);
  }
});

test("a cut glyph is the original glyph", () => {
  const before = describe(full);
  const after = describe(cut.font);
  assert.equal(after.size, cut.codes.length);
  for (const [char, glyph] of after) assert.equal(glyph, before.get(char), char);
});

test("comments do not reach the font, and it stays under the first-visit budget", () => {
  assert.ok(!pixelText("// 注\n/* 释 */ t('字', 'x')").includes("注"));
  assert.ok(cut.font.length < 40_000, `${cut.font.length} 字节`);
});
