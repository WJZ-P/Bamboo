// Run against a freshly built headless binary. The world and the admin token are temporary.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";

test("headless UI, commands, snapshots and graceful shutdown", { timeout: 90000 }, async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "bamboo-panel-"));
  const token = randomBytes(32).toString("hex");
  const reservation = createServer();
  reservation.listen(0, "127.0.0.1");
  await once(reservation, "listening");
  const { port } = reservation.address();
  await writeFile(
    join(dir, "server.properties"),
    [
      "server-ip=127.0.0.1",
      "server-port=" + port,
      "level-type=minecraft:flat",
      "view-distance=3",
      "simulation-distance=3",
      "online-mode=false",
      "",
    ].join("\n"),
  );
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
    await rm(dir, { recursive: true });
  });
  const url = await new Promise((resolve, reject) => {
    createInterface({ input: child.stdout }).on("line", (line) => {
      if (line.startsWith("Bamboo panel http://127.0.0.1:")) resolve(line.split(" ").at(-1));
    });
    exit.then(() => reject(new Error("panel exited during startup")), reject);
  });
  const headers = { authorization: "Bearer " + token, "Content-Type": "application/json" };
  const rpc = async (method, args) => {
    const result = await fetch(url + "api", { method: "POST", headers, body: JSON.stringify({ method, args }) });
    assert.equal(result.status, 200, method);
    return result.json();
  };
  const html = await (await fetch(url)).text();
  assert.match(html, /src="\/assets\/.*\.js"/);
  assert.equal((await fetch(url + "server.properties")).status, 404);
  for (const endpoint of ["api", "events"]) {
    assert.equal((await fetch(url + endpoint, { method: "POST" })).status, 401);
  }
  const stream = await fetch(url + "events", { method: "POST", headers });
  assert.ok(stream.ok);
  const settings = await rpc("load_settings");
  settings.motd = "Panel test";
  await rpc("save_settings", { settings });
  assert.equal((await rpc("load_settings")).motd, settings.motd);
  assert.equal((await rpc("start_server", { settings })).running, true);
  assert.equal((await rpc("list_plugins")).running, true);
  await rpc("send_command", { command: "list" });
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
  assert.equal((await rpc("stop_server")).running, false);
  assert.equal((await rpc("get_snapshot")).running, false);
  child.kill("SIGTERM");
  assert.equal((await exit)[0], 0);
});
