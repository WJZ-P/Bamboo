// Run with Node 24: node --test apps/desktop/scripts/test-console.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { logReader, logText, protectLog } from "../src/components/console/logSelection.ts";
import { bootstrapLogs, logBuffer } from "../src/state/logBootstrap.ts";

const line = (id, message = "loaded", level = "INFO") => ({ id, timestampMs: 1000, level, target: "internal", message });

test("catch-up batches respect clear, deduplicate live overlap and stay bounded", () => {
  const logs = logBuffer(3);
  logs.append([line(0), line(1), line(2)]);
  const paused = logs.read();
  logs.clear();
  assert.equal(logs.append([line(0), line(2)]), false);
  assert.deepEqual(logs.read(), []);
  assert.equal(logs.append([line(1), line(2), line(4)]), true);
  assert.deepEqual(logs.read(), [line(4)]);
  logs.append([line(4), line(5), line(6), line(7)]);
  assert.deepEqual(logs.read(), [line(5), line(6), line(7)]);
  assert.deepEqual(paused, [line(0), line(1), line(2)]);
});

test("a live batch racing the history request preserves the prefix and deduplicates overlap", async () => {
  const batches = [];
  let receive;
  await bootstrapLogs(async fn => { receive = fn; }, async () => {
    receive([line(3), line(4)]);
    return [line(0), line(1), line(3)];
  }, lines => batches.push(lines.map(l => l.id)), 3);
  receive([line(5)]);
  assert.deepEqual(batches, [[1, 3, 4], [5]]);
});

test("a failed history request still flushes pending and permits future events", async () => {
  let receive;
  const messages = [];
  await assert.rejects(bootstrapLogs(async fn => { receive = fn; }, async () => {
    receive([line(0), line(1), line(2)]);
    throw new Error("no history");
  }, lines => messages.push(...lines.map(l => l.id)), 2));
  receive([line(3)]);
  assert.deepEqual(messages, [1, 2, 3]);
});

test("filters by message and level as the bounded buffer rolls over", () => {
  let lines = [];
  const logs = logReader(() => lines, ["WARN", "ERROR"], "world", null);
  assert.equal(logs(), logs()); // useSyncExternalStore needs a stable snapshot
  lines = [line(1, "World"), line(4, "WORLD", "ERROR"), line(5, "noise", "TRACE")];
  assert.deepEqual(logs().visible, [lines[1]]);
  assert.equal(logs().trace, true);
  const previous = logs();
  lines = lines.concat(line(9, "world", "DEBUG"));
  assert.equal(logs().visible, previous.visible);
  assert.equal(logs().debug, true);
  lines = [line(11, "new world", "WARN"), line(12, "other", "ERROR")];
  assert.deepEqual(logs().visible, [lines[0]]);
  assert.equal(logs().trace, false);
  assert.equal(logs().debug, false);
  assert.equal(previous.visible[0].id, 4);
  lines = [];
  assert.deepEqual(logs().visible, []);
});

test("reading paused history survives eviction and counts only matching arrivals", () => {
  const paused = [line(1, "World", "WARN"), line(3)];
  let lines = paused;
  const logs = logReader(() => lines, ["WARN"], "world", paused);
  const original = logs();
  lines = lines.concat(line(10), line(11, "Other", "WARN"));
  assert.equal(logs(), original);
  lines = [line(42, "WORLD", "WARN"), line(43, "world", "ERROR")];
  assert.equal(logs().unread, 1);
  assert.equal(logs().unread, 1);
  lines = [line(99, "World again", "WARN")];
  assert.equal(logs().unread, 2);
  assert.equal(logs().lines, paused);
  assert.equal(logs().visible, original.visible);
  assert.equal(logReader(() => lines, null, "", null)().visible, lines);
});

test("a flood inspects just the newly appended messages", () => {
  let inspected = 0;
  const entry = id => ({ ...line(id), get message() { inspected++; return "test"; } });
  let lines = Array.from({ length: 10000 }, (_, i) => entry(i));
  const read = logReader(() => lines, null, "test", null);
  const paused = logReader(() => lines, null, "test", lines);
  read();
  paused();
  inspected = 0;
  for (let i = 10000; i < 10100; i++) {
    lines = lines.slice(1).concat(entry(i));
    assert.equal(read().visible.length, 10000);
    assert.equal(paused().visible[0].id, 0);
  }
  assert.equal(inspected, 200);
  assert.equal(paused().unread, 100);
});

test("text export preserves logical lines and excludes credentials and extra fields", () => {
  const privateValue = message => message.includes("fixture-private");
  const lines = [
    line(1, "你好！\r\nline two", "ERROR"),
    line(2, "BAMBOO_PANEL_TOKEN=do-not-copy"),
    line(3, 'forwardingSecret: "do-not-copy"'),
    line(4, "rcon.password=do-not-copy"),
    line(5, "management-server-secret=do-not-copy"),
    line(6, "Authorization: Bearer do-not-copy"),
    line(7, "plugin feedback: fixture-private"),
  ];
  const text = logText(lines, privateValue);
  assert.ok(text.startsWith("[1970-01-01T00:00:01.000Z] [ERROR] 你好！\n    line two\n"));
  assert.doesNotMatch(text, /do-not-copy|internal|fixture-private/);
  assert.equal(text.match(/敏感内容已隐藏/g).length, 6);
  assert.equal(protectLog("密码：do-not-copy", privateValue), "[敏感内容已隐藏]");
  assert.equal(logText([], privateValue), "");
});
