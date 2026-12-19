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

const plugins = process.env.BAMBOO_BUILT_PLUGINS;
test("dev restart publishes a full new generation to every panel tab", {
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
  await copyFile(join(plugins, "bamboo_welcome.zip"), join(dir, "plugins", "bamboo_welcome.zip"));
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
  child = spawn(process.env.PANEL_BIN || "target/debug/bamboo-panel", ["--server-dir", dir, "--port", "0"], {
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
        if (event === "bamboo://state") return payload;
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
    for (let i = 0; i < 250; i++) {
      const snapshot = await rpc("list_plugins");
      if (snapshot.devRestart && snapshot.plugins.some(p => p.id === "bamboo_welcome" && p.state === "enabled")) return;
      await delay(100);
    }
    assert.fail("the native plugin was not enabled");
  };
  const settings = await rpc("load_settings");
  const initial = await rpc("start_server", { settings });
  assert.deepEqual(await state(), initial);
  assert.ok(initial.running && initial.startedAtMs > 0);
  assert.equal(initial.maxPlayers, 27);
  await ready();
  await rpc("dev_restart");
  const restarted = await state();
  assert.ok(restarted.startedAtMs > initial.startedAtMs);
  assert.deepEqual(restarted, { ...initial, startedAtMs: restarted.startedAtMs });
  await ready();
  const stopped = await rpc("stop_server");
  assert.deepEqual(await state(), stopped);
  assert.equal(stopped.running, false);
  assert.equal(stopped.startedAtMs, null);
});
