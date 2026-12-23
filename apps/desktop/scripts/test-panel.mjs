// Run against a freshly built headless binary. The world and the admin token are temporary.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { gunzipSync } from "node:zlib";

/** Start a panel on a new server directory with the given extra server.properties lines. */
async function startPanel(t, properties, dir) {
  const own = !dir;
  dir ??= await mkdtemp(join(tmpdir(), "bamboo-panel-"));
  const token = randomBytes(32).toString("hex");
  const reservation = createServer();
  reservation.listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const { port } = reservation.address();
  if (own) {
    await writeFile(
      join(dir, "server.properties"),
      [
        "server-ip=127.0.0.1",
        "server-port=" + port,
        "level-type=minecraft:flat",
        "view-distance=3",
        "simulation-distance=3",
        "online-mode=false",
        ...properties,
        "",
      ].join("\n"),
    );
  }
  reservation.close();
  await once(reservation, "close");
  const child = spawn(process.env.PANEL_BIN || "target/debug/bamboo-panel", ["--server-dir", dir, "--port", "0"], {
    env: { ...process.env, BAMBOO_PANEL_TOKEN: token, RUST_LOG: "info" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  const exit = once(child, "exit");
  t.after(async () => {
    if (child.exitCode === null && !child.signalCode) child.kill("SIGKILL");
    await exit;
    if (own) await rm(dir, { recursive: true });
  });
  const url = await new Promise((resolve, reject) => {
    createInterface({ input: child.stdout }).on("line", (line) => {
      if (line.startsWith("Bamboo panel http://127.0.0.1:")) resolve(line.split(" ").at(-1));
    });
    exit.then(() => reject(new Error("panel exited during startup")), reject);
  });
  const headers = { authorization: "Bearer " + token, "Content-Type": "application/json" };
  const call = (method, args) =>
    fetch(url + "api", { method: "POST", headers, body: JSON.stringify({ method, args }) });
  const rpc = async (method, args) => {
    const result = await call(method, args);
    assert.equal(result.status, 200, method + (result.ok ? "" : ": " + await result.clone().text()));
    return result.json();
  };
  /** The reason a request was refused. It always comes in both languages. */
  const rejected = async (method, args) => {
    const result = await call(method, args);
    assert.equal(result.status, 400, method);
    const reason = await result.json();
    assert.ok(reason.zh && reason.en, method);
    return reason.zh;
  };
  /** Start something that takes a while and wait for it, returning how it ended. */
  const finished = async (method, args) => {
    const { id, done } = await rpc(method, args);
    assert.equal(done, null);
    for (let i = 0; i < 300; ++i) {
      const job = (await rpc("jobs")).find(job => job.id === id);
      if (job.done) return job.done;
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    assert.fail(method + " did not finish");
  };
  return { dir, token, port, child, exit, url, headers, rpc, rejected, finished };
}

test("headless UI, commands, snapshots and graceful shutdown", { timeout: 90000 }, async (t) => {
  const { dir, token, port, child, exit, url, headers, rpc, rejected, finished } = await startPanel(t, [
    "# a note",
    "rcon.password=hunter2",
    "my-own-key=kept",
  ]);
  const html = await (await fetch(url)).text();
  const script = html.match(/src="\/(assets\/[^"]+\.js)"/)?.[1];
  assert.ok(script);
  const bundle = await fetch(url + script);
  assert.equal(bundle.status, 200);
  // Avoid passing the test with a stale, desktop-only dist/ in the binary.
  assert.match(await bundle.text(), /\/events/, "rebuild apps/desktop before compiling the panel");
  // Hashed files stay cached; the page naming them is checked every time.
  assert.equal(bundle.headers.get("content-encoding"), "gzip");
  assert.match(bundle.headers.get("cache-control"), /immutable/);
  assert.equal((await fetch(url)).headers.get("cache-control"), "no-cache");
  assert.equal((await fetch(url + "server.properties")).status, 404);
  for (const endpoint of ["api", "events"]) {
    assert.equal((await fetch(url + endpoint, { method: "POST" })).status, 401);
  }
  const stream = await fetch(url + "events", { method: "POST", headers });
  assert.ok(stream.ok);
  const settings = await rpc("load_settings");
  assert.deepEqual(await rpc("list_backups"), []);
  const legacy = join(dir, "world", "region");
  await mkdir(legacy, { recursive: true });
  await writeFile(join(legacy, "old.mca"), "preserve");
  assert.match(await rejected("start_server", { settings }), /旧版 Minecraft 的存档/);
  assert.equal((await rpc("get_snapshot")).state, "stopped");
  assert.equal(await readFile(join(legacy, "old.mca"), "utf8"), "preserve");
  await assert.rejects(stat(join(dir, "world", "session.lock")), { code: "ENOENT" });
  await rm(legacy, { recursive: true });
  const plugins = join(settings.serverDirectory, "plugins");
  // A manifest alone is enough to identify the scanned directory without loading native code.
  const probe = join(dir, "plugins", "panel_probe");
  await mkdir(probe, { recursive: true });
  await writeFile(join(probe, "plugin.toml"), [
    'id = "panel_probe"', 'name = "Probe"', 'version = "1.0.0"', 'abi = 1',
    '[dependencies]', 'library = ">=1"', '[optional-dependencies]', 'other = "*"',
  ].join("\n"));
  const dependencies = [
    { id: "library", requirement: ">=1", optional: false },
    { id: "other", requirement: "*", optional: true },
  ];
  const preview = await rpc("list_plugins");
  assert.equal(preview.directory, plugins);
  assert.deepEqual(preview.plugins.map(p => p.id), ["panel_probe"]);
  assert.deepEqual(preview.plugins[0].dependencies, dependencies);
  const expected = { ...settings };
  settings.motd = "Panel test";
  const saved = await rpc("save_settings", { settings, expected });
  assert.equal(saved.saved, true);
  const conflict = await rpc("save_settings", { settings: { ...expected, maxPlayers: 123 }, expected });
  assert.equal(conflict.saved, false);
  assert.deepEqual(conflict.settings, saved.settings);
  const staleStart = await fetch(url + "api", {
    method: "POST", headers, body: JSON.stringify({ method: "start_server", args: { settings: expected } }),
  });
  assert.equal(staleStart.status, 400);
  assert.equal((await rpc("get_snapshot")).state, "stopped");
  assert.equal((await rpc("load_settings")).motd, settings.motd);
  // Taken ports name the port and where to change it, for the game and for the panel itself.
  const squatter = createServer().listen(port, "127.0.0.1");
  await once(squatter, "listening");
  const taken = await rejected("start_server", { settings });
  assert.ok(taken.includes(`端口 ${port} 已被占用`) && taken.includes("设置里换一个端口"), taken);
  squatter.close();
  await once(squatter, "close");
  const panelPort = new URL(url).port;
  const second = spawn(process.env.PANEL_BIN || "target/debug/bamboo-panel", ["--server-dir", dir, "--port", panelPort], {
    env: { ...process.env, BAMBOO_PANEL_TOKEN: token }, stdio: ["ignore", "ignore", "pipe"],
  });
  let complaint = "";
  second.stderr.setEncoding("utf8").on("data", text => complaint += text);
  assert.equal((await once(second, "close"))[0], 1);
  assert.ok(complaint.includes(`面板端口 ${panelPort} 已被占用`) && complaint.includes("--port"), complaint);
  const started = await rpc("start_server", { settings });
  assert.equal(started.state, "running");
  assert.deepEqual([started.problem, started.waiting, started.restartPlanned], [null, [], false]);
  assert.equal(started.host.kind, "panel");
  assert.match(started.bambooVersion, /^\d+\.\d+\.\d+/);
  await rejected("create_backup", { world: settings.levelName });
  assert.deepEqual(await rpc("list_backups"), []);
  const waitForSample = async (matches) => {
    for (let i = 0; i < 100; ++i) {
      const sample = (await rpc("recent_metrics")).at(-1);
      if (sample && matches(sample.tick)) return sample.tick;
      await new Promise(resolve => setTimeout(resolve, 150));
    }
    assert.fail("expected tick telemetry to change");
  };
  const tick = await waitForSample(t => t?.phase === "running" && t.window);
  assert.equal(tick.targetTps, 20);
  assert.ok(tick.window.tps > 0 && tick.window.ticks > 0);
  assert.ok(tick.window.peakMspt >= tick.window.meanMspt);
  assert.ok(tick.window.overBudget >= 0 && tick.window.overBudget <= tick.window.ticks);
  const islands = tick.window.islands;
  assert.ok(islands.total > 0 && islands.inFlight <= islands.total && islands.behind <= islands.total);
  assert.equal(islands.occupied, 0);
  assert.equal(typeof islands.hybrid, "boolean");
  await rpc("run_command", { line: "tick freeze" });
  const frozen = await waitForSample(t => t?.phase === "frozen");
  assert.equal(frozen.window, null);
  await rpc("run_command", { line: "tick unfreeze" });
  // 开服头 20 秒还不判断卡不卡。 / Null until the server has settled.
  assert.ok(!(await rpc("lag_report"))?.now);
  // A restart must finish even when the page that asked for it is gone.
  const before = await rpc("get_snapshot");
  assert.equal(before.lanAddress, null);
  assert.match(await rejected("restart_server", { settings: expected }), /服务器配置已有更新/);
  assert.equal((await rpc("get_snapshot")).startedAtMs, before.startedAtMs, "a refused restart left the server alone");
  const page = new AbortController();
  const restart = fetch(url + "api", {
    method: "POST", headers, signal: page.signal, body: JSON.stringify({ method: "restart_server", args: { settings } }),
  });
  setTimeout(() => page.abort(), 5);
  await restart.then(response => response.body?.cancel(), () => {});
  let after = before;
  for (let i = 0; i < 100 && !(after.state === "running" && after.startedAtMs > before.startedAtMs); i++) {
    await new Promise(resolve => setTimeout(resolve, 100));
    after = await rpc("get_snapshot");
  }
  assert.ok(after.state === "running" && after.startedAtMs > before.startedAtMs, "the server did not come back");
  // The gameplay keys share server.properties. Saving them leaves every other line alone.
  const lines = async () => (await readFile(join(dir, "server.properties"), "utf8")).split("\n");
  const logged = async (pattern) => {
    for (let i = 0; i < 100; ++i) {
      if ((await rpc("recent_logs")).some(line => pattern.test(line.message))) return;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    assert.fail("not logged: " + pattern);
  };
  assert.deepEqual([settings.difficulty, settings.whiteList], ["easy", false]);
  const linesBefore = await lines();
  assert.ok(linesBefore.includes("rcon.password=hunter2") && linesBefore.includes("my-own-key=kept"));
  const play = { ...settings, difficulty: "hard", whiteList: true };
  const edited = await rpc("save_settings", { settings: play, expected: settings });
  assert.equal(edited.saved, true);
  assert.deepEqual(edited.waiting.sort(), ["difficulty", "whiteList"]);
  assert.deepEqual((await rpc("get_snapshot")).waiting.sort(), edited.waiting);
  const linesAfter = await lines();
  assert.equal(linesAfter.length, linesBefore.length);
  assert.deepEqual(linesAfter.filter((line, i) => line !== linesBefore[i]), ["difficulty=hard", "white-list=true"]);
  // The saved world is easy. The file wins on the next start.
  await rpc("run_command", { line: "difficulty" });
  await logged(/The difficulty is Easy/);
  assert.deepEqual((await rpc("restart_server", { settings: play })).waiting, []);
  await rpc("run_command", { line: "difficulty" });
  await logged(/The difficulty is Hard/);
  // Commands rewrite these two keys behind the page. Its older copy must still restart the server
  // and must not undo them.
  await rpc("run_command", { line: "whitelist off" });
  await rpc("run_command", { line: "setidletimeout 7" });
  let current;
  for (let i = 0; i < 100 && (current?.whiteList !== false || current.playerIdleTimeout !== 7); ++i) {
    await new Promise(resolve => setTimeout(resolve, 100));
    current = await rpc("current_settings");
  }
  assert.deepEqual(current, { ...play, whiteList: false, playerIdleTimeout: 7 });
  assert.equal((await rpc("restart_server", { settings: play })).state, "running");
  assert.deepEqual(await rpc("current_settings"), current);
  // A directory change on disk only applies after a full stop, not to the running generation.
  const custom = join(dir, "custom plugins");
  await mkdir(custom);
  await writeFile(join(dir, "desktop-plugins.json"), JSON.stringify(custom));
  const active = await rpc("list_plugins");
  assert.equal(active.running, true);
  assert.equal(active.directory, plugins);
  assert.deepEqual(active.plugins.map(p => p.id), ["panel_probe"]);
  assert.deepEqual(active.plugins[0].dependencies, dependencies);
  await rpc("run_command", { line: "list" });
  const reader = stream.body.pipeThrough(new TextDecoderStream()).getReader();
  let messages = "";
  while (
    !messages.includes("bamboo://metrics") ||
    !messages.includes("bamboo://state") ||
    !messages.includes("There are 0 of a max")
  ) {
    const { value, done } = await reader.read();
    assert.ok(!done);
    messages += value;
  }
  // Nobody is online, so a restart that waits for an empty server happens at once.
  const planned = await rpc("get_snapshot");
  await rpc("restart_server", { settings: play, whenEmpty: true });
  for (let i = 0; i < 100; i++) {
    const now = await rpc("get_snapshot");
    if (now.state === "running" && now.startedAtMs > planned.startedAtMs) break;
    assert.ok(i < 99, "the planned restart did not happen");
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.equal((await rpc("get_snapshot")).restartPlanned, false);
  assert.equal((await rpc("stop_server", {})).state, "stopped");
  assert.equal((await rpc("get_snapshot")).state, "stopped");
  await waitForSample(t => t === null);
  const original = await readFile(join(dir, "world", "level.dat"));
  assert.match((await finished("create_backup", { world: "stale" })).error.zh, /世界名称已有更新/);
  assert.deepEqual(await rpc("list_backups"), []);
  assert.deepEqual(await finished("create_backup", { world: settings.levelName }), { ok: true, error: null });
  const [backup] = await rpc("list_backups");
  assert.equal(backup.world, "world");
  assert.match(backup.name, /^bamboo-[0-9]+-[\da-f-]+\.zip$/i);
  assert.equal(backup.size, (await stat(join(dir, "backups", backup.name))).size);
  assert.ok(backup.size > 0);
  const [recorded] = (await rpc("timeline", { before: null, limit: 5, kinds: ["backup"] })).events;
  assert.deepEqual([recorded.ok, recorded.name, recorded.bytes], [true, backup.name, backup.size]);
  assert.deepEqual(await finished("verify_backup", { name: backup.name }), { ok: true, error: null });
  assert.equal((await finished("verify_backup", { name: "../backups/" + backup.name })).ok, false);
  // A corrupt CRC on level.dat is invisible to the lightweight list call.
  const path = join(dir, "backups", backup.name);
  const damaged = await readFile(path);
  const central = damaged.readUInt32LE(damaged.lastIndexOf("PK\x05\x06") + 16);
  assert.equal(damaged.readUInt32LE(central), 0x02014b50);
  damaged[central + 16] ^= 1;
  await writeFile(path, damaged);
  assert.deepEqual(await rpc("list_backups"), [backup]);
  assert.match((await finished("verify_backup", { name: backup.name })).error.zh, /level\.dat/);
  assert.deepEqual(await readFile(join(dir, "world", "level.dat")), original);
  assert.equal((await fetch(url + "backups/" + backup.name)).status, 404);
  const stopped = await rpc("list_plugins");
  assert.equal(stopped.directory, custom);
  assert.deepEqual(stopped.plugins, []);
  // Exercise shutdown while the server has an unsaved change. Check the
  // actual world data, not just a zero exit status or an existing level.dat.
  const storage = join(dir, "world", "data", "bamboo", "command_storage.dat");
  const marker = "saved_on_host_exit";
  assert.equal((await rpc("start_server", { settings: await rpc("load_settings") })).state, "running");
  await waitForSample(t => t?.phase === "running" && t.window);
  await rpc("run_command", { line: `data modify storage bamboo:shutdown test set value "${marker}"` });
  await rpc("run_command", { line: "data get storage bamboo:shutdown test" });
  let seen = false;
  for (let i = 0; i < 100 && !seen; i++) {
    const entries = await rpc("recent_logs");
    seen = entries.some(line => line.message.includes(marker) && !line.message.includes("data modify"));
    if (!seen) await new Promise(resolve => setTimeout(resolve, 100));
  }
  assert.ok(seen, "the world did not confirm the storage change");
  // Windows kills the process directly, so exercise explicit stop there.
  if (process.platform === "win32") await rpc("stop_server", {});
  child.kill("SIGTERM");
  const [code, signal] = await exit;
  // Node terminates Windows processes directly. Unix runs the panel's SIGTERM handler.
  if (process.platform === "win32") assert.equal(signal, "SIGTERM");
  else assert.equal(code, 0);
  assert.ok(gunzipSync(await readFile(storage)).includes(marker), "world not saved on exit");
});

test("restoring a backup keeps the world it replaces", { timeout: 90000 }, async (t) => {
  const { dir, rpc, rejected, finished } = await startPanel(t, []);
  const settings = await rpc("load_settings");
  const command = async (line) => rpc("run_command", { line: line });
  await rpc("start_server", { settings });
  await command("data modify storage bamboo:restore marker set value 1");
  await rpc("stop_server", {});
  assert.equal((await finished("create_backup", { world: "world" })).ok, true);
  const [backup] = await rpc("list_backups");
  const storage = join("data", "bamboo", "command_storage.dat");
  const old = await readFile(join(dir, "world", storage));

  await rpc("start_server", { settings });
  await command('data modify storage bamboo:restore marker set value "played on"');
  const restore = { name: backup.name, world: "world" };
  assert.match(await rejected("restore_backup", restore), /先停止服务器/);
  await rpc("stop_server", {});
  const played = await readFile(join(dir, "world", storage));
  assert.notDeepEqual(played, old);

  // Refused restores leave the world and its folder alone.
  const before = (await readdir(dir)).sort();
  const fails = async (args) => {
    const done = await finished("restore_backup", args);
    assert.equal(done.ok, false);
    return done.error.zh;
  };
  assert.match(await fails({ ...restore, world: "stale" }), /世界/);
  await fails({ ...restore, name: "../backups/" + backup.name });
  const path = join(dir, "backups", backup.name);
  const healthy = await readFile(path);
  await writeFile(path, healthy.subarray(0, healthy.length - 100));
  await fails(restore);
  await writeFile(path, healthy);
  assert.deepEqual((await readdir(dir)).sort(), before);
  assert.deepEqual(await readFile(join(dir, "world", storage)), played);

  assert.equal((await finished("restore_backup", restore)).ok, true);
  const [done] = (await rpc("timeline", { before: null, limit: 5, kinds: ["restored"] })).events;
  assert.equal(done.name, backup.name);
  assert.deepEqual(done.by, { kind: "panel" });
  assert.match(done.keptAs, /^world-before-restore-\d{8}-\d{6}$/);
  assert.deepEqual(await readFile(join(dir, "world", storage)), old);
  assert.deepEqual(await readFile(join(dir, done.keptAs, storage)), played);
  assert.deepEqual((await readdir(dir)).sort(), [...before, done.keptAs].sort());
  assert.equal((await rpc("start_server", { settings })).state, "running");

  // Another program on the same world: the start fails with the reason instead of reporting a
  // server that stops right away.
  const file = join(dir, "server.properties");
  const taken = createServer().listen(0, "127.0.0.1");
  await once(taken, "listening");
  const free = taken.address().port;
  taken.close();
  await once(taken, "close");
  await writeFile(file, (await readFile(file, "utf8")).replace(/^server-port=.*$/m, "server-port=" + free));
  const other = await startPanel(t, [], dir);
  const reason = await other.rejected("start_server", { settings: await other.rpc("load_settings") });
  assert.match(reason, /打不开世界.*另一个程序正开着这个世界/);
  const snapshot = await other.rpc("get_snapshot");
  assert.deepEqual([snapshot.state, snapshot.problem], ["stopped", null]);
  other.child.kill("SIGKILL");
  await other.exit;
  assert.equal((await rpc("stop_server", {})).problem, null);
});

test("admin lists and damaged settings can be handled from the page", { timeout: 90000 }, async (t) => {
  const { dir, rpc, rejected } = await startPanel(t, ["white-list=false"]);
  const json = async (name) => JSON.parse(await readFile(join(dir, name), "utf8"));
  const settled = async (name, matches) => {
    for (let i = 0; i < 100; ++i) {
      if (matches(await json(name).catch(() => []))) return;
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    assert.fail(name + " was not saved");
  };
  const gone = "11111111-2222-4333-8444-555555555555";
  await writeFile(join(dir, "banned-ips.json"), JSON.stringify([
    { ip: "192.0.2.7", created: "2026-01-01 00:00:00 +0000", source: "Server", expires: "forever", reason: "bots" },
  ]));
  await writeFile(join(dir, "whitelist.json"), JSON.stringify([{ uuid: gone, name: "Gone" }]));
  const settings = await rpc("load_settings");

  // Stopped: look, but do not touch.
  const saved = await rpc("rosters", { change: null });
  assert.deepEqual(saved.whitelist, [{ id: gone, name: "Gone" }]);
  assert.equal(saved.ipBans[0].ip, "192.0.2.7");
  assert.equal(saved.whitelistOn, false);
  const unban = { list: "ipBans", add: false, ip: "192.0.2.7" };
  assert.match(await rejected("rosters", { change: unban }), /没有在运行/);

  await rpc("start_server", { settings });
  assert.deepEqual(await rpc("rosters", { change: null }), saved);
  assert.deepEqual((await rpc("rosters", { change: unban })).ipBans, []);
  assert.deepEqual((await rpc("rosters", { change: { list: "whitelist", add: false, id: gone } })).whitelist, []);
  // Nobody is online. A name with command syntax stays a name.
  const name = "@a[x=1]";
  const banned = await rpc("rosters", { change: { list: "bans", add: true, name, reason: " 拆家\n@e " } });
  assert.equal(banned.bans.length, 1);
  assert.deepEqual([banned.bans[0].name, banned.bans[0].reason], [name, "拆家\n@e"]);
  const helper = { list: "operators", add: true, name: "a.b" };
  const [op] = (await rpc("rosters", { change: helper })).operators;
  assert.deepEqual([op.name, op.level], ["a.b", 4]);
  assert.match(await rejected("rosters", { change: { ...helper, name: "two words" } }), /1–16/);
  await settled("ops.json", list => list[0]?.uuid === op.id);
  await settled("banned-players.json", list => list[0]?.name === name && list[0].reason === "拆家\n@e");
  await settled("banned-ips.json", list => list.length === 0);
  await rpc("run_command", { line: "whitelist on" });
  const after = await rpc("rosters", { change: { list: "operators", add: false, id: op.id } });
  assert.deepEqual([after.operators, after.whitelistOn], [[], true]);
  await settled("ops.json", list => list.length === 0);
  await rejected("reset_settings");
  await rpc("stop_server", {});
  assert.deepEqual((await rpc("rosters", {})).bans, banned.bans);

  // A damaged file is kept under another name; the healthy one keeps its settings.
  assert.deepEqual(await rpc("damaged_settings"), []);
  await rejected("reset_settings");
  const broken = 'forwarding = "modern\n';
  await writeFile(join(dir, "bamboo.toml"), broken);
  assert.match(await rejected("load_settings"), /bamboo\.toml 第 1 行/);
  assert.deepEqual(await rpc("damaged_settings"), ["bamboo.toml"]);
  assert.deepEqual(await rpc("reset_settings"), ["bamboo.toml.broken"]);
  assert.equal(await readFile(join(dir, "bamboo.toml.broken"), "utf8"), broken);
  const fresh = await rpc("load_settings");
  assert.deepEqual([fresh.port, fresh.forwarding, fresh.whiteList], [settings.port, "off", true]);
});
