// The timeline, crash records and history of the headless panel. Run against a fresh build.
import assert from "node:assert/strict";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { readFile, stat, writeFile } from "node:fs/promises";
import { connect, createServer } from "node:net";
import path from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";

import { startPanel } from "./lib/panel.mjs";

const varint = (value) => {
  const bytes = [];
  do {
    bytes.push((value & 0x7f) | (value > 0x7f ? 0x80 : 0));
    value >>>= 7;
  } while (value);
  return Buffer.from(bytes);
};
const text = (value) => Buffer.concat([varint(Buffer.byteLength(value)), Buffer.from(value)]);
const packet = (...parts) => {
  const body = Buffer.concat(parts);
  return Buffer.concat([varint(body.length), body]);
};
const handshake = (protocol) =>
  packet(varint(0), varint(protocol), text("localhost"), Buffer.from([0x63, 0xdd]), varint(2));
const hello = (name) => packet(varint(0), text(name), Buffer.alloc(16));

/** Send a login and wait until the server closes the connection. */
async function knock(port, ...packets) {
  const socket = connect(port, "127.0.0.1");
  await once(socket, "connect");
  socket.write(Buffer.concat(packets));
  socket.resume();
  await once(socket, "close");
}

/**
 * A player who logs in and stays until the socket is closed. The server must not compress.
 * The packet ids are those of `crates/mc-bamboo-data/src/generated/packets.rs`.
 */
async function join(port, { protocolVersion, gameVersion }, name) {
  const socket = connect(port, "127.0.0.1");
  await once(socket, "connect");
  socket.write(Buffer.concat([handshake(protocolVersion), hello(name)]));
  let buffer = Buffer.alloc(0);
  let phase = "login";
  const receive = (id) => {
    if (phase === "login" && id === 2) {
      phase = "configuration";
      socket.write(packet(varint(3)));
    } else if (phase === "configuration" && id === 15) {
      socket.write(packet(varint(7), varint(1), text("minecraft"), text("core"), text(gameVersion)));
    } else if (phase === "configuration" && id === 3) {
      phase = "play";
      socket.write(packet(varint(3)));
    }
    return phase === "play" && id === 50;
  };
  await new Promise((resolve, reject) => {
    socket.on("close", () => reject(new Error(name + " was turned away")));
    socket.on("data", (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      for (;;) {
        const end = buffer.subarray(0, 5).findIndex(byte => byte < 0x80);
        if (end < 0) return;
        const length = buffer.subarray(0, end + 1).reduce((sum, byte, i) => sum | (byte & 0x7f) << (7 * i), 0);
        if (buffer.length <= end + length) return;
        if (receive(buffer[end + 1])) resolve();
        buffer = buffer.subarray(end + 1 + length);
      }
    });
  });
  return socket;
}

const events = async (rpc, kinds = null) =>
  (await rpc("timeline", { before: null, limit: 200, kinds })).events;

/** Saving a world whose chunks are still being generated takes a debug build a while. */
async function until(what, check) {
  for (let i = 0; i < 1000; ++i) {
    const found = await check();
    if (found) return found;
    await delay(50);
  }
  assert.fail("never happened: " + what);
}

/** Collects the events a page would receive. */
async function listen(url, headers) {
  const stream = await fetch(url + "events", { method: "POST", headers });
  assert.ok(stream.ok);
  const seen = [];
  (async () => {
    let rest = "";
    for await (const chunk of stream.body.pipeThrough(new TextDecoderStream())) {
      const lines = (rest + chunk).split("\n");
      rest = lines.pop();
      seen.push(...lines.filter(Boolean).map(line => JSON.parse(line)));
    }
  })().catch(() => {});
  return seen;
}

test("the timeline names who did what and survives the panel", { timeout: 180000 }, async (t) => {
  const { dir, port, url, headers, rpc, child, exit } = await startPanel(t, [
    "white-list=true",
    "network-compression-threshold=-1",
  ]);
  const pushed = await listen(url, headers);
  const settings = await rpc("load_settings");
  assert.deepEqual(await events(rpc), []);
  const info = await rpc("start_server", { settings });
  const [started] = await events(rpc);
  assert.equal(started.kind, "started");
  assert.deepEqual(started.by, { kind: "panel" });
  assert.ok(started.tookMs > 0 && started.atMs > 0);

  await knock(port, handshake(info.protocolVersion), hello("Stranger"));
  for (let i = 0; i < 3; ++i) await knock(port, handshake(767), hello("Old"));
  // Trying again and again stays one entry with a count.
  const [version, stranger, ...others] = await until("three attempts", async () => {
    const refused = await events(rpc, ["refused"]);
    return refused[0]?.times === 3 && refused;
  });
  assert.deepEqual(others, []);
  assert.deepEqual([stranger.name, stranger.reason, stranger.detail], ["Stranger", "whitelist", null]);
  assert.match(stranger.uuid, /^[\da-f]{8}-/);
  assert.deepEqual([version.name, version.reason, version.detail], [null, "version", "767"]);
  // Every page hears of new entries and of changes to old ones.
  const latest = await until("the events were pushed", () => {
    const told = new Map(pushed.filter(([name]) => name === "bamboo://event").map(([, event]) => [event.id, event]));
    return told.get(version.id)?.times === 3 && told;
  });
  assert.deepEqual([...latest.values()], [started, stranger, version]);

  // Only being in the world counts as being here.
  await rpc("run_command", { line: "whitelist off" });
  const steve = await until("Steve is let in", () => join(port, info, "Steve").catch(() => null));
  const [joined] = await until("Steve joined", async () => {
    const joined = await events(rpc, ["joined"]);
    return joined.length && joined;
  });
  assert.deepEqual([joined.name, joined.first], ["Steve", true]);
  steve.destroy();
  const [left] = await until("Steve left", async () => {
    const left = await events(rpc, ["left"]);
    return left.length && left;
  });
  assert.deepEqual([left.uuid, left.reason, left.detail], [joined.uuid, "quit", null]);

  // The console, the panel and a signal stop it; each is told apart.
  await rpc("run_command", { line: "stop" });
  await until("the server stopped", async () => (await rpc("get_snapshot")).state === "stopped");
  await rpc("start_server", { settings });
  assert.equal((await rpc("stop_server", {})).problem, null);
  const stops = await events(rpc, ["stopped"]);
  assert.deepEqual(stops.map(({ by }) => by.kind), ["panel", "console"]);
  assert.ok(stops.every(({ ranMs }) => ranMs >= 0));
  assert.ok(!existsSync(path.join(dir, "bamboo-running.json")));
  await rpc("start_server", { settings });

  // Pages do not overlap and end where the timeline does.
  const all = await events(rpc);
  const first = await rpc("timeline", { before: null, limit: 3, kinds: null });
  const second = await rpc("timeline", { before: first.events[2].id, limit: 200, kinds: null });
  assert.deepEqual([...first.events, ...second.events], all);
  assert.deepEqual([first.more, second.more], [true, false]);
  assert.deepEqual(all.map(event => event.id), all.map((_, i) => all.length - i));

  if (process.platform === "win32") return;
  child.kill("SIGTERM");
  assert.equal((await exit)[0], 0);
  const lines = (await readFile(path.join(dir, "bamboo-timeline.jsonl"), "utf8")).trimEnd().split("\n");
  assert.deepEqual(JSON.parse(lines.at(-1)).by, { kind: "system" });
  // Half a line, as a power cut would leave it, does not cost the rest.
  await writeFile(path.join(dir, "bamboo-timeline.jsonl"), lines.join("\n") + '\n{"id":99,"atMs":17');
  const again = await startPanel(t, [], dir);
  assert.equal((await again.rpc("get_snapshot")).problem, null);
  const kept = await events(again.rpc);
  assert.deepEqual(kept.slice(1), all);
  await again.rpc("start_server", { settings });
  assert.equal((await events(again.rpc))[0].id, kept[0].id + 1);
});

test("a killed server is noticed, shown until the next start, and leaves its history", { timeout: 180000 }, async (t) => {
  const { dir, port, rpc, child, exit } = await startPanel(t, ["network-compression-threshold=-1"]);
  const settings = await rpc("load_settings");
  const empty = await rpc("history", { range: "1h", points: 480 });
  assert.equal(empty.tps.length, 360);
  assert.ok(empty.cpu.every(value => value === null), "nothing ran yet");
  const info = await rpc("start_server", { settings });
  const steve = await join(port, info, "Steve");
  t.after(() => steve.destroy());
  steve.on("error", () => {});
  const filled = await until("a few seconds of history", async () => {
    const history = await rpc("history", { range: "10m", points: 600 });
    return history.tps.filter(Boolean).length >= 3 && history;
  });
  assert.equal(filled.stepMs, 1000);
  const columns = Object.keys(filled).filter(key => Array.isArray(filled[key]));
  assert.equal(columns.length, 11);
  assert.ok(columns.every(key => filled[key].length === 600), "columns of one length");
  const long = columns.flatMap(key => filled[key]).filter(value => Math.round(value * 100) / 100 !== (value ?? 0));
  assert.deepEqual(long, [], "two decimals at most");
  const last = (key) => filled[key].findLast(value => value !== null);
  assert.ok(last("tps") > 0 && last("tpsMin") > 0 && last("mspt") >= 0);
  assert.ok(last("msptPeak") >= last("mspt"));
  assert.ok(last("islandPeak") > 0 && last("islandPeak") < 1000, last("islandPeak"));
  assert.equal(last("players"), 1);
  assert.equal(last("islands"), 1);
  assert.ok(last("memory") > 1 << 20 && last("systemMemory") > last("memory"));
  assert.ok(filled.tps[0] === null, "ten minutes ago nothing ran");
  const slot = await until("a ten-second slot on disk", async () => {
    const day = await rpc("history", { range: "24h", points: 2000 });
    return day.cpu.some(value => value !== null) && day;
  });
  assert.equal(slot.stepMs, 50000);
  // Let at least one slot fill up; the open one dies with the process.
  await delay(11000);

  const before = Date.now();
  child.kill("SIGKILL");
  await exit;
  assert.deepEqual(JSON.parse(await readFile(path.join(dir, "bamboo-running.json"), "utf8")).online, ["Steve"]);
  const again = await startPanel(t, [], dir);
  const { problem, state } = await again.rpc("get_snapshot");
  assert.deepEqual([state, problem.kind], ["stopped", "killed"]);
  assert.ok(problem.atMs <= before && problem.atMs > before - 60000);
  const [crash, joined, started] = await events(again.rpc);
  assert.deepEqual([joined.kind, started.kind], ["joined", "started"]);
  assert.deepEqual(crash, {
    id: joined.id + 1, atMs: problem.atMs, kind: "crashed", lastAliveMs: problem.atMs,
    reason: "killed", report: null, online: ["Steve"],
  });
  const kept = await again.rpc("history", { range: "24h", points: 2000 });
  assert.ok(kept.memory.some(value => value !== null), "the history is still there");
  const { size } = await stat(path.join(dir, "bamboo-history.bin"));
  assert.ok(size < 640 * 1024, "the history stays small: " + size);

  // A start that fails keeps the problem; one that works clears it, for good.
  const squatter = createServer().listen(port, "127.0.0.1");
  await once(squatter, "listening");
  await again.rejected("start_server", { settings });
  squatter.close();
  await once(squatter, "close");
  assert.deepEqual((await again.rpc("get_snapshot")).problem, problem);
  again.child.kill("SIGKILL");
  await again.exit;
  const third = await startPanel(t, [], dir);
  assert.deepEqual((await third.rpc("get_snapshot")).problem, problem, "closing the panel does not hide it");
  assert.equal((await events(third.rpc)).length, 3, "recorded once");
  assert.equal((await third.rpc("start_server", { settings })).problem, null);
  await third.rpc("stop_server", {});
  assert.equal((await third.rpc("get_snapshot")).problem, null);
  // Windows cannot remove a directory that is in use.
  third.child.kill("SIGKILL");
  await third.exit;
});
