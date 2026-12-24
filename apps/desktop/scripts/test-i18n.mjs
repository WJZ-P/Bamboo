// 两种语言的写法：单复数、时间、长短、大小、名单。
import { test } from "node:test";
import assert from "node:assert/strict";

import {
  formatAgo, formatBytes, formatClock, formatDay, formatList, formatMs, formatNumber, formatPeople, formatSpan, formatWhen,
} from "../src/i18n/format.ts";
import { errorText, L, language, n, setLanguage, t } from "../src/i18n/language.ts";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
/** 当地时间，测试在哪个时区跑都一样。 */
const local = (...parts) => new Date(...parts).getTime();
const now = local(2026, 11, 23, 21, 36);

/** 每一条在两种语言下各是什么。 */
function both(cases) {
  for (const [make, zh, en] of cases) {
    setLanguage("zh");
    assert.equal(make(), zh);
    setLanguage("en");
    assert.equal(make(), en);
  }
}

test("a sentence, a constant and a backend error follow the language", () => {
  const label = L("视距", "View distance");
  const failure = Object.assign(new Error("端口被占"), { text: { zh: "端口被占", en: "The port is taken" } });
  both([
    [() => t("停止服务器", "Stop server"), "停止服务器", "Stop server"],
    [() => t(label), "视距", "View distance"],
    [() => errorText(failure), "端口被占", "The port is taken"],
    [() => errorText(new Error("boom")), "boom", "boom"],
    [() => errorText("disk full"), "disk full", "disk full"],
    [() => language(), "zh", "en"],
  ]);
});

test("English nouns agree with their number", () => {
  assert.deepEqual([0, 1, 2, 1234].map((count) => n(count, "player")), ["0 players", "1 player", "2 players", "1,234 players"]);
  assert.equal(n(1, "person", "people"), "1 person");
  assert.equal(n(3, "person", "people"), "3 people");
});

test("a moment is short today and names the day otherwise", () => {
  both([
    [() => formatClock(local(2026, 11, 23, 9, 5)), "09:05", "09:05"],
    [() => formatClock(local(2026, 11, 23, 0, 0)), "00:00", "00:00"],
    [() => formatWhen(local(2026, 11, 23, 0, 1), now), "00:01", "00:01"],
    [() => formatWhen(local(2026, 11, 22, 23, 59), now), "昨天 23:59", "Yesterday 23:59"],
    [() => formatWhen(local(2026, 11, 24, 2, 0), now), "明天 02:00", "Tomorrow 02:00"],
    [() => formatWhen(local(2026, 11, 3, 8, 0), now), "12月3日 08:00", "Dec 3 08:00"],
    [() => formatDay(local(2025, 5, 1, 8, 0), now), "2025年6月1日", "Jun 1, 2025"],
    [() => formatDay(now, now), "今天", "Today"],
  ]);
});

test("a span keeps its two largest units", () => {
  both([
    [() => formatSpan(0), "0 秒", "0 s"],
    [() => formatSpan(41_400), "41 秒", "41 s"],
    [() => formatSpan(59_900), "1 分钟", "1 min"],
    [() => formatSpan(26 * MINUTE), "26 分钟", "26 min"],
    [() => formatSpan(HOUR), "1 小时", "1 h"],
    [() => formatSpan(3 * HOUR + 24 * MINUTE), "3 小时 24 分", "3 h 24 min"],
    [() => formatSpan(13 * HOUR + 50 * MINUTE), "13 小时", "13 h"],
    [() => formatSpan(DAY), "1 天", "1 day"],
    [() => formatSpan(2 * DAY + 3 * HOUR), "2 天 3 小时", "2 days 3 h"],
    [() => formatAgo(now - 20_000, now), "刚刚", "just now"],
    [() => formatAgo(now + 5_000, now), "刚刚", "just now"],
    [() => formatAgo(now - 3 * MINUTE, now), "3 分钟前", "3 min ago"],
  ]);
});

test("sizes, numbers and names", () => {
  both([
    [() => formatBytes(0), "0 KB", "0 KB"],
    [() => formatBytes(512), "1 KB", "1 KB"],
    [() => formatBytes(318 * 1024), "318 KB", "318 KB"],
    [() => formatBytes(12.4 * 2 ** 20), "12 MB", "12 MB"],
    [() => formatBytes(1.24 * 2 ** 30), "1.2 GB", "1.2 GB"],
    [() => formatBytes(1023.7 * 2 ** 20), "1.0 GB", "1.0 GB"],
    [() => formatNumber(21480), "21,480", "21,480"],
    [() => formatMs(11.62), "11.6 毫秒", "11.6 ms"],
    [() => formatMs(402), "402 毫秒", "402 ms"],
    [() => formatList(["甲", "乙", "丙"]), "甲、乙、丙", "甲, 乙, and 丙"],
    [() => formatPeople(["Steve"]), "Steve", "Steve"],
    [() => formatPeople(["Steve", "Alex"]), "Steve、Alex", "Steve and Alex"],
    [() => formatPeople(["Steve", "Alex", "Mochi"]), "Steve 等 3 人", "Steve and 2 others"],
    [() => formatPeople(["Steve", "Alex"], 5), "Steve 等 5 人", "Steve and 4 others"],
    [() => formatPeople([], 3), "3 个人", "3 players"],
    [() => formatPeople(["Steve"], 2), "Steve 等 2 人", "Steve and 1 other"],
  ]);
});
