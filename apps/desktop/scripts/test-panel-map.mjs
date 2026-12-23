// The world map as pages of the web panel get it. Run against a freshly built headless binary; see
// lib/panel.mjs.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { inflateSync } from "node:zlib";

import { startPanel } from "./lib/panel.mjs";

const OVERWORLD = "minecraft:overworld";
const [GOLD, DIAMOND] = [30, 31];

/** The colour bytes of a tile, one a pixel. Bytes over 3 shifted right by two are map colours. */
function pixels(png) {
  const data = Buffer.from(png);
  assert.equal(data.subarray(1, 4).toString(), "PNG");
  const side = data.readUInt32BE(16);
  const packed = [];
  for (let at = 8; at < data.length; at += data.readUInt32BE(at) + 12) {
    if (data.toString("latin1", at + 4, at + 8) === "IDAT") packed.push(data.subarray(at + 8, at + 8 + data.readUInt32BE(at)));
  }
  const rows = inflateSync(Buffer.concat(packed));
  return { side, at: (x, z) => rows[z * (side + 1) + 1 + x] };
}

test("the map follows the saved world, running or not", { timeout: 240000 }, async (t) => {
  const { dir, url, headers, rpc, finished } = await startPanel(t, ["level-name=竹 world (1)"]);
  const ask = (tile, extra = {}) =>
    fetch(url + "map", { method: "POST", headers: { ...headers, ...extra }, body: JSON.stringify(tile) });
  const tile = async (level, x, z) => {
    const answer = await ask({ dim: OVERWORLD, level, x, z, version: 0 });
    if (answer.status === 204) return undefined;
    assert.equal(answer.status, 200);
    assert.equal(answer.headers.get("content-type"), "image/png");
    return pixels(await answer.arrayBuffer());
  };
  const index = (dim = OVERWORLD) => rpc("map_index", { dim });
  /** Wait until the map shows what is wanted, asking like an open page does. */
  const shows = async (what, check) => {
    for (let i = 0; i < 150; ++i) {
      await index();
      const picture = await tile(0, 0, 0);
      // Asked again: the picture may have been redrawn since the index before it.
      if (picture && check(picture)) return index();
      await delay(200);
    }
    assert.fail("the map never showed " + what);
  };
  const color = (wanted) => (picture) => picture.at(5, 6) >> 2 === wanted;

  assert.deepEqual(await index(), { dim: OVERWORLD, dims: [], world: "", regions: [], pending: 0 });
  assert.equal(await tile(0, 0, 0), undefined);

  const settings = await rpc("load_settings");
  await rpc("start_server", { settings });
  const run = async (line) => {
    for (let i = 0; ; ++i) {
      const { ok, output } = await rpc("run_command", { line });
      if (ok) return;
      assert.ok(i < 100, line + ": " + output);
      await delay(100);
    }
  };
  await run("forceload add 0 0");
  await run("fill 0 0 0 15 0 15 gold_block");
  await run("save-all flush");
  const first = await shows("the gold", color(GOLD));
  assert.deepEqual(first.dims, [OVERWORLD]);
  const version = (seen) => seen.regions.find(([x, z]) => x === 0 && z === 0)[2];
  assert.ok(Number.isSafeInteger(version(first)) && version(first) > 0);
  for (const [level, side] of [[0, 512], [1, 128], [2, 32]]) {
    const picture = await tile(level, 0, 0);
    assert.equal(picture.side, side);
    assert.equal(picture.at(0, 0) >> 2, GOLD);
  }

  const world = settings.levelName;
  assert.equal((await finished("create_backup", { world })).ok, true);
  await run("fill 0 0 0 15 0 15 diamond_block");
  await run("save-all flush");
  const second = await shows("the diamond", color(DIAMOND));
  assert.equal(second.world, first.world);
  assert.notEqual(version(second), version(first));
  assert.ok(existsSync(join(dir, "cache", "map", world, "minecraft", "overworld", "r.0.0.map")));

  // Only with the token, from this page, and only what the map lists.
  const wanted = { dim: OVERWORLD, level: 0, x: 0, z: 0, version: 0 };
  assert.equal((await ask(wanted, { authorization: "Bearer " + "x".repeat(64) })).status, 401);
  assert.equal((await ask(wanted, { origin: "http://elsewhere.test" })).status, 421);
  assert.equal((await fetch(url + "map", { method: "POST", body: "{}" })).status, 401);
  for (const dim of ["", "minecraft:..", "minecraft:../../..", "..:..", "minecraft:overworld/../overworld", "/etc:x"]) {
    assert.equal((await ask({ ...wanted, dim })).status, 204, dim);
    const none = await index(dim);
    assert.deepEqual([none.dims, none.regions, none.pending], [[OVERWORLD], [], 0], dim);
  }
  assert.equal((await ask({ ...wanted, x: -2147483648, z: 2147483647 })).status, 204);
  assert.ok((await ask({ ...wanted, x: 1e12 })).status >= 400);
  const bad = await ask({ ...wanted, level: 3 });
  assert.equal(bad.status, 400);
  assert.match((await bad.json()).en, /no level 3/);

  // A name set for the next start does not change which world is shown, up to the end of the save.
  const renamed = { ...settings, levelName: "next world" };
  assert.equal((await rpc("save_settings", { settings: renamed, expected: settings })).saved, true);
  assert.equal((await shows("the running world", color(DIAMOND))).world, first.world);
  await run("forceload add 0 0 255 255");
  const stopped = rpc("stop_server", {});
  let saving = 0;
  for (;;) {
    const seen = await index();
    const { state } = await rpc("get_snapshot");
    if (state === "stopped") break;
    if (state === "stopping") ++saving;
    assert.equal(seen.world, first.world, "the map of a server that is " + state);
  }
  await stopped;
  t.diagnostic("looked " + saving + " times during the save");
  assert.equal((await index()).world, "");
  assert.equal(await tile(0, 0, 0), undefined);
  assert.equal((await rpc("save_settings", { settings, expected: renamed })).saved, true);
  await shows("the diamond with the server stopped", color(DIAMOND));

  // A restored backup is another world: the old pictures are gone at once.
  const [backup] = await rpc("list_backups");
  assert.equal((await finished("restore_backup", { name: backup.name, world })).ok, true);
  const old = await tile(0, 0, 0);
  assert.ok(!old || color(GOLD)(old), "a picture of the replaced world");
  const restored = await shows("the gold again", color(GOLD));
  assert.notEqual(restored.world, first.world);
});
