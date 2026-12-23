// Starts a freshly built headless panel for a test. The world and the admin token are temporary.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

export const PANEL_BIN = process.env.PANEL_BIN || fileURLToPath(
  new URL("../../../../target/debug/bamboo-panel" + (process.platform === "win32" ? ".exe" : ""), import.meta.url),
);

/** Start a panel on a new server directory with the given extra server.properties lines.
 * `args` go on the command line; `token` is random unless given. */
export async function startPanel(t, properties, dir, { args = [], token = randomBytes(32).toString("hex") } = {}) {
  const own = !dir;
  dir ??= await mkdtemp(join(tmpdir(), "bamboo-panel-"));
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
  const child = spawn(PANEL_BIN, ["--server-dir", dir, "--port", "0", ...args], {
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
    for (const until = Date.now() + 180_000; Date.now() < until;) {
      const job = (await rpc("jobs")).find(job => job.id === id);
      if (job.done) return job.done;
      await new Promise(resolve => setTimeout(resolve, 50));
    }
    assert.fail(method + " did not finish");
  };
  return { dir, token, port, child, exit, url, headers, rpc, rejected, finished };
}
