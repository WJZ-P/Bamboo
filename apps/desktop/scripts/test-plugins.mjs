// Node 24: node --test apps/desktop/scripts/test-plugins.mjs
import assert from "node:assert/strict";
import test from "node:test";

import { setLanguage } from "../src/i18n/language.ts";
import { commandText, pluginResults } from "../src/lib/plugins.ts";
import { pluginsView } from "../src/mock/plugins.ts";

setLanguage("zh");
const running = pluginsView("/plugins", true, 0, -1).plugins;
const stopped = pluginsView("/plugins", false, 0, -1).plugins;
const ids = (items, search, filter = "all") =>
  pluginResults(items, search, filter).visible.map(plugin => plugin.id);

test("case-insensitive multi-field plugin search includes version, author, description, permissions and channels", () => {
  for (const query of ["ZHUZI", "v3.2.1", "余额", "economy.admin", "coins:sync", "  bAO_zi   3.2.1 /PAY  "]) {
    assert.deepEqual(ids(running, query), ["economy"], query);
  }
  assert.deepEqual(ids(running, "矿石"), []);
  assert.deepEqual(ids(running, "互相等着"), ["chat-format", "teams"]);
});

test("registered commands support short and namespaced search, and exactly one leading slash for copy", () => {
  assert.equal(commandText("/money"), "/money");
  assert.equal(commandText("money"), "/money");
  assert.deepEqual(ids(running, "/money"), ["economy"]);
  assert.deepEqual(ids(running, "/ECONOMY:pay"), ["economy"]);
  assert.deepEqual(ids(running, "/shop", "disabled"), ["shops"]);
  // Even when a description mentions a command, a dry scan cannot confirm registration.
  assert.deepEqual(ids(stopped, "/hello"), []);
  assert.deepEqual(ids(stopped, "economy.admin"), []);
  assert.deepEqual(ids(stopped, "Zhuzi", "ready"), ["economy"]);
});

test("counts reflect the text query before narrowing to a single state", () => {
  const { visible, counts } = pluginResults(running, "economy", "troubled");
  assert.equal(counts.all, 3);
  assert.equal(counts.enabled, 1);
  assert.equal(counts.disabled, 1);
  assert.equal(counts.skipped, 1);
  assert.equal(counts.troubled, 2);
  assert.deepEqual(visible.map(p => p.id), ["shops", "quests"]);
  assert.deepEqual(ids(stopped, "economy", "skipped"), ["quests"]);
  assert.deepEqual(ids(stopped, "economy", "ready"), ["economy", "shops"]);
});

test("empty results and duplicate IDs keep distinct packages in source order", () => {
  const { counts } = pluginResults([], "", "all");
  assert.ok(Object.values(counts).every(n => n === 0));
  const a = running[0];
  const b = { ...a, source: { ...a.source, path: "/plugins/second" }, state: "skipped", reason: "duplicateId" };
  assert.deepEqual(pluginResults([a, b], a.id, "all").visible, [a, b]);
  assert.deepEqual(pluginResults([a, b], a.id, "skipped").visible, [b]);
});
