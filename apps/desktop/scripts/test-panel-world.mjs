// The world, its players and its settings, changed from the web panel while the server runs.
// Run against a freshly built headless binary; see lib/panel.mjs.
import assert from "node:assert/strict";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { createConnection } from "node:net";
import { join } from "node:path";
import { test } from "node:test";

import { joinAs } from "./lib/bot.mjs";
import { startPanel } from "./lib/panel.mjs";

const OVERWORLD = "minecraft:overworld";

// Long enough for a machine busy with other builds. What is there sooner is taken at once.
const until = async (what, look, within = 60_000) => {
  for (const deadline = Date.now() + within; Date.now() < deadline;) {
    const found = await look();
    if (found) return found;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.fail("not in time: " + what);
};

/** Follow the event stream like an open page and keep what came, by event. */
async function openPage(t, { url, headers }) {
  const abort = new AbortController();
  const stream = await fetch(url + "events", { method: "POST", headers, signal: abort.signal });
  const seen = {};
  (async () => {
    let buffer = "";
    for await (const text of stream.body.pipeThrough(new TextDecoderStream())) {
      const lines = (buffer + text).split("\n");
      buffer = lines.pop();
      for (const line of lines) {
        const [name, detail] = JSON.parse(line);
        (seen[name.replace("bamboo://", "")] ??= []).push(detail);
      }
    }
  })().catch(() => {});
  t.after(() => abort.abort());
  return {
    /** The first event of this name from now on that fits. */
    next: (name, fits = () => true) => {
      const from = seen[name]?.length ?? 0;
      return until(name, () => seen[name]?.slice(from).find(fits));
    },
    all: (name) => seen[name] ?? [],
  };
}

const property = async (dir, key) => {
  const text = await readFile(join(dir, "server.properties"), "utf8");
  return text.split("\n").find((line) => line.startsWith(key + "="))?.slice(key.length + 1);
};

const timeline = async (rpc, ...kinds) => {
  const { events } = await rpc("timeline", { before: null, limit: 100, kinds });
  return events.reverse().map(({ id: _, atMs: __, kind: ___, ...rest }) => rest);
};

/** What the server list shows. */
async function ping(port, protocol) {
  const socket = createConnection(port, "127.0.0.1");
  const varint = (value) => {
    const bytes = [];
    for (value >>>= 0; value > 0x7f; value >>>= 7) bytes.push((value & 0x7f) | 0x80);
    return Buffer.from([...bytes, value]);
  };
  const packet = (...parts) => {
    const body = Buffer.concat(parts);
    return Buffer.concat([varint(body.length), body]);
  };
  const host = Buffer.from("127.0.0.1");
  socket.write(packet(varint(0), varint(protocol), varint(host.length), host, Buffer.from([port >> 8, port & 255]), varint(1)));
  socket.write(packet(varint(0)));
  let data = Buffer.alloc(0);
  for await (const chunk of socket) {
    data = Buffer.concat([data, chunk]);
    const text = data.toString();
    const start = text.indexOf("{");
    try {
      const status = JSON.parse(text.slice(start));
      socket.destroy();
      return status;
    } catch {
      // More to come.
    }
  }
}

test("the world is seen and changed from the panel", async (t) => {
  const panel = await startPanel(t, ["level-seed=-4611686018427387905", "difficulty=easy"]);
  const { rpc, rejected, dir } = panel;
  const settings = await rpc("load_settings");

  // Nothing there yet.
  const none = await rpc("world_info");
  assert.deepEqual([none.source, none.name, none.difficulty, none.dims], ["none", "world", "easy", []]);
  const defaults = await rpc("game_rules");
  assert.ok(defaults.every((rule) => rule.value === rule.default));
  assert.match(await rejected("change_world", { change: { kind: "time", to: "day" } }), /没有在运行/);
  await rejected("say", { text: "hi", place: "chat", to: null });
  await rejected("save_world");

  await rpc("start_server", { settings });
  const page = await openPage(t, panel);
  const world = await rpc("world_info");
  assert.equal(world.source, "running");
  // A number would have lost its last digits.
  assert.equal(world.seed, "-4611686018427387905");
  assert.deepEqual(world.dims.map((dim) => dim.id), [OVERWORLD, "minecraft:the_nether", "minecraft:the_end"]);
  assert.equal(world.borders.length, 3);
  assert.ok(world.dayTime >= 0 && world.dayTime < 24000 && world.timeRunning);

  const change = (change) => rpc("change_world", { change });
  const pushed = page.next("world", (world) => world.weather === "thunder");
  const stormy = await change({ kind: "weather", to: "thunder" });
  assert.equal(stormy.weather, "thunder");
  assert.ok(stormy.weatherLeftTicks > 0);
  await pushed;
  assert.ok(Math.abs((await change({ kind: "time", to: "noon" })).dayTime - 6000) < 1200);
  assert.equal((await change({ kind: "difficulty", to: "hard" })).difficulty, "hard");
  assert.equal((await change({ kind: "defaultMode", to: "creative" })).defaultMode, "creative");
  const at = { dim: OVERWORLD, x: 100.5, y: 70, z: -20.5 };
  assert.deepEqual((await change({ kind: "spawn", at })).spawn, { dim: OVERWORLD, x: 100, y: 70, z: -21 });
  const shrinking = await change({ kind: "border", dim: OVERWORLD, size: 500, center: [10, -10], seconds: 60 });
  const [border] = shrinking.borders;
  assert.deepEqual([border.x, border.z, border.targetSize], [10, -10, 500]);
  assert.ok(border.size > 500 && border.leftMs > 30_000 && border.leftMs <= 60_000);
  assert.equal(shrinking.borders[1].size, 59999968);
  assert.equal((await change({ kind: "autosave", on: false })).autosave, false);
  // Doing the same again is fine and leaves no second entry.
  await change({ kind: "autosave", on: false });
  await change({ kind: "rule", id: "minecraft:keep_inventory", value: true });
  await change({ kind: "rule", id: "minecraft:random_tick_speed", value: 9 });
  for (const bad of [
    { kind: "rule", id: "minecraft:keep_inventory", value: 1 },
    { kind: "rule", id: "minecraft:random_tick_speed", value: -5 },
    { kind: "rule", id: "nope", value: true },
    { kind: "time", to: 24000 },
    { kind: "spawn", at: { ...at, dim: "the moon" } },
    { kind: "border", dim: OVERWORLD, size: 0, center: [0, 0], seconds: 0 },
  ]) await rejected("change_world", { change: bad });

  const rule = async (id) => (await rpc("game_rules")).find((rule) => rule.id === id);
  assert.deepEqual(await rule("minecraft:random_tick_speed"), {
    id: "minecraft:random_tick_speed", category: "updates", value: 9, default: 3, min: 0, max: 2147483647,
  });
  assert.equal((await rule("minecraft:keep_inventory")).value, true);

  // A command from the console shows up on its own and names the console.
  const cleared = page.next("world", (world) => world.weather === "clear");
  await rpc("run_command", { line: "weather clear" });
  await cleared;

  // The settings page's difficulty and mode followed, so nothing waits for a restart.
  await until("the files", async () => (await property(dir, "gamemode")) === "creative");
  assert.deepEqual((await rpc("get_snapshot")).waiting, []);

  const saved = Date.now();
  const { tookMs } = await rpc("save_world");
  assert.ok(tookMs >= 0);
  assert.ok((await stat(join(dir, "world", "level.dat"))).mtimeMs >= saved - 2000);
  assert.ok((await rpc("world_info")).lastSavedMs >= saved - 2000);
  const { size } = await until("the size", async () => {
    const world = await rpc("world_info");
    return world.size && world;
  });
  assert.ok(size.bytes > 0 && size.diskFree > 0 && size.atMs > 0);

  const by = { kind: "panel" };
  const changes = await until("the console's change", async () => {
    const changes = await timeline(rpc, "changed");
    return changes.some((change) => change.by.kind === "console") && changes;
  });
  const [thunder, noon, ...rest] = changes;
  assert.deepEqual([thunder.by, thunder.what, thunder.to], [by, "weather", "thunder"]);
  assert.deepEqual([noon.what, noon.to], ["time", "6000"]);
  assert.deepEqual(rest.map(({ by, area, what, to }) => [by.kind, area, what, to]), [
    ["panel", "world", "difficulty", "hard"],
    ["panel", "world", "defaultMode", "creative"],
    ["panel", "world", "spawn", OVERWORLD + " 100 70 -21"],
    ["panel", "world", "border", OVERWORLD + " 500 10 -10"],
    ["panel", "world", "autosave", "false"],
    ["panel", "rule", "minecraft:keep_inventory", "true"],
    ["panel", "rule", "minecraft:random_tick_speed", "9"],
    ["console", "world", "weather", "clear"],
  ]);

  // Stopped, the save says the same.
  await rpc("stop_server", {});
  const still = await rpc("world_info");
  assert.deepEqual(
    [still.source, still.seed, still.weather, still.difficulty, still.defaultMode, still.spawn, still.timeRunning],
    ["saved", world.seed, "clear", "hard", "creative", { dim: OVERWORLD, x: 100, y: 70, z: -21 }, false],
  );
  assert.deepEqual([still.borders[0].x, still.borders[0].targetSize, still.dims], [10, 500, []]);
  assert.equal((await rule("minecraft:random_tick_speed")).value, 9);

  // Difficulty and mode were written back, so the next start keeps them. The settings page's old
  // copy does not get in the way.
  assert.deepEqual([await property(dir, "difficulty"), await property(dir, "gamemode")], ["hard", "creative"]);
  await rpc("start_server", { settings });
  const again = await rpc("world_info");
  assert.deepEqual([again.difficulty, again.defaultMode, again.autosave], ["hard", "creative", true]);
  await rpc("stop_server", {});
});

test("a server resting with nobody online holds the clock and still answers", async (t) => {
  const panel = await startPanel(t, ["pause-when-empty-seconds=1"]);
  const { rpc } = panel;
  await rpc("start_server", { settings: await rpc("load_settings") });
  const page = await openPage(t, panel);
  const { dayTime } = await until("the rest", async () => {
    const world = await rpc("world_info");
    return !world.timeRunning && world;
  });
  // Nothing moves, so nothing is pushed until the next sync is due.
  await page.next("world", (world) => !world.timeRunning);
  // On a slow machine the size of the world or the last chunks may still come in; those are news.
  const from = page.all("world").length - 1;
  const begun = Date.now();
  await new Promise((resolve) => setTimeout(resolve, 6000));
  const pushed = page.all("world").slice(from).map((world) => JSON.stringify(world));
  const repeated = pushed.filter((world, i) => world === pushed[i - 1]).length;
  const syncs = 1 + Math.floor((Date.now() - begun) / 10_000);
  assert.ok(repeated <= syncs, `${repeated} pushes without news`);
  assert.ok(pushed.every((world) => JSON.parse(world).dayTime === dayTime));
  assert.equal((await rpc("world_info")).dayTime, dayTime);
  const night = await rpc("change_world", { change: { kind: "time", to: "night" } });
  assert.deepEqual([night.dayTime, night.timeRunning], [13000, false]);
  await rpc("save_world");
  await rpc("stop_server", {});
});

test("players are acted on by uuid, and nothing said becomes a command", async (t) => {
  const { rpc, rejected, port, dir, ...panel } = await startPanel(t, []);
  await rpc("start_server", { settings: await rpc("load_settings") });
  const snapshot = await rpc("get_snapshot");
  const alex = await joinAs("Alex", port, snapshot);
  const steve = await joinAs("Steve", port, snapshot);
  const { players } = await until("both", async () => {
    const list = await rpc("players");
    return list.players.length === 2 && list;
  });
  const [a, s] = ["Alex", "Steve"].map((name) => players.find((player) => player.name === name).uuid);
  const nobody = "11111111-2222-4333-8444-555555555555";
  const act = (uuids, action) => rpc("player_action", { uuids, action });

  const line = "/op Alex\n/stop @a §c";
  assert.deepEqual(await rpc("say", { text: line, place: "chat", to: null }), { reached: 2 });
  assert.deepEqual(await rpc("say", { text: "one", place: "title", to: [s, nobody, "?"] }), { reached: 1 });
  assert.deepEqual(await rpc("say", { text: "nobody", place: "bar", to: [] }), { reached: 0 });
  await rejected("say", { text: "  ", place: "chat", to: null });
  assert.deepEqual(await act([a, a, nobody, "junk"], { kind: "message", text: "/deop @a" }), {
    done: [a],
    failed: [{ uuid: "junk", why: "offline" }, { uuid: nobody, why: "offline" }],
  });
  assert.deepEqual((await act([a, s], { kind: "mode", to: "spectator" })).done, [a, s]);
  await until("the modes", async () => (await rpc("players")).players.every((player) => player.mode === "spectator"));

  await rpc("watch", { client: "test", topics: ["players"] });
  const page = await openPage(t, panel);
  const where = async (fits) => {
    const list = await rpc("players");
    const { n } = list.players.find((player) => player.uuid === a);
    await page.next("live-players", (frame) => {
      const row = frame.rows.find((row) => row[0] === n);
      return row && row[3] !== null && fits(frame.dims[row[1]], row[2], row[3], row[4]);
    });
  };
  const nether = { dim: "minecraft:the_nether", x: 20.5, y: 90, z: 30.5 };
  let there = where((dim, x, y, z) => dim === nether.dim && x === 20.5 && z === 30.5);
  assert.deepEqual((await act([a], { kind: "teleport", to: { place: nether } })).done, [a]);
  await there;
  there = where((dim) => dim === OVERWORLD);
  assert.deepEqual((await act([a], { kind: "teleport", to: { player: s } })).done, [a]);
  await there;
  assert.deepEqual((await act([a], { kind: "teleport", to: "spawn" })).done, [a]);
  assert.deepEqual((await act([a], { kind: "teleport", to: { player: nobody } })).failed, [{ uuid: a, why: "noPlace" }]);
  await rejected("player_action", { uuids: [a], action: { kind: "teleport", to: { place: { ...nether, x: 4e7 } } } });

  await rejected("player_action", { uuids: [a], action: { kind: "ban", reason: "", untilMs: 5, withIp: false } });
  const untilMs = Math.floor(Date.now() / 1000) * 1000 + 3_600_000;
  const reason = "拆家 \"\\ @a\n/op Alex";
  assert.deepEqual((await act([a], { kind: "ban", reason, untilMs, withIp: true })).done, [a]);
  const rosters = await rpc("rosters", { change: null });
  assert.deepEqual([rosters.operators, rosters.whitelistOn], [[], false]);
  assert.deepEqual(rosters.bans.map(({ id, name, reason, expiresAtMs }) => [id, name, reason, expiresAtMs]), [[a, "Alex", reason, untilMs]]);
  assert.deepEqual(rosters.ipBans.map(({ ip, expiresAtMs }) => [ip, expiresAtMs]), [["127.0.0.1", untilMs]]);
  // The other one was on the same address.
  await until("nobody", async () => (await rpc("players")).players.length === 0);
  await rpc("rosters", { change: { list: "ipBans", add: false, ip: "127.0.0.1" } });
  await assert.rejects(joinAs("Alex", port, snapshot));
  // Logins see a changed list a tick later.
  const back = await until("Steve is let in", () => joinAs("Steve", port, snapshot).catch(() => null));
  await until("Steve", async () => (await rpc("players")).players.length === 1);
  assert.deepEqual((await act([s], { kind: "kick", reason: "bye" })).done, [s]);
  await until("nobody", async () => (await rpc("players")).players.length === 0);

  const change = (change) => rpc("rosters", { change });
  await change({ list: "bans", add: true, name: "Alex", untilMs: untilMs + 1000 });
  assert.equal((await rpc("rosters", {})).bans[0].expiresAtMs, untilMs + 1000);
  assert.equal((await change({ list: "whitelist", enabled: true })).whitelistOn, true);
  await until("the switch in the file", async () => (await property(dir, "white-list")) === "true");
  await rejected("rosters", { change: { list: "operators", enabled: true } });
  await rejected("rosters", { change: { list: "bans", add: true, name: "Alex", untilMs: 5 } });

  const by = { kind: "panel" };
  assert.deepEqual(await timeline(rpc, "said"), [
    { by, text: line }, { by, text: "one" }, { by, text: "→ Alex: /deop @a" },
  ]);
  const lists = await timeline(rpc, "roster");
  assert.deepEqual(lists.slice(0, 3), [
    { by, list: "bans", add: true, name: "Alex" },
    { by, list: "ipBans", add: true, name: "Alex" },
    { by, list: "ipBans", add: false, name: "127.0.0.1" },
  ]);
  assert.deepEqual((await timeline(rpc, "changed")).at(-1), {
    by, area: "settings", what: "whiteList", from: "false", to: "true",
  });
  await Promise.all([alex.leave(), steve.leave(), back.leave()]);
  await rpc("stop_server", {});
});

test("a hardcore world leaves the saved difficulty for the next one", async (t) => {
  const { rpc, rejected, dir } = await startPanel(t, ["hardcore=true", "difficulty=normal"]);
  const settings = await rpc("load_settings");
  await rpc("start_server", { settings });
  const begun = Date.now();
  const next = { ...settings, levelName: "second", difficulty: "easy", motd: "x" };
  const saved = await rpc("save_settings", { settings: next, expected: settings });
  // It does not wait for the world to take up what it will not: that would be 30 seconds.
  assert.ok(Date.now() - begun < 25_000);
  assert.deepEqual([saved.settings, saved.applied, saved.waiting.sort()], [next, ["motd"], ["difficulty", "levelName"]]);
  assert.match(await rejected("change_world", { change: { kind: "difficulty", to: "easy" } }), /极限模式/);
  assert.equal((await rpc("world_info")).difficulty, "hard");
  assert.equal(await property(dir, "difficulty"), "easy");
  await rpc("stop_server", {});
  assert.equal(await property(dir, "difficulty"), "easy");

  // A save that cannot be read is not the same as no world.
  assert.equal((await rpc("world_info")).source, "none");
  await mkdir(join(dir, "second"));
  await writeFile(join(dir, "second", "level.dat"), "broken");
  assert.match(await rejected("world_info"), /读不出来/);
  assert.match(await rejected("game_rules"), /读不出来/);
});

test("settings a running server can take up are in use at once", async (t) => {
  const { rpc, rejected, port, dir } = await startPanel(t, []);
  const settings = await rpc("load_settings");
  assert.equal(settings.publicAddress, "");
  await rpc("start_server", { settings });
  const { protocolVersion } = await rpc("get_snapshot");

  const next = {
    ...settings, motd: "新的 \\ § 名字", maxPlayers: 7, viewDistance: 5, simulationDistance: 4, difficulty: "hard",
    allowFlight: true, playerIdleTimeout: 30, publicAddress: "mc.example.com", levelSeed: "9", entityThreads: 2,
  };
  const saved = await rpc("save_settings", { settings: next, expected: settings });
  assert.equal(saved.saved, true);
  assert.deepEqual(saved.settings, next);
  assert.deepEqual(saved.waiting, ["entityThreads"]);
  assert.deepEqual(saved.applied.sort(), [
    "allowFlight", "difficulty", "maxPlayers", "motd", "playerIdleTimeout", "publicAddress", "simulationDistance",
    "viewDistance",
  ]);
  const snapshot = await rpc("get_snapshot");
  assert.deepEqual([snapshot.waiting, snapshot.maxPlayers], [["entityThreads"], 7]);
  const status = await ping(port, protocolVersion);
  assert.deepEqual([JSON.stringify(status.description).includes("名字"), status.players.max], [true, 7]);
  assert.equal((await rpc("world_info")).difficulty, "hard");
  assert.match(await readFile(join(dir, "bamboo.toml"), "utf8"), /^public_address = "mc.example.com"$/m);

  // Commands change the same things. They need no restart, and an old copy does not undo them.
  await rpc("run_command", { line: "setidletimeout 5" });
  await rpc("run_command", { line: "whitelist on" });
  const now = await until("the commands in the file", async () => {
    const now = await rpc("current_settings");
    return now.whiteList && now.playerIdleTimeout === 5 && now;
  });
  assert.deepEqual((await rpc("get_snapshot")).waiting, ["entityThreads"]);
  const stale = await rpc("save_settings", { settings: { ...next, motd: "x" }, expected: next });
  assert.deepEqual([stale.saved, stale.settings.whiteList], [false, true]);

  // Several saves and commands at once: each lands on the others' result or is refused.
  const attempts = await Promise.all([1, 2, 3, 4, 5].map(async (value) => {
    if (value % 2) await rpc("run_command", { line: "setidletimeout " + (10 + value) });
    return rpc("save_settings", { settings: { ...now, maxPlayers: 20 + value }, expected: now });
  }));
  assert.ok(attempts.filter((attempt) => attempt.saved).length <= 1);
  const settled = await until("the last command", async () => {
    const current = await rpc("current_settings");
    return [11, 13, 15].includes(current.playerIdleTimeout) && current;
  });
  assert.equal(settled.whiteList, true);

  // Putting it back leaves nothing waiting.
  const undone = await rpc("save_settings", {
    settings: { ...settled, entityThreads: settings.entityThreads }, expected: settled,
  });
  assert.deepEqual([undone.saved, undone.waiting], [true, []]);
  assert.deepEqual((await rpc("get_snapshot")).waiting, []);
  for (const bad of [{ publicAddress: "a b" }, { maxPlayers: 0 }]) {
    await rejected("save_settings", { settings: { ...undone.settings, ...bad }, expected: undone.settings });
  }

  const changed = (await timeline(rpc, "changed")).map(({ by, what, from, to }) => [by.kind, what, from, to]);
  assert.ok(changed.some((entry) => entry.join() === "panel,maxPlayers,20,7"));
  assert.ok(changed.some((entry) => entry.join() === "panel,publicAddress,,mc.example.com"));
  assert.ok(changed.some((entry) => entry.join() === "console,whiteList,false,true"));
  assert.ok(changed.some((entry) => entry.join() === "console,playerIdleTimeout,30,5"));

  // After a restart it all comes from the files.
  const restarted = await rpc("restart_server", { settings: undone.settings });
  assert.deepEqual([restarted.waiting, restarted.maxPlayers], [[], undone.settings.maxPlayers]);
  await rpc("stop_server", {});
});
