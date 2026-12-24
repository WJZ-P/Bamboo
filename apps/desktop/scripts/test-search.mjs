// 全局搜索找得到、排得对。 / The search finds things and puts the best first.
import assert from "node:assert/strict";
import test from "node:test";

import { search } from "../src/app/finder.ts";
import { FIELDS } from "../src/settings/fields.ts";
import { RULE_NAMES, SETTING_NAMES } from "../src/settings/names.ts";
import { setLanguage } from "../src/i18n/language.ts";
import { RULES } from "../src/mock/rules.ts";

const people = [{ uuid: "1", name: "Miner_Wu", online: true }, { uuid: "2", name: "WuDi", online: false }];
const find = (typed, able = ["stop", "restart", "backup"]) => search(typed, { people, able, plugins: [{ text: "economy:pay ", hint: "Coins" }] });
const first = (typed) => find(typed)[0]?.target;

test("every setting and rule has a name", () => {
  for (const { key } of FIELDS) assert.ok(SETTING_NAMES[key], key);
  for (const { id } of RULES) assert.ok(RULE_NAMES[id.replace("minecraft:", "")], id);
  assert.equal(Object.keys(RULE_NAMES).length, RULES.length);
});

test("what owners call things leads somewhere", () => {
  setLanguage("zh");
  const words = `死亡不掉落 游戏规则 末地 下界 天气 时间 公告 图标 定时重启 封禁 外挂 密码 域名 公网 内存 语言 PVP
    怪物 命令方块 盗版 世界边界 回档 恢复 端口 白名单 难度 keep inventory restore`.split(/\s+/);
  for (const word of words) assert.ok(find(word).length, word);
  assert.deepEqual(first("死亡不掉落"), { kind: "rule", id: "keep_inventory" });
  assert.deepEqual(first("端口"), { kind: "setting", key: "port" });
  assert.deepEqual(first("封禁"), { kind: "place", to: ["players", "bans"] });
  assert.equal(find("这个肯定没有").length, 0);
});

test("English works in either language, better matches come first", () => {
  setLanguage("zh");
  assert.deepEqual(first("view distance"), { kind: "setting", key: "viewDistance" });
  setLanguage("en");
  assert.deepEqual(first("wu"), { kind: "player", uuid: "2", online: false });
  assert.equal(find("wu")[1].name, "Miner_Wu");
  assert.deepEqual(first("whitelist"), { kind: "setting", key: "whiteList" });
});

test("a slash finds commands only, and keeps what was typed", () => {
  assert.ok(find("/").every(({ target }) => target.kind === "command"));
  assert.deepEqual(find("/time set d").map(({ target }) => target.line), ["time set d", "time set day"]);
  assert.equal(find("/tp Miner_Wu 0 64 0")[0].target.line, "tp Miner_Wu 0 64 0");
  assert.equal(find("/eco").at(-1).name, "/economy:pay");
});

test("only what can be done now is offered", () => {
  const deeds = (able) => find("", able).filter(({ target }) => target.kind === "deed").map(({ target }) => target.id);
  assert.deepEqual(deeds(["start"]), ["start"]);
  assert.deepEqual(deeds([]), []);
});
