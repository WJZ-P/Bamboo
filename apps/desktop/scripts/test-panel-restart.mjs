// Opt in with BAMBOO_BUILT_PLUGINS pointing to our own freshly built native ZIPs.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";

import { PANEL_BIN } from "./lib/panel.mjs";

const plugins = process.env.BAMBOO_BUILT_PLUGINS;
const expectedIds = ["bamboo_essentials", "bamboo_lands", "bamboo_welcome"];
test("every tab sees each restart, all bundled plugins reload and the world still saves", {
  skip: !plugins && "set BAMBOO_BUILT_PLUGINS to the local build output",
  timeout: 90000,
}, async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "bamboo-panel-restart-"));
  const streams = [];
  let child;
  let exit;
  t.after(async () => {
    for (const stream of streams) stream.destroy();
    if (child?.exitCode === null && !child.signalCode) child.kill("SIGKILL");
    await exit;
    await rm(dir, { recursive: true, force: true, maxRetries: 3 });
  });
  await mkdir(join(dir, "plugins"));
  for (const id of expectedIds) {
    await copyFile(join(plugins, id + ".zip"), join(dir, "plugins", id + ".zip"));
  }
  const reservation = createServer();
  reservation.listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const { port } = reservation.address();
  await writeFile(join(dir, "server.properties"), [
    "server-ip=127.0.0.1", "server-port=" + port, "online-mode=false",
    "level-type=minecraft:flat", "view-distance=3", "simulation-distance=3", "max-players=27", "",
  ].join("\n"));
  reservation.close();
  await once(reservation, "close");
  const token = randomBytes(32).toString("hex");
  child = spawn(PANEL_BIN, ["--server-dir", dir, "--port", "0"], {
    env: { ...process.env, BAMBOO_PANEL_TOKEN: token, RUST_LOG: "info" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  exit = once(child, "exit");
  const url = await new Promise((resolve, reject) => {
    createInterface({ input: child.stdout }).on("line", (line) => {
      if (line.startsWith("Bamboo panel http://127.0.0.1:")) resolve(line.split(" ").at(-1));
    });
    exit.then(() => reject(new Error("panel exited during startup")), reject);
  });
  const headers = { authorization: "Bearer " + token, "Content-Type": "application/json" };
  const rpc = async (method, args) => {
    const response = await fetch(url + "api", { method: "POST", headers, body: JSON.stringify({ method, args }), signal: t.signal });
    assert.equal(response.status, 200, method);
    return response.json();
  };
  async function subscribe() {
    const response = await fetch(url + "events", { method: "POST", headers, signal: t.signal });
    assert.equal(response.status, 200);
    const stream = Readable.fromWeb(response.body);
    streams.push(stream);
    const lines = createInterface({ input: stream });
    const next = lines[Symbol.asyncIterator]();
    return async () => {
      for (;;) {
        const { done, value } = await next.next();
        assert.ok(!done, "panel stream closed early");
        const [event, payload] = JSON.parse(value);
        // Starting and stopping are announced too; wait for where they lead.
        if (event === "bamboo://state" && /^(running|stopped)$/.test(payload.state)) return payload;
      }
    };
  }
  const tabs = await Promise.all([subscribe(), subscribe()]);
  const state = async () => {
    const [a, b] = await Promise.all(tabs.map(next => next()));
    assert.deepEqual(a, b);
    assert.deepEqual(a, await rpc("get_snapshot"));
    return a;
  };
  const ready = async () => {
    let last;
    for (let i = 0; i < 250; i++) {
      const snapshot = await rpc("list_plugins");
      last = snapshot.plugins.map(({ id, state, detail }) => ({ id, state, detail }));
      if (snapshot.devRestart && last.length === expectedIds.length && last.every(p => p.state === "enabled")) {
        assert.deepEqual(last.map(p => p.id).sort(), expectedIds);
        return;
      }
      await delay(100);
    }
    assert.fail("not all bundled plugins reloaded: " + JSON.stringify(last));
  };
  const settings = await rpc("load_settings");
  const initial = await rpc("start_server", { settings });
  assert.deepEqual(await state(), initial);
  assert.ok(initial.state === "running" && initial.startedAtMs > 0);
  assert.equal(initial.maxPlayers, 27);
  await ready();
  // A single transition misses leaked locks or a listener tied to the first
  // generation. Each restart must still load Lands and reacquire its lock.
  let previous = initial.startedAtMs;
  for (let round = 0; round < 4; ++round) {
    await rpc("dev_restart");
    const restarted = await state();
    assert.ok(restarted.startedAtMs > previous);
    assert.deepEqual(restarted, { ...initial, startedAtMs: restarted.startedAtMs });
    previous = restarted.startedAtMs;
    await ready();
  }
  const stopped = await rpc("stop_server", {});
  assert.deepEqual(await state(), stopped);
  assert.equal(stopped.state, "stopped");
  assert.equal(stopped.startedAtMs, null);
  const finished = async (method, args) => {
    const { id } = await rpc(method, args);
    for (;;) {
      const { done } = (await rpc("jobs")).find(job => job.id === id);
      if (done) return done.ok;
      await delay(50);
    }
  };
  assert.ok(await finished("create_backup", { world: settings.levelName }));
  const [archive] = await rpc("list_backups");
  assert.ok(await finished("verify_backup", { name: archive.name }));
});
