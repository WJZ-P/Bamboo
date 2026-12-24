// Who is online, where they are and how busy each island is, as pages of the web panel get it.
// Run against a freshly built headless binary; see lib/panel.mjs.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";

import { joinAs } from "./lib/bot.mjs";
import { startPanel } from "./lib/panel.mjs";

/** One open page: its event stream, sorted by event. */
async function openPage(t, url, headers) {
  const abort = new AbortController();
  const stream = await fetch(url + "events", { method: "POST", headers, signal: abort.signal });
  assert.ok(stream.ok);
  const queues = new Map();
  const last = new Map();
  let wake = () => {};
  const read = async () => {
    let buffer = "";
    for await (const text of stream.body.pipeThrough(new TextDecoderStream())) {
      const lines = (buffer + text).split("\n");
      buffer = lines.pop();
      for (const line of lines) {
        const [name, detail] = JSON.parse(line);
        if (!queues.has(name)) queues.set(name, []);
        queues.get(name).push(detail);
        last.set(name, line);
      }
      wake();
    }
  };
  read().catch(() => {});
  t.after(() => abort.abort());
  const take = (name, matches) => {
    const queue = queues.get(name) ?? [];
    while (queue.length) {
      const detail = queue.shift();
      if (matches(detail)) return detail;
    }
  };
  const nextEvent = async (name, matches, within) => {
    for (const deadline = Date.now() + within; ;) {
      const detail = take(name, matches);
      if (detail) return detail;
      const left = deadline - Date.now();
      if (left <= 0) return undefined;
      let timer;
      await new Promise(resolve => {
        wake = resolve;
        timer = setTimeout(resolve, left);
      });
      clearTimeout(timer);
    }
  };
  return {
    /** The next event of this name that fits. */
    next: async (name, matches = () => true, within = 20_000) => {
      const detail = await nextEvent("bamboo://" + name, matches, within);
      assert.ok(detail, "no such event; the last was " + last.get("bamboo://" + name)?.slice(0, 2000));
      return detail;
    },
    /** Nothing of this name for a while. */
    quiet: async (name, within) => {
      take("bamboo://" + name, () => false);
      assert.equal(await nextEvent("bamboo://" + name, () => true, within), undefined, name);
    },
    close: () => abort.abort(),
  };
}

/** Look at some topics as a window would, saying so again every ten seconds. Returns how to stop. */
async function look(t, rpc, client, topics) {
  await rpc("watch", { client, topics });
  const renew = setInterval(() => rpc("watch", { client, topics }).catch(() => {}), 10_000);
  t.after(() => clearInterval(renew));
  return () => {
    clearInterval(renew);
    return rpc("watch", { client, topics: [] });
  };
}

/** `[x, z, bits]` of every 64-block cell of an island. */
function cellsOf({ cells, origin = [0, 0] }) {
  const bytes = Buffer.from(cells, "base64");
  const list = [];
  for (let at = 0; at < bytes.length; at += 6) {
    list.push([bytes.readInt16LE(at) + origin[0], bytes.readInt16LE(at + 2) + origin[1], bytes.readUInt16LE(at + 4)]);
  }
  return list;
}

const chunksIn = (cells) =>
  cells.reduce((sum, [, , bits]) => sum + bits.toString(2).replaceAll("0", "").length, 0);

/** Is the chunk under a block position among the cells? */
const covers = (cells, x, z) => cells.some(([cx, cz, bits]) => {
  const [chunkX, chunkZ] = [Math.floor(x / 16), Math.floor(z / 16)];
  return cx === chunkX >> 2 && cz === chunkZ >> 2 && bits >> ((chunkZ & 3) * 4 + (chunkX & 3)) & 1;
});

function offlineUuid(name) {
  const bytes = createHash("md5").update("OfflinePlayer:" + name).digest();
  bytes[6] = bytes[6] & 0x0f | 0x30;
  bytes[8] = bytes[8] & 0x3f | 0x80;
  return bytes.toString("hex").replace(/(.{8})(.{4})(.{4})(.{4})(.{12})/, "$1-$2-$3-$4-$5");
}

// On a busy machine the ground may come seconds after the players, who would be kicked for floating.
const PATIENT = "allow-flight=true";

const DIMS = ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"];

test("players and islands reach the pages that watch them", { timeout: 120_000 }, async (t) => {
  const { dir, port, child, exit, url, headers, rpc, rejected } =
    await startPanel(t, ["gamemode=survival", "generate-structures=false", PATIENT]);
  const page = await openPage(t, url, headers);
  const command = (line) => rpc("run_command", { line });
  const before = await rpc("players");
  assert.deepEqual(before.players, []);
  assert.match(await rejected("survey_island", { id: 0 }), /没有在运行/);

  const server = await rpc("start_server", { settings: await rpc("load_settings") });
  const steve = await joinAs("Steve", port, server);
  const list = await page.next("players", frame => frame.players.length === 1);
  assert.ok(list.rev > before.rev);
  assert.deepEqual(await rpc("players"), list);
  const [info] = list.players;
  assert.deepEqual([info.name, info.uuid, info.mode, info.opLevel], ["Steve", offlineUuid("Steve"), "survival", 0]);
  assert.ok(Math.abs(Date.now() - info.joinedAtMs) < 60_000);

  // Nothing is sent while nobody says they are watching.
  await page.quiet("live-players", 1500);
  await page.quiet("islands", 0);
  const asked = Date.now();
  const stop = [await look(t, rpc, "one", ["players", "islands"])];
  const live = await page.next("live-players");
  assert.ok(Date.now() - asked < 5000, "the first frame comes quickly");
  assert.deepEqual([live.rev, live.dims, live.stale], [list.rev, DIMS, []]);
  const [row] = live.rows;
  assert.equal(live.rows.length, 1);
  assert.equal(row.length, 12);
  const [n, dim, x, y, z, health, maxHealth, food, level, ping, island, flags] = row;
  assert.deepEqual([n, dim, health, maxHealth, food, level, flags], [info.n, 0, 20, 20, 20, 0, 0]);
  assert.ok(y === -60 && ping >= 0, JSON.stringify(row));

  // The world has only just started: its chunks may take a moment.
  const first = await page.next("islands", ({ islands: [home] }) => home.cells && covers(cellsOf(home), x, z));
  assert.deepEqual([first.dims, first.budgetMs], [DIMS, 50]);
  assert.ok(first.threads >= 1 && Math.abs(Date.now() - first.atMs) < 60_000);
  const home = first.islands.find(({ id }) => id === island);
  assert.deepEqual([home.dim, home.players, home.state, home.debt], [0, [n], "ok", 0]);
  assert.equal(chunksIn(cellsOf(home)), home.chunks);
  assert.ok(!("origin" in home));
  // Chunks may still arrive for a moment. After that the shape is not repeated.
  const settled = await page.next("islands", ({ islands }) => islands.every(island => !("cells" in island)));
  assert.ok(settled.islands.every(({ tps, busyMs, peakMs }) => tps > 15 && 0 < busyMs && busyMs <= peakMs));
  // About once a second, later on a busy machine but never sooner.
  const apart = (await page.next("islands")).atMs - settled.atMs;
  assert.ok(apart > 900 && apart < 5000, apart + " ms apart");

  // Another window gets every shape, and so does one that opens its stream again.
  const whole = ({ islands }) => islands.every(island => "cells" in island);
  stop.push(await look(t, rpc, "two", ["islands"]));
  await page.next("islands", whole);
  const second = await openPage(t, url, headers);
  await second.next("islands", whole);
  second.close();

  await command("gamemode creative Steve");
  const creative = await page.next("players", ({ players }) => players[0].mode === "creative");
  assert.ok(creative.rev > list.rev && creative.players[0].n === n);
  await command("op Steve");
  await page.next("players", ({ players }) => players[0].opLevel === 4);
  await command("effect give Steve minecraft:health_boost infinite 4");
  await command("experience set Steve 30 levels");
  await page.next("live-players", ({ rows: [row] }) => row[6] === 40 && row[8] === 30);

  // Someone far away is on an island of their own, until they come over.
  const alex = await joinAs("Alex", port, server);
  await command("tp Alex 5000.5 -60 -4000.25");
  const both = await page.next("live-players", ({ rows }) => rows.some(row => row[2] > 4000));
  assert.equal(both.rev, (await rpc("players")).rev);
  const far = both.rows.find(row => row[2] > 4000);
  assert.deepEqual(far.slice(1, 5), [0, 5000.5, -60, -4000.3]);
  const split = await page.next("islands", ({ islands }) =>
    islands.length === 2 && islands.some(({ cells, players }) => cells && players.includes(far[0])));
  const away = split.islands.find(({ players }) => players.includes(far[0]));
  assert.ok(away.id !== island && covers(cellsOf(away), 5000, -4000));

  // Plains fill up with pigs and sheep on their own; without villages, golems only come when called.
  for (let i = 0; i < 3; i++) await command("execute at Alex run summon minecraft:iron_golem ~2 ~ ~");
  let survey, golems;
  do {
    survey = await rpc("survey_island", { id: away.id });
    golems = survey.kinds.find(({ id }) => id === "minecraft:iron_golem");
  } while (!(golems?.count >= 3));
  assert.deepEqual(golems, { id: "minecraft:iron_golem", count: 3 });
  assert.ok(Array.isArray(survey.spots) && Math.abs(Date.now() - survey.atMs) < 60_000);

  await command("execute in minecraft:the_nether run tp Alex 100.0 80 100.0");
  await page.next("live-players", ({ rows }) => rows.some(row => row[0] === far[0] && row[1] === 1 && row[2] === 100));
  await command("tp Alex Steve");
  await page.next("live-players", ({ rows }) => rows.length === 2 && rows[0][10] === rows[1][10]);
  await page.next("islands", ({ islands }) => islands.every(({ id }) => id !== away.id));
  assert.match(await rejected("survey_island", { id: away.id }), /这个岛刚刚没了/);

  await command("gamemode survival Alex");
  await command("kill Alex");
  await page.next("live-players", ({ rows }) => rows.some(row => row[0] === far[0] && row[5] === 0 && row[11] === 2));
  await alex.leave();
  const alone = await page.next("players", ({ players }) => players.length === 1);
  const last = await page.next("live-players", ({ rev }) => rev === alone.rev);
  assert.deepEqual(last.rows.map(([n]) => n), [n]);

  // Frames stop once every window has said it is done.
  for (const done of stop) await done();
  await new Promise(resolve => setTimeout(resolve, 1200));
  await page.quiet("live-players", 1500);
  await page.quiet("islands", 0);

  await rpc("stop_server", {});
  const none = await page.next("players", ({ players }) => players.length === 0);
  assert.ok(none.rev > alone.rev);
  assert.deepEqual(await rpc("players"), none);
  await steve.leave();

  // The panel itself restarts under a page that stays open: what it says now is newer.
  child.kill();
  await exit;
  const { rpc: restarted } = await startPanel(t, [], dir);
  const empty = await restarted("players");
  assert.deepEqual(empty.players, []);
  assert.ok(empty.rev > none.rev);
});

test("a server that keeps the world in one piece shows it as one island", { timeout: 120_000 }, async (t) => {
  const { dir, port, url, headers, rpc } = await startPanel(t, [PATIENT]);
  await writeFile(join(dir, "bamboo.toml"), "islands = false\n");
  const server = await rpc("start_server", { settings: await rpc("load_settings") });
  const page = await openPage(t, url, headers);
  await look(t, rpc, "one", ["players", "islands"]);
  const players = [await joinAs("Steve", port, server), await joinAs("Alex", port, server)];
  await rpc("run_command", { line: "tp Alex 5000 -60 5000" });
  const { rows } = await page.next("live-players", ({ rows }) => rows.length === 2 && rows.some(row => row[2] > 4000));
  assert.equal(rows[0][10], rows[1][10]);
  // Before anyone comes there is nothing on the island, and it is not listed.
  const { islands } = await page.next("islands", ({ islands: [all] }) =>
    all?.players.length === 2 && all.cells && covers(cellsOf(all), 5000, 5000));
  assert.equal(islands.length, 1);
  assert.ok(covers(cellsOf(islands[0]), 0, 0));
  assert.equal(chunksIn(cellsOf(islands[0])), islands[0].chunks);
  const { tps, busyMs } = (await page.next("islands")).islands[0];
  assert.ok(tps > 15 && busyMs > 0, `${tps} ${busyMs}`);
  const survey = await rpc("survey_island", { id: islands[0].id });
  assert.ok(survey.entities >= 0);
  for (const player of players) await player.leave();
  await rpc("stop_server", {});
});
