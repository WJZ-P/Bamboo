import { test } from "node:test";
import assert from "node:assert/strict";
import { tickHealth } from "../src/lib/tickHealth.ts";

const sample = {
  targetTps: 10,
  phase: "running",
  stale: false,
  window: { ticks: 10, tps: 10, meanMspt: 4, peakMspt: 13 },
};

test("target depends on the actual tick rate, not a fixed 20", () => {
  assert.deepEqual(tickHealth(sample).tone, "green");
  assert.match(tickHealth(sample).label, /10.0 TPS · 4.0 ms/);
  assert.equal(tickHealth({ ...sample, targetTps: 11 }).tone, "gold");
  assert.equal(tickHealth({ ...sample, targetTps: 20 }).tone, "red");
});

test("distinguish startup, idle pause, freeze, sprint and lost samples", () => {
  assert.equal(tickHealth(null).label, "等待首刻");
  assert.equal(tickHealth({ ...sample, window: null }).label, "采样中…");
  assert.equal(tickHealth({ ...sample, phase: "emptyPaused" }).label, "空服暂停");
  assert.equal(tickHealth({ ...sample, phase: "frozen" }).label, "世界冻结");
  assert.equal(tickHealth({ ...sample, phase: "sprinting" }).label, "正在快进");
  assert.equal(tickHealth({ ...sample, stale: true }).label, "采样延迟");
});
