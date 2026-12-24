// Node 24: node --test apps/desktop/scripts/test-state.mjs
import assert from "node:assert/strict";
import { test } from "node:test";

import { hrefTo, parseRoute } from "../src/app/route.ts";
import { mergeIslands, mergeRows, readCells, worldClock } from "../src/state/frames.ts";
import { createStore, follow } from "../src/state/store.ts";

const row = (n, x, health = 20) => [n, 0, x, 64, 0, health, 20, 20, 5, 30, 1, 0];
const frame = (rows) => ({ atMs: 1, rev: 1, dims: ["minecraft:overworld"], rows, stale: [] });

test("only the players who changed get a new object, and those who left are gone", () => {
  const first = mergeRows(new Map(), frame([row(1, 5), row(2, 9), row(3, 1)]));
  const second = mergeRows(first, frame([row(1, 5), row(2, 10)]));
  assert.equal(second.get(1), first.get(1));
  assert.notEqual(second.get(2), first.get(2));
  assert.equal(second.get(2).x, 10);
  assert.equal(second.has(3), false);
});

test("a player on a stuck island has no height or health", () => {
  const stuck = mergeRows(new Map(), frame([[7, 0, 8, null, 24, null, null, null, null, 40, 2, 0]])).get(7);
  assert.equal(stuck.y, null);
  assert.equal(stuck.health, null);
  const [asleep, dead] = [1, 2].map((flags) => mergeRows(new Map(), frame([[...row(1, 5).slice(0, 11), flags]])).get(1));
  assert.deepEqual([asleep.asleep, asleep.dead, dead.asleep, dead.dead], [true, false, false, true]);
});

const encode = (...cells) => {
  const bytes = new Uint8Array(cells.length * 6);
  const view = new DataView(bytes.buffer);
  cells.forEach(([x, z, mask], i) => {
    view.setInt16(i * 6, x, true);
    view.setInt16(i * 6 + 2, z, true);
    view.setUint16(i * 6 + 4, mask, true);
  });
  return btoa(String.fromCharCode(...bytes));
};
const island = (id, more = {}) => ({ id, dim: 0, players: [], state: "ok", entities: 1, chunks: 1, ...more });
const islands = (...list) => ({ atMs: 1, budgetMs: 50, threads: 4, dims: ["minecraft:the_end"], islands: list });

test("shapes stay while nothing is said, empty when told so, and shift by their origin", () => {
  assert.deepEqual(readCells(encode([-3, 2, 0xffff])), [{ x: -192, z: 128, chunks: 0xffff }]);
  assert.deepEqual(readCells(encode([1, 0, 1]), [40_000, -40_000]), [{ x: 40_001 * 64, z: -40_000 * 64, chunks: 1 }]);
  const first = mergeIslands(new Map(), islands(island(1, { cells: encode([0, 0, 1]) }), island(2)));
  assert.equal(first.get(1).dim, "minecraft:the_end");
  assert.deepEqual(first.get(2).cells, []);
  const second = mergeIslands(first, islands(island(1)));
  assert.equal(second.get(1).cells, first.get(1).cells);
  assert.equal(second.has(2), false, "gone from the frame is gone");
  assert.deepEqual(mergeIslands(second, islands(island(1, { cells: "" }))).get(1).cells, []);
});

test("the clock goes on by itself, over midnight, and stands still when told", () => {
  assert.deepEqual(worldClock({ day: 3, dayTime: 23_990, timeRunning: true }, 1000), { day: 4, dayTime: 10 });
  assert.deepEqual(worldClock({ day: 3, dayTime: 23_990, timeRunning: false }, 9e6), { day: 3, dayTime: 23_990 });
});

test("addresses survive a round trip and odd ones fall back to the overview", () => {
  const uuid = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
  assert.deepEqual(parseRoute(hrefTo("players", uuid)), { page: "players", rest: [uuid], query: {} });
  assert.deepEqual(parseRoute(hrefTo("plugins", "a b/ü.zip")).rest, ["a b/ü.zip"]);
  assert.deepEqual(parseRoute(hrefTo("perf", { at: "17" })), { page: "perf", rest: [], query: { at: "17" } });
  for (const odd of ["", "#", "#/", "#/nowhere/x", "#token"]) {
    assert.deepEqual([parseRoute(odd).page, parseRoute(odd).rest], ["home", []], odd);
  }
  assert.deepEqual(parseRoute("#/players/%E0%A4%A").rest, ["%E0%A4%A"], "a broken escape is not an error");
});

test("a push that arrives during the first read wins over the answer", async () => {
  const store = createStore("nothing");
  let push;
  let answer;
  const read = follow({
    listen: async (handler) => (push = handler),
    read: () => new Promise((resolve) => (answer = resolve)),
    accept: store.set,
  });
  const reading = read();
  await new Promise(setImmediate);
  push("pushed");
  answer("fetched");
  await reading;
  assert.equal(store.get(), "pushed");
  const again = read();
  await new Promise(setImmediate);
  answer("fetched later");
  await again;
  assert.equal(store.get(), "fetched later");
});
