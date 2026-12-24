import { test } from "node:test";
import assert from "node:assert/strict";
import { explain, formatLasted, isWork, placeName, remedyOf, sideNotes, spotContents, thingName, topCosts } from "../src/lib/lag.ts";
import { tickHealth } from "../src/lib/tickHealth.ts";
import { demoLag } from "../src/mock/lag.ts";

const calm = demoLag(null, 0);

test("every cause reads as plain language with something to do about it", () => {
  const costs = ["entities", "redstone", "machines", "growth", "light", "functions", "plugins", "requests",
    "sending", "saving", "chunks", "queue", "other"];
  const causes = [
    { kind: "cpuElsewhere", percent: 88.2, program: "ffmpeg", programPercent: 80 },
    { kind: "cpuElsewhere", percent: 88.2, program: null, programPercent: 0 },
    { kind: "generating", chunks: 40 },
    { kind: "starved" },
    { kind: "diskSlow" },
    { kind: "plugin", name: "shop" },
    { kind: "function", name: "arena:loop" },
    { kind: "function", name: null },
    ...costs.map((cost) => ({ kind: "work", cost })),
  ];
  for (const cause of causes) {
    const { title, advice } = explain(cause);
    assert.ok(title.length > 3 && advice.length > 3, JSON.stringify(cause));
    assert.doesNotMatch(title + advice, /undefined|null|NaN|MSPT|线程/);
  }
  assert.match(explain(causes[0]).title, /88%.*ffmpeg/);
});

test("the heaviest place says what is there and who is near", () => {
  const { now } = demoLag("machines", 0);
  assert.match(placeName(now.place), /^下界里 Notch_Fan_With_16、Alex、Builder 等 7 人/);
  const lines = spotContents(now.spots[0]).join("\n");
  assert.match(lines, /漏斗矿车 3/);
  assert.match(lines, /漏斗 21480、红石比较器 960/);
  assert.match(lines, /附近的玩家：Notch_Fan_With_16、Alex/);
  assert.equal(thingName("mypack:golem"), "mypack:golem");
  assert.equal(topCosts(now)[0].name, "漏斗、熔炉这类机器");
  assert.ok(isWork(now));
  assert.ok(!isWork(demoLag("cpu", 0).now), "别的程序占 CPU 时不列各类活");
});

test("a bad connection is told apart from server lag", () => {
  assert.deepEqual(sideNotes(calm), []);
  const one = { ...calm, online: 5, laggy: [{ name: "Far", ms: 600 }] };
  assert.match(sideNotes(one)[0], /Far.*自己的网络/);
  const most = { ...calm, online: 3, laggy: [{ name: "A", ms: 600 }, { name: "B", ms: 500 }] };
  assert.match(sideNotes(most)[0], /服务器这边的网络/);
  assert.match(sideNotes({ ...calm, disk: { ms: 210.4, waiting: 3 } })[0], /硬盘很慢.*210 ms/);
});

test("the button points at the reason only while it lags", () => {
  const tick = { targetTps: 20, phase: "running", stale: false, window: { ticks: 20, tps: 20, meanMspt: 4, peakMspt: 5 } };
  assert.match(tickHealth(tick, demoLag("mobs", 0)).label, /看原因/);
  assert.match(tickHealth(tick, demoLag("past", 0)).label, /20.0 TPS/);
  assert.match(tickHealth({ ...tick, phase: "emptyPaused" }, demoLag("mobs", 0)).label, /空服暂停/);
});

test("durations stay short", () => {
  assert.equal(formatLasted(300), "1 秒");
  assert.equal(formatLasted(42_000), "42 秒");
  assert.equal(formatLasted(260_000), "4 分钟");
});

test("advice that names a setting or a plugin comes with a way there", () => {
  assert.equal(remedyOf({ kind: "plugin", name: "shop" }).page, "plugins");
  assert.equal(remedyOf({ kind: "generating", chunks: 4 }).page, "settings");
  assert.equal(remedyOf({ kind: "work", cost: "entities" }), null);
  const { now } = demoLag("mobs", 0);
  const busy = { ...now, costs: [{ kind: "plugins", ms: 100 }], plugins: [{ name: "shop", ms: 90 }] };
  assert.equal(topCosts(busy)[0].name, "插件（最多的是 shop）");
});
