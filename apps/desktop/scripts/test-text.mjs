// 界面上的字中英都有，漏了的列出来。 / Every line shown to people exists in both languages.
import { test } from "node:test";
import assert from "node:assert/strict";

import { scan, scanAll, waiting } from "./ui/text.mjs";

const missed = (source) => scan("sample.tsx", source).map(({ line, why }) => `${line} ${why}`);

test("only t, L and { zh, en } may hold Chinese", () => {
  assert.deepEqual(missed('t("停止", "Stop"); const NAME = L("视距", "View distance"); ({ zh: "满了", en: "Full" });'), []);
  assert.deepEqual(missed("t(`${count} 人在线`, `${n(count, 'player')} online`);"), []);
  assert.deepEqual(missed("t(<><b>{name}</b> 想进来</>, <><b>{name}</b> wants in</>);"), []);
  assert.deepEqual(missed('// 注释\n/** 说明 */\nconst pattern = /[，、]/;'), []);
  assert.deepEqual(missed('const ZH = "简体中文"; // verbatim'), []);
  assert.deepEqual(missed('const a = 1;\nconst title = "总览";'), ["2 没有英文"]);
  assert.deepEqual(missed("<p>\n  还没人来\n</p>;"), ["2 没有英文"]);
  assert.deepEqual(missed("<b>{names.join('、')}</b>;"), ["1 没有英文"]);
  assert.deepEqual(missed("const s = `${a}，${b}`;"), ["1 没有英文"]);
  assert.deepEqual(missed('t("停止", "停止");'), ["1 英文那一份里有中文"]);
  assert.deepEqual(missed('toast("好了"); log({ zh: "好了" });'), ["1 没有英文", "1 没有英文"]);
});

test("the interface has no text left in one language", () => {
  const found = scanAll();
  const old = waiting();
  const fresh = [...found].filter(([name]) => !old.includes(name));
  assert.deepEqual(
    fresh.flatMap(([name, list]) => list.map(({ line, why, text }) => `src/${name}:${line} ${why}：${text}`)), [],
    "写成 t(\"中文\", \"English\")",
  );
  assert.deepEqual(old.filter((name) => !found.has(name)), [], "这些已经改完或者删掉了，把它们从 scripts/ui/text-todo.txt 里去掉");
  assert.equal(new Set(old).size, old.length);
});
