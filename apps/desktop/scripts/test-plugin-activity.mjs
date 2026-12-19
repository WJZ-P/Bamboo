// Node 24: node --test apps/desktop/scripts/test-plugin-activity.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { MAX_POLL_GAP_MS, pluginActivity } from "../src/lib/pluginActivity.ts";
import { pluginsView } from "../src/mock/plugins.ts";

const view = pluginsView("/plugins", true, 0, 10);
const plugin = view.plugins.find(item => item.id === "economy");
const incremented = {
  ...plugin,
  callbackCalls: plugin.callbackCalls + 50, callbackNanos: plugin.callbackNanos + 757000,
  asyncCalls: plugin.asyncCalls + 2, asyncNanos: plugin.asyncNanos + 82000,
};
function poll(record, receivedAt = 3500) {
  return { startedAtMs: 1234, receivedAt, view: { ...view, plugins: [record] } };
}
const previous = poll(plugin, 1000);
const current = poll(incremented);

test("compare actual elapsed time and distinct callback/task deltas by path, not array index", () => {
  const reordered = { ...current, view: { ...view, plugins: [view.plugins[0], incremented] } };
  const report = pluginActivity(previous, reordered);
  assert.equal(report.size, 1);
  assert.deepEqual(report.get(plugin.source.path), {
    seconds: 2.5,
    callbacks: { calls: 50, estimatedNanos: 757000 },
    background: { calls: 2, estimatedNanos: 82000 },
  });
});

test("waiting, stale samples, stopped scans, disconnection and new server generations have no window", () => {
  assert.equal(pluginActivity(null, current).size, 0);
  for (const change of [
    { startedAtMs: null }, { startedAtMs: 2345 },
    { receivedAt: NaN }, { receivedAt: 500 }, { receivedAt: 1000 }, { receivedAt: 1001 },
    { receivedAt: previous.receivedAt + MAX_POLL_GAP_MS + 1 },
    { view: { ...current.view, running: false } },
    { view: { ...current.view, directory: "/other" } },
    { view: { ...current.view, plugins: [] } },
  ]) assert.equal(pluginActivity(previous, { ...current, ...change }).size, 0);
  assert.equal(pluginActivity({ ...previous, view: { ...previous.view, running: false } }, current).size, 0);
});

test("replacement, counter rollback and invalid measurements reset the baseline", () => {
  for (const change of [
    { state: "disabled" }, { state: "ready" }, { state: "skipped" },
    { id: "other" }, { version: "1.3" }, { abi: "9" },
    { source: { ...plugin.source, target: "other" } }, { source: { ...plugin.source, path: "/other/path" } },
    { callbackCalls: 0 }, { callbackNanos: 0 }, { asyncCalls: 0 }, { asyncNanos: 0 },
    { callbackCalls: Infinity }, { callbackNanos: -1 }, { asyncNanos: 2 ** 54 },
  ]) assert.equal(pluginActivity(previous, poll({ ...incremented, ...change })).size, 0);
  const disabled = poll({ ...plugin, state: "disabled" }, 1000);
  assert.equal(pluginActivity(disabled, current).size, 0);
  const reset = poll({ ...plugin, callbackCalls: 0, callbackNanos: 0 });
  assert.equal(pluginActivity(previous, reset).size, 0);
  assert.equal(pluginActivity(reset, poll(incremented, 5600)).size, 1);
});

test("zero new calls differ from missing timing samples or a timer ending after its call", () => {
  const mixed = poll({ ...plugin, callbackCalls: plugin.callbackCalls + 3, asyncNanos: plugin.asyncNanos + 200 });
  const delta = pluginActivity(previous, mixed).get(plugin.source.path);
  assert.deepEqual(delta.callbacks, { calls: 3, estimatedNanos: null });
  assert.deepEqual(delta.background, { calls: 0, estimatedNanos: null });
  assert.equal(pluginActivity(previous, poll(plugin)).get(plugin.source.path).callbacks.calls, 0);
});
