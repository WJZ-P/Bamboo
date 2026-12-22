// Node 24: node --test apps/desktop/scripts/test-settings-search.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { describeDefault, FIELDS, fieldError, GROUPS } from "../src/settings/fields.ts";
import { incomingPatch } from "../src/settings/merge.ts";
import { settingsSearch } from "../src/settings/settingsSearch.ts";

const base = { port: 25566, maxPlayers: 20, logLevel: "info", forwardingSecret: "fixture-secret" };
const modified = { ...base, maxPlayers: 200, logLevel: "debug" };
const ids = result => result.results.map(field => field.key);

test("changed settings compare to the saved values, including non-default values", () => {
  assert.deepEqual(ids(settingsSearch(FIELDS, base, base, "", true, null)), []);
  const portReset = { ...modified, port: 25565 };
  const result = settingsSearch(FIELDS, base, portReset, "", true, null);
  assert.deepEqual(ids(result), ["port", "maxPlayers", "logLevel"]);
  assert.deepEqual([...result.dirtyKeys], ids(result));
});

test("query and changed-only mode combine without exposing values or altering global counts", () => {
  const find = query => settingsSearch(FIELDS, base, modified, query, true, null);
  assert.deepEqual(ids(find("  MAX-PLAYERS  在线 ")), ["maxPlayers"]);
  assert.deepEqual(ids(find("logLevel")), ["logLevel"]);
  assert.equal(find("logLevel").dirtyKeys.size, 2);
  assert.deepEqual(ids(find("server-port")), []);
  assert.deepEqual(ids(settingsSearch(FIELDS, base, modified, "fixture-secret", false, null)), []);
});

test("the gameplay settings are found by the words people look for", () => {
  const find = query => ids(settingsSearch(FIELDS, base, base, query, false, null));
  assert.equal(find("难度")[0], "difficulty");
  assert.ok(find("白名单").includes("whiteList"));
  assert.deepEqual(find("white-list"), ["whiteList"]);
  assert.deepEqual(find("挂机"), ["playerIdleTimeout"]);
  assert.ok(find("游戏模式").includes("gameMode"));
  assert.deepEqual(find("创造"), ["gameMode"]);
});

test("every setting belongs to a group and zero is accepted where it means off", () => {
  const groups = new Set(GROUPS.map(group => group.id));
  assert.deepEqual(FIELDS.filter(field => !groups.has(field.group)).map(field => field.key), []);
  assert.equal(new Set(FIELDS.map(field => field.key)).size, FIELDS.length);
  const field = key => FIELDS.find(item => item.key === key);
  for (const key of ["spawnProtection", "playerIdleTimeout", "simulationDistance"]) {
    assert.equal(fieldError(field(key), { [key]: 0 }), null);
    assert.notEqual(fieldError(field(key), { [key]: -1 }), null);
  }
  assert.notEqual(fieldError(field("simulationDistance"), { simulationDistance: 33 }), null);
  assert.equal(describeDefault(field("difficulty"), { difficulty: "easy" }), "简单");
  assert.equal(describeDefault(field("whiteList"), { whiteList: false }), "关");
});

test("incomplete numbers are dirty, matching the original while typing keeps focus until blur", () => {
  const draft = { ...base, port: NaN };
  assert.deepEqual(ids(settingsSearch(FIELDS, base, draft, "", true, null)), ["port"]);
  const active = settingsSearch(FIELDS, base, draft, "", true, "maxPlayers");
  assert.deepEqual(ids(active), ["port", "maxPlayers"]);
  assert.equal(active.dirtyKeys.size, 1);
  assert.deepEqual(ids(settingsSearch(FIELDS, base, draft, "server-port", true, "maxPlayers")), ["port"]);
});

test("after reviewing conflicts, only retained local edits count against the new base", () => {
  const current = { ...base, port: 25570, maxPlayers: 300 };
  const patched = { ...modified, ...incomingPatch(base, modified, current, new Set(["maxPlayers"])) };
  assert.deepEqual(ids(settingsSearch(FIELDS, current, patched, "", true, null)), ["logLevel"]);
});
