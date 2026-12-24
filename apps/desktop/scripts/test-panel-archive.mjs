// Backups, players of the past, older logs and command output of the headless panel. Run against
// a fresh build.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { mkdir, readdir, readFile, rm, stat, symlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { gzipSync } from "node:zlib";

import { joinAs } from "./lib/bot.mjs";
import { PANEL_BIN, startPanel } from "./lib/panel.mjs";

async function until(what, check) {
  for (const end = Date.now() + 180_000; Date.now() < end;) {
    const found = await check();
    if (found) return found;
    await delay(50);
  }
  assert.fail("never happened: " + what);
}

/** Runs a command that must work and returns what it said. */
const say = (rpc) => async (line) => {
  const { ok, output } = await rpc("run_command", { line });
  assert.ok(ok, line + ": " + output);
  return output;
};

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
/** Whatever a backup must not leave behind. */
const unfinished = async (dir) =>
  (await readdir(join(dir, "backups")).catch(() => [])).filter(name => !name.endsWith(".zip") && name !== ".restore.lock");

test("a second panel leaves a running one alone", { timeout: 120000 }, async (t) => {
  const { dir, token, rpc } = await startPanel(t, []);
  await rpc("start_server", { settings: await rpc("load_settings") });
  const latest = join(dir, "logs", "latest.log");
  const before = await until("the log is written", async () => {
    const text = await readFile(latest, "utf8");
    return text.includes("listening") && text;
  });
  const second = spawn(PANEL_BIN, ["--server-dir", dir, "--port", "0"], {
    env: { ...process.env, BAMBOO_PANEL_TOKEN: token }, stdio: ["ignore", "ignore", "pipe"],
  });
  t.after(() => second.kill("SIGKILL"));
  let complaint = "";
  second.stderr.setEncoding("utf8").on("data", text => complaint += text);
  assert.equal((await once(second, "close"))[0], 1);
  assert.match(complaint, /已经在别处开着了/);
  assert.match(complaint, /already open in another Bamboo/);
  await rpc("run_command", { line: "say still writing here" });
  await until("the first one still logs to the same file", async () => {
    const text = await readFile(latest, "utf8");
    return text.startsWith(before) && text.includes("still writing here");
  });
  assert.deepEqual(await readdir(join(dir, "logs")), ["latest.log"]);
});

test("a running server is backed up, handed over and restored", { timeout: 600000 }, async (t) => {
  const { dir, url, rpc, rejected, finished } = await startPanel(t, []);
  const settings = await rpc("load_settings");
  const world = settings.levelName;
  const fresh = await rpc("backup_status");
  assert.deepEqual([fresh.last, fresh.lastError, fresh.nextAtMs, fresh.worldBytes], [null, null, null, null]);
  assert.deepEqual([fresh.everyHours, fresh.keep], [settings.backupIntervalHours, settings.backupKeep]);
  assert.ok(fresh.diskFree > 0);
  await rpc("start_server", { settings });
  const run = say(rpc);
  await run("forceload add 0 0");
  await until("the chunk is loaded", async () => (await rpc("run_command", { line: "setblock 1 100 1 gold_block" })).ok);
  await run("scoreboard objectives add kept dummy");
  await run("scoreboard players set #before kept 7");
  assert.match(await rejected("create_backup", { world: "another" }), /正在跑的世界是/);

  // Keep changing things while the backup runs; it holds one moment, not a mixture.
  let changing = true;
  const changes = (async () => {
    for (let i = 0; changing; ++i) await run(`fill 0 101 0 15 110 15 ${i % 2 ? "air" : "stone"}`);
  })();
  const result = await finished("create_backup", { world });
  changing = false;
  await changes;
  assert.deepEqual(result, { ok: true, error: null });
  assert.equal((await rpc("get_snapshot")).state, "running");
  const [made, ...others] = await rpc("list_backups");
  assert.deepEqual([others, made.world, made.auto], [[], world, false]);
  assert.deepEqual(await finished("verify_backup", { name: made.name }), { ok: true, error: null });
  const status = await rpc("backup_status");
  assert.deepEqual([status.last, status.lastError], [made, null]);
  assert.ok(status.worldBytes > 0);
  assert.ok(Math.abs(status.nextAtMs - made.createdAtMs - 24 * 3600 * 1000) < 1000, "the next one counts from this one");
  // Another world in the settings, waiting for a restart: the page still shows the running one.
  const properties = join(dir, "server.properties");
  const kept = await readFile(properties, "utf8");
  await writeFile(properties, kept.replace(/^level-name=.*$/m, "level-name=another"));
  const waiting = await rpc("backup_status");
  await writeFile(properties, kept);
  assert.deepEqual(waiting.last, made);
  assert.ok(waiting.worldBytes > 0);
  const [event] = (await rpc("timeline", { before: null, limit: 10, kinds: ["backup"] })).events;
  assert.deepEqual([event.ok, event.auto, event.name, event.bytes, event.error], [true, false, made.name, made.size, null]);

  // Handing it over: one use, one browser, which may carry on where it was cut off.
  const whole = await readFile(join(dir, "backups", made.name));
  const reveal = async () => new URL((await rpc("reveal_backup", { name: made.name })).url, url);
  const address = await reveal();
  assert.match(address.pathname, /^\/download\/[\da-f]{64}$/);
  assert.equal((await fetch(address, { method: "HEAD" })).status, 405, "a preview does not use it up");
  const download = await fetch(address);
  assert.equal(download.status, 200);
  assert.equal(download.headers.get("content-disposition"), `attachment; filename="${made.name}"`);
  assert.equal(Number(download.headers.get("content-length")), whole.length);
  assert.equal(sha(Buffer.from(await download.arrayBuffer())), sha(whole));
  const [cookie] = download.headers.get("set-cookie").split(";");
  const tag = download.headers.get("etag");
  assert.equal((await fetch(address)).status, 404, "used up");
  assert.equal((await fetch(address, { headers: { range: "bytes=10-" } })).status, 404, "not for anyone else");
  assert.equal((await fetch(address, { headers: { cookie } })).status, 404, "not from the start again");
  const rest = await fetch(address, { headers: { cookie, range: "bytes=100-", "if-range": tag } });
  assert.equal(rest.status, 206);
  assert.equal(rest.headers.get("content-range"), `bytes 100-${whole.length - 1}/${whole.length}`);
  assert.equal(sha(Buffer.from(await rest.arrayBuffer())), sha(whole.subarray(100)));
  const beyond = await fetch(address, { headers: { cookie, range: "bytes=" + whole.length + "-" } });
  assert.equal(beyond.status, 416);
  assert.equal((await fetch(new URL("/download/" + "0".repeat(64), url))).status, 404);

  // Names that are not on the list reach nothing.
  await writeFile(join(dir, made.name), whole);
  const names = ["../server.properties", "../" + made.name, "./" + made.name, "", "..", made.name.toUpperCase(), join(dir, made.name)];
  if (process.platform !== "win32") {
    const link = made.name.replace(/-\d+-/, "-1-");
    await symlink(join(dir, made.name), join(dir, "backups", link));
    names.push(link);
  }
  for (const name of names) {
    for (const method of ["delete_backup", "reveal_backup"]) await rejected(method, { name });
    assert.equal((await finished("verify_backup", { name })).ok, false, name);
  }
  assert.ok(existsSync(join(dir, made.name)) && existsSync(join(dir, "server.properties")));

  // Stopping in the middle leaves the old backup and no half file. The large file makes it last.
  const large = join(dir, world, "generated", "large.bin");
  await mkdir(join(dir, world, "generated"), { recursive: true });
  await writeFile(large, Buffer.concat(Array(12).fill(randomBytes(32 << 20))));
  const begin = async () => {
    const { id } = await rpc("create_backup", { world });
    await until("the backup is being written", async () =>
      (await rpc("jobs")).some(job => job.id === id && job.step === "packing" && job.progress > 0.05));
    return id;
  };
  const ended = (id) => until("the job ended", async () => (await rpc("jobs")).find(job => job.id === id).done);
  const cancelled = await begin();
  assert.match(await rejected("create_backup", { world }), /已经在备份了/);
  assert.equal((await unfinished(dir)).length, 1);
  await rpc("cancel_job", { id: cancelled });
  assert.deepEqual(await ended(cancelled), { ok: false, error: { zh: "已经取消", en: "Cancelled" } });
  assert.deepEqual(await unfinished(dir), []);
  assert.equal((await rpc("backup_status")).lastError, null, "cancelling is no failure");
  const interrupted = await begin();
  await run("save-all flush");
  const again = await ended(interrupted);
  assert.deepEqual(again, { ok: true, error: null }, "a save in between only starts it over");
  const stopped = await begin();
  assert.equal((await rpc("stop_server", {})).problem, null);
  const failure = await ended(stopped);
  assert.equal(failure.error.en, "The server stopped before the backup was done");
  assert.deepEqual(await unfinished(dir), []);
  assert.deepEqual((await rpc("backup_status")).lastError.error, failure.error);
  assert.equal((await rpc("list_backups")).length, 2);

  // The first backup is a world that opens and holds what there was.
  await rm(large);
  assert.deepEqual(await finished("restore_backup", { name: made.name, world }), { ok: true, error: null });
  await rpc("start_server", { settings });
  assert.match((await run("scoreboard players get #before kept"))[0], /7/);
  await until("the chunk is loaded again", async () =>
    (await rpc("run_command", { line: "execute if block 1 100 1 gold_block" })).ok);
  // The filled box is all stone or all air, never half of each.
  const counts = [];
  for (const block of ["stone", "air"]) {
    const { output } = await rpc("run_command", { line: `fill 0 101 0 15 110 15 glass replace ${block}` });
    counts.push(Number(output[0].match(/\d+/)?.[0] ?? 0));
  }
  assert.deepEqual(counts.toSorted((a, b) => a - b), [0, 16 * 16 * 10], "one moment of the world");

  await rpc("delete_backup", { name: made.name });
  assert.match(await rejected("delete_backup", { name: made.name }), /没有这份备份/);
  assert.equal((await rpc("list_backups")).length, 1);
});

test("players of the past, older logs and command output", { timeout: 120000 }, async (t) => {
  const { dir, port, rpc, rejected } = await startPanel(t, []);
  const settings = await rpc("load_settings");
  assert.deepEqual(await rpc("known_players", { query: "", cursor: null, limit: 50 }), { players: [], next: null, total: 0 });
  await mkdir(join(dir, "logs"), { recursive: true });
  const old = Array.from({ length: 2500 }, (_, i) =>
    `2026-01-02 03:04:${String(i % 60).padStart(2, "0")}.000  INFO old::part: line ${i}`).join("\n") + "\n";
  await writeFile(join(dir, "logs", "2026-01-02-1.log.gz"), gzipSync(old));
  const info = await rpc("start_server", { settings });
  const run = say(rpc);

  // The answer is the command's own output, in words; the log still gets it.
  assert.match((await run("time set 1000"))[0], /1000/);
  assert.match((await run("/time set 2000"))[0], /2000/);
  const wrong = await rpc("run_command", { line: "nonsense" });
  assert.equal(wrong.ok, false);
  assert.match(wrong.output.at(-1), /<--\[HERE\]$/);
  assert.equal((await run("save-all")).at(-1), "Saved the game");
  const texts = (await rpc("recent_logs")).map(line => line.message);
  assert.ok(texts.includes("> time set 1000") && texts.includes("> /time set 2000") && texts.includes("System chat: Saved the game"));
  await rejected("run_command", { line: " " });

  const bots = [];
  for (const name of ["Alex", "Steve"]) bots.push(await joinAs(name, port, info));
  t.after(() => Promise.all(bots.map(bot => bot.leave())));
  await run("op Steve");
  await run("whitelist add Alex");
  const known = (query = "") => rpc("known_players", { query, cursor: null, limit: 50 });
  const online = await until("both are here", async () => {
    const page = await known();
    return page.total === 2 && page.players.every(player => player.online) && page;
  });
  const steve = online.players.find(player => player.name === "Steve");
  assert.deepEqual([steve.opLevel, steve.whitelisted, steve.banned], [4, false, false]);
  assert.ok(steve.firstSeenMs > 0 && steve.lastSeenMs >= steve.firstSeenMs);
  // What they carry: right now while online, as saved afterwards, and nothing is changed by looking.
  await run('item replace entity Alex hotbar.0 with diamond_sword[damage=61,enchantments={sharpness:5},custom_name="Bamboo blade"]');
  await run("item replace entity Alex armor.head with iron_helmet");
  await run("item replace entity Alex enderchest.26 with potion[potion_contents={potion:healing}]");
  const uuid = online.players.find(player => player.name === "Alex").uuid;
  const carried = await rpc("player_inventory", { uuid });
  assert.deepEqual([carried.source, carried.damaged, carried.unreadable, carried.selected], ["live", false, 0, 0]);
  assert.ok(Math.abs(carried.atMs - Date.now()) < 60_000);
  assert.deepEqual(carried.items, [{
    slot: 0, id: "minecraft:diamond_sword", count: 1, name: "Bamboo blade", renamed: true,
    enchantments: [{ id: "minecraft:sharpness", level: 5 }], durability: { left: 1500, max: 1561 },
  }]);
  assert.deepEqual([carried.equipment.head.name, carried.equipment.chest], ["Iron Helmet", null]);
  assert.deepEqual(carried.enderChest.map(item => [item.slot, item.name, item.durability]), [[26, "Potion of Healing", null]]);
  await run("ban Alex being a test");
  const left = await until("Alex is gone", async () => {
    const page = await known("ALE");
    return page.players[0]?.online === false && page;
  });
  assert.deepEqual([left.total, left.players[0].banned, left.players[0].whitelisted], [1, true, true]);
  // A world set for the next start does not hide who has been on the running one.
  const properties = join(dir, "server.properties");
  const kept = await readFile(properties, "utf8");
  await writeFile(properties, kept.replace(/^level-name=.*$/m, "level-name=another"));
  const waiting = await known("ALE");
  await writeFile(properties, kept);
  assert.equal(waiting.total, 1);
  // Gone from the list first; leaving is written down once the connection has closed.
  const alex = await until("the timeline has Alex leaving", async () => {
    const found = await rpc("player_detail", { uuid: left.players[0].uuid });
    return found.recent[0].kind === "left" && found;
  });
  assert.deepEqual([alex.name, alex.ban.reason, alex.ban.expiresAtMs], ["Alex", "being a test", null]);
  assert.equal(alex.lastPlace.dim, "minecraft:overworld");
  assert.deepEqual([alex.recent[1].kind, alex.recent[1].list, alex.recent.at(-1).kind], ["roster", "bans", "joined"], "banned, then gone");
  assert.ok(alex.playedMs >= 0 && alex.advancements === null || alex.advancements.total > 50);
  for (const uuid of ["../../server.properties", "00000000-0000-0000-0000-000000000001"]) {
    assert.match(await rejected("player_detail", { uuid }), /没有这个人/);
    assert.match(await rejected("player_inventory", { uuid }), /没有这个人的存档/);
  }
  const page = await rpc("known_players", { query: "", cursor: null, limit: 1 });
  const next = await rpc("known_players", { query: "", cursor: page.next, limit: 1 });
  assert.deepEqual([page.players[0].name, next.players[0].name, next.next], ["Steve", "Alex", null]);

  const same = ({ items, equipment, enderChest }) => ({ items, equipment, enderChest });
  const offline = await until("the save has what Alex left with", async () => {
    const found = await rpc("player_inventory", { uuid });
    return found.source === "save" && found.items.length === 1 && found;
  });
  assert.deepEqual(same(offline), same(carried));
  assert.ok(offline.atMs > 0 && !offline.damaged);

  // A damaged save shows as empty and stays exactly as it is.
  await rpc("stop_server", {});
  assert.deepEqual(same(await rpc("player_inventory", { uuid })), same(carried), "also with the server stopped");
  const folder = join(dir, settings.levelName, "players", "data");
  const file = join(folder, alex.uuid + ".dat");
  await rm(file + "_old", { force: true });
  await writeFile(file, "damaged");
  const names = await readdir(folder);
  const { mtimeMs } = await stat(file);
  const damaged = await rpc("player_detail", { uuid: alex.uuid });
  const lost = await rpc("player_inventory", { uuid });
  assert.deepEqual([lost.source, lost.atMs, lost.damaged, lost.items, lost.enderChest], ["save", null, true, [], []]);
  assert.deepEqual([damaged.lastPlace, damaged.name, damaged.ban.reason], [null, "Alex", "being a test"]);
  assert.deepEqual([await readdir(folder), await readFile(file, "utf8")], [names, "damaged"]);
  assert.equal((await stat(file)).mtimeMs, mtimeMs);

  // Older days, page by page.
  const days = await rpc("log_days");
  assert.equal(days.at(-1).day, "2026-01-02");
  const lines = [];
  for (let more = true; more;) {
    const page = await rpc("read_log", { day: "2026-01-02", offset: lines.length, limit: 1000 });
    lines.push(...page.lines);
    more = page.more;
  }
  assert.ok(lines.length === 2500 && lines.every((line, i) => line.id === i && line.message === "line " + i));
  assert.deepEqual([lines[0].level, lines[0].target], ["INFO", "old::part"]);
  const found = await rpc("read_log", { day: "2026-01-02", offset: 0, limit: 5, query: "LINE 249" });
  assert.deepEqual([found.lines.map(line => line.id), found.more], [[249, 2490, 2491, 2492, 2493], true]);
  const today = await rpc("read_log", { day: days[0].day, offset: 0, limit: 1000, query: "Saved the game" });
  assert.equal(today.lines.length, 1);
  await rejected("read_log", { day: "../logs", offset: 0, limit: 10 });

  const reports = join(dir, "crash-reports");
  assert.deepEqual(await rpc("crash_reports"), []);
  const name = "crash-2026-01-02_03.04.05-server.txt";
  await writeFile(join(reports, name), "boom");
  await writeFile(join(reports, "notes.txt"), "mine");
  const [report, ...rest] = await rpc("crash_reports");
  assert.deepEqual([report.name, report.kind, report.bytes, rest], [name, "crash", 4, []]);
  assert.equal(await rpc("read_report", { name }), "boom");
  for (const name of ["notes.txt", "../server.properties"]) await rejected("read_report", { name });
});
