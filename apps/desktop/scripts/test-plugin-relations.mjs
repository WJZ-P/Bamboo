// Node 24: node --test apps/desktop/scripts/test-plugin-relations.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { pluginRelations } from "../src/lib/pluginRelations.ts";
import { pluginsView } from "../src/mock/plugins.ts";

const plugins = pluginsView("/plugins", true, 0, -1).plugins;
const find = id => plugins.find(plugin => plugin.id === id);
const economy = find("economy");
const shops = find("shops");
const quests = find("quests");

test("resolve required and optional declarations independently, without inventing version matches", () => {
  const edges = pluginRelations(plugins, shops);
  assert.equal(edges.required[0].target, economy);
  assert.equal(edges.optional[0].target, find("greeter"));
  assert.equal(edges.optional[1].issue, "missing");
  assert.equal(edges.optional[1].target, null);
  const [other] = pluginRelations(plugins, quests).required;
  assert.equal(other.requirement, ">=4");
  assert.equal(other.target.version, "3.2.1");
  assert.equal(other.target.state, "enabled");
});

test("reverse links retain the declaring plugin, requirement and optional flag, including skipped entries", () => {
  const edges = pluginRelations(plugins, economy);
  assert.deepEqual(edges.dependents.map(d => d.target), [shops, quests]);
  assert.equal(edges.dependents[1].requirement, ">=4");
  const [optional] = pluginRelations(plugins, find("greeter")).dependents;
  assert.equal(optional.target, shops);
  assert.equal(optional.optional, true);
});

test("duplicates and fallback IDs never link to a guessed package", () => {
  const duplicate = { ...economy, source: { ...economy.source, path: "/plugins/other" } };
  const all = [shops, economy, duplicate];
  assert.equal(pluginRelations(all, shops).required[0].issue, "duplicate");
  assert.equal(pluginRelations(all, shops).required[0].target, null);
  assert.equal(pluginRelations(all, economy).ambiguous, true);
  assert.deepEqual(pluginRelations(all, economy).dependents, []);
  for (const reason of ["manifest", "duplicateId"]) {
    const broken = { ...economy, state: "skipped", reason };
    assert.equal(pluginRelations([shops, broken], shops).required[0].target, null);
    assert.equal(pluginRelations([shops, broken], broken).ambiguous, true);
  }
});

test("re-evaluate after rescanning, including cycles and self references", () => {
  const cycle = pluginRelations(plugins, find("teams"));
  assert.equal(cycle.required[0].target, find("chat-format"));
  assert.equal(cycle.dependents[0].target, find("chat-format"));
  const self = { ...economy, dependencies: shops.dependencies.slice(0, 1) };
  assert.equal(pluginRelations([self], self).required[0].issue, "self");
  assert.equal(pluginRelations([shops], shops).required[0].issue, "missing");
  const scan = pluginsView("/other", false, 0, -1).plugins;
  const result = pluginRelations(scan, scan.find(plugin => plugin.id === "shops"));
  assert.equal(result.required[0].target.state, "ready");
  assert.equal(result.required[0].target.source.path, "/other/economy.zip");
});
