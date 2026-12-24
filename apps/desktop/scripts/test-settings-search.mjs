// Node 24: node --test apps/desktop/scripts/test-settings-search.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { setLanguage } from "../src/i18n/language.ts";
import { describe, fieldError, fieldOf, FIELDS, GROUPS, PARTS } from "../src/settings/fields.ts";
import { SETTING_NAMES } from "../src/settings/names.ts";
import { settingsSearch } from "../src/settings/settingsSearch.ts";

setLanguage("zh");
const find = (query) => settingsSearch(FIELDS, query).map((field) => field.key);

test("settings are found by the words people look for, in either language", () => {
  assert.equal(find("难度")[0], "difficulty");
  assert.equal(find("DIFFICULTY")[0], "difficulty");
  assert.equal(find("白名单")[0], "whiteList");
  assert.deepEqual(find("white-list"), ["whiteList"]);
  assert.equal(find("挂机")[0], "playerIdleTimeout");
  assert.ok(find("创造").includes("gameMode"));
  assert.deepEqual(find("  MAX-PLAYERS  进不来 "), ["maxPlayers"]);
  assert.deepEqual(find(" "), []);
  assert.deepEqual(find("fixture-secret"), []);
});

test("every setting has a place on the page, and the page has every setting", () => {
  const groups = new Set(GROUPS.map((group) => group.id));
  assert.deepEqual(FIELDS.filter((field) => !groups.has(field.group) || (field.part && !PARTS[field.part])).map((field) => field.key), []);
  assert.deepEqual(FIELDS.map((field) => field.key).sort(), Object.keys(SETTING_NAMES).sort());
});

test("bad values are told apart from special ones", () => {
  for (const key of ["spawnProtection", "playerIdleTimeout", "simulationDistance"]) {
    assert.equal(fieldError(fieldOf(key), { [key]: 0 }), null);
    assert.notEqual(fieldError(fieldOf(key), { [key]: -1 }), null);
  }
  assert.notEqual(fieldError(fieldOf("simulationDistance"), { simulationDistance: 33 }), null);
  assert.notEqual(fieldError(fieldOf("port"), { port: NaN }), null);
  assert.notEqual(fieldError(fieldOf("onlineMode"), { onlineMode: true, forwarding: "modern" }), null);
  assert.equal(fieldError(fieldOf("forwardingSecret"), { forwarding: "off", forwardingSecret: "" }), null);
  assert.notEqual(fieldError(fieldOf("forwardingSecret"), { forwarding: "modern", forwardingSecret: "" }), null);
  assert.equal(fieldError(fieldOf("generatorSettings"), { levelType: "normal", generatorSettings: "{" }), null);
  assert.notEqual(fieldError(fieldOf("generatorSettings"), { levelType: "flat", generatorSettings: "[1]" }), null);
});

test("values read like words, and a secret is never written out", () => {
  const said = [["difficulty", "easy"], ["whiteList", false], ["viewDistance", 10], ["playerIdleTimeout", 0], ["levelSeed", ""]]
    .map(([key, value]) => describe(fieldOf(key), value));
  assert.deepEqual(said, ["简单", "关", "10 区块", "不管", "空着"]);
  assert.equal(describe(fieldOf("forwardingSecret"), "fixture-secret").includes("fixture"), false);
});
