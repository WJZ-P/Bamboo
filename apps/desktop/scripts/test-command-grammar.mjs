// Node 24: node --test apps/desktop/scripts/test-command-grammar.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { HINTS } from "../src/components/console/hints.ts";
import { pluginCommands } from "../src/components/console/pluginCommands.ts";
import { reader } from "../src/components/console/grammar.ts";

const load = (name) => JSON.parse(readFileSync(new URL(`../src/components/console/${name}.json`, import.meta.url), "utf8"));
const tree = load("tree");
const packed = load("names");
const split = (key) => packed[key].split(" ");
const known = {
  online: ["Alex", "Zhuzi", "Notch_Fan"], banned: ["Griefer99"], operators: ["Zhuzi"], whitelisted: ["Mochi"],
  dimensions: ["minecraft:overworld", "minecraft:the_nether"], plugins: new Map([["shops:shop", "Shops"], ["shop", "Shops"]]),
  names: { item: [...split("both"), ...split("item")], block: [...split("both"), ...split("block")], entity_type: split("entity_type"), mob_effect: split("mob_effect"), attribute: split("attribute") },
};
const read = reader(tree);
const at = (line, cursor = line.length) => read(line, cursor, known);
const offers = (line, cursor) => at(line, cursor).options.map(({ text }) => text);

test("whole commands read without a complaint", () => {
  for (const line of [
    "list", "time set day", "time set 6000", "time set 10s", "give Alex diamond_sword 3", "give @a[distance=..5] minecraft:stone[custom_name={text:\"a b\"}] 64",
    "gamemode creative Zhuzi", "tp Alex Zhuzi", "tp Alex 10 64 -20", "tp Alex ~ ~5 ~", "tp ~ ~ ~", "say 大家好 你们好", "kick Alex 别 闹", "effect give Alex speed 60 1 true",
    "execute as @a at @s run tp @s ~ ~1 ~", "execute in minecraft:the_nether if block 0 64 0 stone run say hi", "whitelist add Mochi", "xp add Alex 5 levels",
    "summon zombie 0 64 0 {CustomName:\"a b\"}", "shop open 3", "shops:shop", "w Alex hi there", "gamerule keep_inventory true", "tick rate 20", "plugins dev-restart",
    "scoreboard players set @a kills 3", "return run list", "data get entity Alex Inventory[0]",
  ]) {
    const { error, ready } = at(line);
    assert.equal(error, null, `${line}: ${error?.why}`);
    assert.ok(ready, `${line} should be ready`);
  }
});

test("what is wrong is pointed at", () => {
  const wrong = (line, from, why) => {
    const { error, ready } = at(line);
    assert.equal(error?.at, from, line);
    assert.match(error.why, why);
    assert.equal(ready, false);
  };
  wrong("giev Alex stone", 0, /没有「giev」/);
  wrong("time sett day", 5, /sett/);
  wrong("give Alex stoone 3", 10, /stoone/);
  wrong("give Alex stone many", 16, /不是数/);
  wrong("give Alex stone 0", 16, /最小是 1/);
  wrong("give Alex stone 1.5", 16, /不是整数/);
  wrong("give @e stone", 5, /只能选玩家/);
  wrong("gamemode god Alex", 9, /god/);
  wrong("list uuids now", 11, /多写/);
  wrong("tp Alex 10 up 3", 11, /不是坐标/);
  wrong("effect give Alex speed 60 300", 26, /最大是 255/);
});

test("half a command is neither wrong nor ready", () => {
  for (const line of ["", "ti", "time ", "time se", "give ", "give Al", "give Alex dia", "tp Alex 10 ", "tp Alex 10 64", "give Alex stone[", "execute as @a run ", "execute as @a run ti"]) {
    const { error, ready } = at(line);
    assert.equal(error, null, `${line}: ${error?.why}`);
    assert.equal(ready, false, line);
  }
});

test("completion follows the tree, the people and the game's names", () => {
  assert.equal(offers("ti")[0], "time");
  assert.deepEqual(offers("time set d"), ["day"]);
  assert.equal(at("time set d").options[0].hint, "天亮");
  assert.deepEqual(offers("give A"), ["Alex"]);
  assert.ok(offers("give Alex sword").includes("diamond_sword"));
  assert.ok(offers("give Alex minecraft:diamond_s").includes("diamond_sword"));
  assert.deepEqual(offers("pardon "), ["Griefer99"]);
  assert.deepEqual(offers("whitelist remove "), ["Mochi"]);
  assert.ok(offers("execute as @a run gi").includes("give"));
  assert.ok(offers("传送").includes("tp"));
  assert.deepEqual(offers("sho"), ["shops:shop"]);
  assert.deepEqual(offers("gamemode cr"), ["creative"]);
  assert.deepEqual(offers("tp Alex 10 "), ["~"]);
  assert.deepEqual(offers("list "), ["uuids"]);
  // 光标在中间时只看它前面的。
  assert.deepEqual(offers("gamemode cr Alex", 11), ["creative"]);
  const { from, more } = at("give Al").options[0];
  assert.deepEqual([from, more], [5, true]);
});

test("nothing is offered twice when several arguments fit", () => {
  for (const line of ["tp ", "execute as @a at @s run tp ", "teleport Al", "scoreboard players operation "]) {
    const found = offers(line);
    assert.ok(found.length > 0, line);
    assert.equal(new Set(found).size, found.length, line);
  }
});

test("the usage starts at what is being written", () => {
  assert.deepEqual(at("give ").usage, ["<玩家>", "<物品>", "[数量]"]);
  assert.deepEqual(at("give Alex ").usage, ["<物品>", "[数量]"]);
  assert.deepEqual(at("kick Al").usage, ["<玩家>", "[原因]"]);
  assert.deepEqual(at("list").usage, []);
});

test("every command has a line saying what it does, and none is left over", () => {
  const roots = tree.roots.map((index) => tree.nodes[index][0]);
  assert.deepEqual(roots.filter((name) => !HINTS[name]), []);
  for (const path of Object.keys(HINTS).filter((path) => path.includes(" "))) {
    const cut = path.lastIndexOf(" ") + 1;
    assert.ok(offers(path.slice(0, cut)).includes(path.slice(cut)), `${path} is not offered`);
  }
});

test("only commands of running plugins are offered, by literal names", () => {
  const plugin = (id, commands, rest = {}) => ({ id, name: id, state: "enabled", commands, ...rest });
  const of = (plugins, running = true) => [...pluginCommands({ running, plugins }).keys()];
  assert.deepEqual(of([plugin("first", ["help"]), plugin("second", ["help"])]), ["first:help", "help", "second:help"]);
  assert.deepEqual(of([plugin("first", ["go"])], false), []);
  assert.deepEqual(of(["ready", "skipped", "disabled"].map((state) => plugin("mock", ["go"], { state }))), []);
  const bad = ["", "UPPER", "ok bad", "a:b", "foo-bar", "foo\nbar", "/help", "@a"];
  assert.deepEqual(of([plugin("foo", bad), ...bad.map((id) => plugin(id, ["go"]))]), []);
  assert.equal(pluginCommands({ running: true, plugins: [plugin("a", ["go"], { name: " Shop " })] }).get("a:go"), "Shop");
});
