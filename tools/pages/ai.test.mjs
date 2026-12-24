import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import MarkdownIt from "markdown-it";
import { pluginFiles } from "./ai.mjs";
import { apiReference } from "./api.mjs";
import { plugins } from "./events.mjs";
import { neverFunctions, pendingEvents, pendingFunctions } from "./wit.mjs";

process.chdir(fileURLToPath(new URL("../../", import.meta.url)));
const md = new MarkdownIt();
const api = apiReference(md.parse(readFileSync("docs/plugin-reference.md", "utf8"), {}), md);
const catalog = plugins("");
const files = pluginFiles(api, catalog, "native sample", "guest sample");

test("the AI index only links to generated Pages files and full text includes each part", () => {
  const links = [...files["llms.txt"].matchAll(/https:\/\/wjz-p\.github\.io\/Bamboo\/([\w./-]+)/g)];
  assert.equal(links.length, 4);
  for (const [, name] of links) {
    assert.ok(files[name], name);
    assert.ok(files["llms-full.txt"].includes(files[name]));
  }
  assert.throws(() => pluginFiles(api, { ...catalog, abi: "other" }, "", "example"), /ABI/);
});

test("AI references preserve native signatures and only advertise verified WASM bindings", () => {
  const methods = files["ai/api.txt"].split("\n## ").slice(1);
  const events = files["ai/events.txt"].split("\n## ").slice(1);
  assert.equal(methods.length, api.methods.length);
  assert.equal(events.length, catalog.events.length);
  for (const [i, text] of methods.entries()) {
    const method = api.methods[i];
    assert.ok(text.startsWith(method.name + " — "));
    assert.ok(text.includes(method.native));
    assert.equal(text.includes("WASM Rust:"), Boolean(method.wit));
    if (method.wit) assert.ok(text.includes(method.wit));
  }
  for (const [i, text] of events.entries()) {
    const event = catalog.events[i];
    assert.ok(text.includes("abi::" + event.key + ","));
    assert.ok(text.includes("cancellable=" + event.cancel));
    assert.equal(text.includes("WASM Rust:"), Boolean(event.callback));
    if (event.callback) assert.ok(text.includes(event.callback));
  }
});

test("perception and zombie target controls are shared, TargetChange remains cancellable in both runtimes", () => {
  for (const name of ["entity_target", "set_entity_target", "clear_entity_target", "entities_in", "raycast_entity"]) {
    const method = api.methods.find(entry => entry.name === name);
    assert.ok(method?.native.includes("fn " + name + "("), name);
    assert.ok(method.wit && method.wasm);
    assert.ok(files["ai/api.txt"].includes("## " + name + " — " + method.description + " [Native + WASM]"));
    assert.ok(files["ai/examples.txt"].includes("api." + name + "("));
  }
  const change = catalog.events.find(event => event.key === "TARGET_CHANGE");
  assert.ok(change.cancel);
  assert.match(change.callback, /on-target-change/);
});

test("combat calls and end-of-tick observations are shared", () => {
  const methods = api.methods.slice(api.methods.findIndex(m => m.name === "attribute"),
    api.methods.findIndex(m => m.name === "damage_source") + 1);
  assert.equal(methods.length, 34);
  assert.ok(methods.every(m => m.wasm && m.wit));
  const changes = catalog.events.filter(e => e.id >= 181 && e.id <= 204);
  assert.equal(changes.length, 24);
  assert.ok(changes.every(e => e.callback && !e.cancel && e.group === (e.id < 192 ? "player" : "entity")));
  assert.match(files["ai/examples.txt"], /api\.set_event_damage\(api\.event_damage\(\)\? \* 0\.5\)/);
});

test("native navigation, world controls, services and ledger keep their examples and platform labels", () => {
  const start = api.methods.findIndex(m => m.name === "can_navigate_to");
  const end = api.methods.findIndex(m => m.name === "currency_supply");
  assert.equal(end - start + 1, 66);
  const group = api.methods.slice(start, end + 1);
  for (const m of group) {
    assert.ok(m.wasm && m.wit);
    assert.ok(m.call.startsWith("api." + m.name + "("), m.name);
    assert.ok(files["ai/api.txt"].includes(m.native));
  }
  assert.match(files["ai/examples.txt"], /api\.add_goal\(entity, 2, 5, 42\)/);
  for (const sample of ["navigation", "services"]) {
    assert.ok(files["llms.txt"].includes("bamboo-plugin-test/tests/" + sample + ".rs"));
  }
});

test("the component catalog has one real import per shared function and one WIT payload per shared event", () => {
  assert.equal(api.methods.length, 349);
  assert.equal(catalog.events.length, 217);
  const absent = [...pendingFunctions, ...neverFunctions];
  const shared = api.methods.filter(m => !absent.includes(m.name));
  assert.equal(shared.length, api.methods.length - absent.length);
  assert.equal(new Set(shared.map(m => m.wit)).size, shared.length);
  for (const m of shared) {
    assert.ok(m.wasm && m.wit && m.wasmCall, m.name);
    assert.ok(files["ai/api.txt"].includes("WASM example: " + m.wasmCall));
  }
  for (const e of catalog.events.filter(e => !pendingEvents.has(e.key))) {
    assert.ok(e.callback && e.record, e.key);
    assert.ok(files["ai/events.txt"].includes("WIT payload: " + e.record));
  }
  for (const key of ["PRE_LOGIN", "LOGIN_VERDICT", "SERVER_LIST_PING", "PLUGIN_MESSAGE"]) {
    const event = catalog.events.find(e => e.key === key);
    assert.ok(!event.record.includes("reply:"), key);
    assert.ok(catalog.body.includes("registrar.event(kind::" + key));
  }
  assert.match(api.reply, /network-reply/);
  assert.equal(api.data.length, 6);
  assert.ok(api.data.every(text => files["ai/api.txt"].includes(text)));
  assert.match(catalog.body, /event\.deny_login/);
  assert.match(catalog.body, /event\.set_server_list/);
  // 还没接到组件的和不提供的，两张页面和给 AI 的文本都要说清楚。
  for (const name of absent) {
    const method = api.methods.find(m => m.name === name);
    assert.ok(!method.wit && !method.wasm, name);
    assert.ok(files["ai/api.txt"].includes("## " + name + " — " + method.description + " [Native only]"));
  }
  assert.equal([...api.body.matchAll(/data-runtime="native"/g)].length, absent.length);
  assert.equal([...api.body.matchAll(/组件插件不提供这个函数/g)].length, neverFunctions.size);
  assert.equal([...catalog.body.matchAll(/data-runtime="native"/g)].length, pendingEvents.size);
});
