// Signing in to the panel, the addresses it answers to, and what it does against forged requests.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createGunzip } from "node:zlib";

import { PANEL_BIN, startPanel } from "./lib/panel.mjs";

const PUBLIC = "https://panel.example.com";
const CHROME = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/** Send exactly these headers. `fetch` would not let a test forge Host, Origin or Cookie. */
async function open(url, path, { headers = {}, body, method = body === undefined ? "GET" : "POST" } = {}) {
  const { hostname, port, host } = new URL(url);
  const call = request({ hostname, port, path, method, setHost: false, agent: false, headers: { Host: host, ...headers } });
  call.end(body);
  const [response] = await once(call, "response");
  return response;
}
async function send(url, path, options) {
  const response = await open(url, path, options);
  const text = Buffer.concat(await response.toArray()).toString();
  const json = response.headers["content-type"]?.startsWith("application/json");
  return { status: response.statusCode, headers: response.headers, body: json ? JSON.parse(text) : text };
}

/** A browser at `origin`: it keeps its cookies and always says where a request comes from. */
function browser(url, origin = new URL(url).origin, extra = {}) {
  const jar = new Map();
  const headers = () => ({
    Origin: origin,
    "Content-Type": "application/json",
    "User-Agent": CHROME,
    ...(jar.size ? { Cookie: [...jar].map(pair => pair.join("=")).join("; ") } : {}),
    ...extra,
  });
  const post = async (path, body = {}, more = {}) => {
    const answer = await send(url, path, { headers: { ...headers(), ...more }, body: JSON.stringify(body) });
    for (const line of answer.headers["set-cookie"] ?? []) {
      const [name, value] = line.split(";")[0].split("=");
      if (value) jar.set(name, value);
      else jar.delete(name);
    }
    return answer;
  };
  return {
    jar,
    headers,
    post,
    login: (token, remember = false) => post("/login", { token, remember }),
    snapshot: more => post("/api", { method: "get_snapshot" }, more).then(answer => answer.status),
    events: more => open(url, "/events", { headers: { ...headers(), ...more }, method: "POST" }),
  };
}

test("one sign-in lasts through reloads and restarts, and ends at once when told to", { timeout: 60000 }, async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "bamboo-access-"));
  t.after(() => rm(dir, { recursive: true }));
  const panel = await startPanel(t, [], dir);
  const { url, token } = panel;
  const laptop = browser(url);
  assert.equal(await laptop.snapshot(), 401);
  const refused = await laptop.login(token + "x");
  assert.equal(refused.status, 401);
  assert.ok(refused.body.zh && refused.body.en && !refused.headers["set-cookie"]);
  const first = await laptop.login(token);
  assert.equal(first.status, 200);
  assert.match(first.headers["set-cookie"][0], /^bamboo_[\da-f]{8}=[\da-f]{64}; Path=\/; HttpOnly; SameSite=Strict$/);
  assert.equal(await laptop.snapshot(), 200);
  const phone = browser(url, undefined, {
    "User-Agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Version/18.0 Mobile/15E148 Safari/604.1",
  });
  assert.match((await phone.login(token, true)).headers["set-cookie"][0], /; SameSite=Strict; Max-Age=2592000$/);
  // Entering the token again in the same browser does not leave a second entry behind.
  await phone.login(token, true);
  const devices = (await laptop.post("/devices")).body;
  assert.deepEqual(
    devices.map(({ current, browser, os, remembered }) => [current, browser, os, remembered]),
    [[true, "Chrome", "Windows", false], [false, "Safari", "iPhone", true]],
  );
  assert.ok(devices[1].untilMs - devices[1].createdAtMs === 30 * 86400_000);

  // Scripts keep sending the token and need no session.
  assert.equal((await panel.rpc("get_snapshot")).state, "stopped");
  const scripted = await fetch(url + "devices", { method: "POST", headers: panel.headers });
  assert.deepEqual((await scripted.json()).map(device => device.current), [false, false]);

  // Another program that listens on the same machine has the panel's cookie sent to it, and pages it
  // serves count as the same site. Only their Origin gives them away.
  for (const more of [
    { Origin: "http://127.0.0.1:1" },
    { Origin: "null" },
    { "Sec-Fetch-Site": "same-site" },
    { "Sec-Fetch-Site": "cross-site" },
  ]) {
    assert.ok([401, 421].includes(await laptop.snapshot(more)), JSON.stringify(more));
  }
  const { Origin: _, ...silent } = laptop.headers();
  assert.equal((await send(url, "/api", { headers: silent, body: '{"method":"get_snapshot"}' })).status, 401);
  assert.equal((await send(url, "/events", { headers: silent, method: "POST" })).status, 401);

  // A device that is signed out loses its open stream as well.
  const stream = await phone.events();
  assert.equal(stream.statusCode, 200);
  const ended = once(stream.resume(), "end");
  const left = await laptop.post("/devices/forget", { id: devices[1].id });
  assert.deepEqual(left.body.map(device => device.current), [true]);
  await ended;
  assert.equal(await phone.snapshot(), 401);
  assert.equal((await phone.events()).statusCode, 401);
  await phone.login(token, true);
  await browser(url).login(token);
  assert.equal((await laptop.post("/devices/forget", { id: null })).body.length, 1);
  assert.equal(await phone.snapshot(), 401);
  await phone.login(token, true);

  // Signing out clears the cookie, and a copy of it is worth nothing.
  const copy = new Map(laptop.jar);
  assert.match((await laptop.post("/logout")).headers["set-cookie"][0], /=; Path=\/; HttpOnly; SameSite=Strict; Max-Age=0$/);
  assert.equal(laptop.jar.size, 0);
  copy.forEach((value, name) => laptop.jar.set(name, value));
  assert.equal(await laptop.snapshot(), 401);

  // The token pasted into the console by mistake goes nowhere: not to the log, not to the players.
  assert.match(await panel.rejected("run_command", { line: "say " + token }), /令牌/);
  assert.match(await panel.rejected("say", { text: token, place: "chat", to: null }), /令牌/);
  const seen = JSON.stringify(await panel.rpc("recent_logs"));
  assert.ok(seen.includes("signed in to the web panel") && !seen.includes(token));

  const stop = async ({ child, exit }) => {
    child.kill("SIGTERM");
    await exit;
  };
  await stop(panel);
  const secrets = [token, ...phone.jar.values(), ...copy.values()];
  for (const file of (await readdir(dir, { recursive: true, withFileTypes: true })).filter(file => file.isFile())) {
    const text = await readFile(join(file.parentPath, file.name), "latin1");
    assert.ok(!secrets.some(secret => text.includes(secret)), file.name + " holds a secret");
  }
  const again = await startPanel(t, [], dir, { token });
  const moved = browser(again.url);
  phone.jar.forEach((value, name) => moved.jar.set(name, value));
  assert.equal(await moved.snapshot(), 200, "a remembered device was signed out by a restart");
  await stop(again);
  const renamed = await startPanel(t, [], dir);
  const old = browser(renamed.url);
  phone.jar.forEach((value, name) => old.jar.set(name, value));
  assert.equal(await old.snapshot(), 401, "a new token has to end every session");
  await stop(renamed);
  const back = await startPanel(t, [], dir, { token });
  const revived = browser(back.url);
  phone.jar.forEach((value, name) => revived.jar.set(name, value));
  assert.equal(await revived.snapshot(), 401, "going back to the old token revived a session");
});

test("only the panel's own addresses work, whatever the forwarding headers say", { timeout: 60000 }, async (t) => {
  const { url, token, rpc, finished } = await startPanel(t, [], undefined, { args: ["--public-url", PUBLIC + "/"] });
  const local = new URL(url).host;
  const forged = {
    "X-Forwarded-Host": "panel.example.com",
    "X-Forwarded-Proto": "https",
    "X-Forwarded-For": "127.0.0.1",
    "X-Real-IP": "127.0.0.1",
    Forwarded: "for=127.0.0.1;host=panel.example.com;proto=https",
  };
  // A name that was pointed at this machine (DNS rebinding) gets nothing, not even the page.
  for (const Host of ["evil.test", "evil.test:" + new URL(url).port, "127.0.0.1.evil.test", "panel.example.com:8443"]) {
    for (const more of [{}, forged]) {
      const page = await send(url, "/", { headers: { Host, ...more } });
      assert.equal(page.status, 421, Host);
      assert.ok(page.body.includes("--public-url https://" + Host), page.body);
      const bearer = { Host, Authorization: "Bearer " + token, "Content-Type": "application/json", ...more };
      assert.equal((await send(url, "/api", { headers: bearer, body: '{"method":"get_snapshot"}' })).status, 421);
      assert.equal((await send(url, "/download/x", { headers: { Host, ...more } })).status, 421);
      assert.equal((await browser(url, "https://" + Host, { Host, ...more }).login(token)).status, 421);
    }
  }
  const tricked = await browser(url, "https://evil.test", forged).login(token);
  assert.equal(tricked.status, 421);
  assert.ok(tricked.body.zh.includes("--public-url https://evil.test"));
  // Browsers name the page when they fetch its script. It has to load even where nothing else will,
  // or there would be nothing to show the reason in.
  const script = (await (await fetch(url)).text()).match(/src="(\/assets\/[^"]+)"/)[1];
  assert.equal((await send(url, script, { headers: { Origin: "https://elsewhere.test" } })).status, 200);

  // The proxy may pass Host on or put its own there; the browser is on https either way.
  for (const Host of ["panel.example.com", local]) {
    const outside = browser(url, PUBLIC, { Host });
    const answer = await outside.login(token, true);
    assert.equal(answer.status, 200);
    assert.match(
      answer.headers["set-cookie"][0],
      /^__Host-bamboo_[\da-f]{8}=[\da-f]{64}; Path=\/; HttpOnly; SameSite=Strict; Secure; Max-Age=2592000$/,
    );
    assert.equal(await outside.snapshot(), 200);
    // A password on the proxy itself reaches the panel as well and is no wrong token.
    assert.equal(await outside.snapshot({ Authorization: "Basic YTpi" }), 200);
    assert.equal(await outside.snapshot({ Origin: "http://panel.example.com" }), 421);
    assert.equal(await outside.snapshot({ Origin: "https://evil.test" }), 421);
    // Downloads are plain visits without an Origin. Their cookie is for https as well.
    const { levelName: world } = await rpc("load_settings");
    if (!(await rpc("list_backups")).length) {
      await rpc("start_server", { settings: await rpc("load_settings") });
      await finished("create_backup", { world });
      await rpc("stop_server", {});
    }
    const [{ name }] = await rpc("list_backups");
    const { url: address } = (await outside.post("/api", { method: "reveal_backup", args: { name } })).body;
    const { Origin: _, ...visit } = outside.headers();
    const file = await open(url, address, { headers: visit });
    file.destroy();
    assert.equal(file.statusCode, 200);
    assert.match(file.headers["set-cookie"][0], /SameSite=Strict; Secure$/);
    const resume = file.headers["set-cookie"][0].split(";")[0];
    const carryOn = async Cookie => {
      const { status } = await send(url, address, { headers: { ...visit, Cookie, Range: "bytes=1-2" } });
      return status;
    };
    // The session cookie may be gone after the browser was closed; the download's own is enough.
    assert.deepEqual([await carryOn(resume), await carryOn(visit.Cookie + "; " + resume)], [206, 206]);
    assert.match((await outside.post("/logout")).headers["set-cookie"][0], /^__Host-.*; Secure; Max-Age=0$/);
    assert.equal(outside.jar.size, 0);
    // Signed out, it cannot go on with the download either.
    assert.deepEqual([await carryOn(resume), await carryOn(visit.Cookie + "; " + resume)], [404, 404]);
  }
  // An SSH tunnel still works, and forged headers do not turn it into https.
  const tunnel = browser(url, undefined, forged);
  assert.doesNotMatch((await tunnel.login(token)).headers["set-cookie"][0], /Secure|__Host/);
  assert.equal(await tunnel.snapshot(), 200);
});

test("wrong tokens are slowed down and never keep the right one out", { timeout: 60000 }, async (t) => {
  const { url, token, rpc } = await startPanel(t, []);
  const stranger = browser(url);
  const statuses = [];
  let last;
  for (let i = 0; i < 12; i++) statuses.push((last = await stranger.login("guess" + i)).status);
  assert.deepEqual(statuses, [...Array(10).fill(401), 429, 429]);
  assert.equal(last.headers["retry-after"], "10");
  // The token in Authorization counts the same way, a stale cookie does not.
  const guess = { Authorization: "Bearer guess" };
  assert.equal(await stranger.snapshot(guess), 429);
  assert.equal(await stranger.snapshot(), 401);
  let flooding = true;
  const flood = Array.from({ length: 60 }, async () => {
    while (flooding) await browser(url).login("guess", true);
  });
  for (let i = 0; i < 5; i++) {
    const began = performance.now();
    const owner = browser(url);
    assert.equal((await owner.login(token)).status, 200);
    assert.equal(await owner.snapshot(), 200);
    await rpc("get_snapshot");
    assert.ok(performance.now() - began < 1000, "the owner had to wait");
  }
  flooding = false;
  await Promise.all(flood);
  const warned = (await rpc("recent_logs")).filter(line => line.message.includes("wrong tokens"));
  assert.equal(warned.length, 1);
});

test("events arrive compressed one by one, and the page can be put on a phone", { timeout: 60000 }, async (t) => {
  const { url, token } = await startPanel(t, []);
  const me = browser(url, undefined, { "Accept-Encoding": "gzip" });
  await me.login(token);
  const stream = await me.events();
  assert.equal(stream.headers["content-encoding"], "gzip");
  assert.equal(stream.headers["x-accel-buffering"], "no");
  assert.match(stream.headers["cache-control"], /no-store, no-transform/);
  const reader = stream.pipe(createGunzip()).setEncoding("utf8")[Symbol.asyncIterator]();
  let text = "";
  const times = [];
  while (times.length < 3) {
    text += (await reader.next()).value;
    const lines = text.split("\n");
    text = lines.pop();
    for (const line of lines) if (JSON.parse(line)[0] === "bamboo://metrics") times.push(performance.now());
  }
  assert.ok(times[2] - times[0] > 1000, "samples a second apart came in one go");
  stream.destroy();
  // Long answers are compressed too, short ones are not worth it.
  const day = JSON.stringify({ method: "history", args: { range: "24h", points: 500 } });
  const long = await open(url, "/api", { headers: me.headers(), body: day });
  assert.equal(long.headers["content-encoding"], "gzip");
  const unpacked = Buffer.concat(await long.pipe(createGunzip()).toArray());
  assert.ok(unpacked.length > 1400 && JSON.parse(unpacked));
  const short = await send(url, "/api", { headers: me.headers(), body: '{"method":"get_snapshot"}' });
  assert.equal(short.headers["content-encoding"], undefined);
  assert.equal(short.body.state, "stopped");

  const page = await (await fetch(url)).text();
  const link = page.match(/rel="manifest" href="\/([^"]+)"/)[1];
  const found = await fetch(url + link);
  assert.equal(found.headers.get("content-type"), "application/manifest+json");
  const manifest = await found.json();
  assert.deepEqual([manifest.start_url, manifest.display], ["/", "standalone"]);
  const icons = [...manifest.icons, { src: page.match(/apple-touch-icon" href="([^"]+)"/)[1], sizes: "180x180" }];
  for (const { src, sizes } of icons) {
    const icon = await fetch(new URL(src, url));
    assert.equal(icon.headers.get("content-type"), "image/png");
    const bytes = Buffer.from(await icon.arrayBuffer());
    assert.equal(bytes.readUInt32BE(16) + "x" + bytes.readUInt32BE(20), sizes);
  }
});

test("a panel that can be opened from outside needs https and a proper token", async () => {
  const start = async (token, url) => {
    const child = spawn(PANEL_BIN, ["--port", "0", "--server-dir", join(tmpdir(), "bamboo-never"), "--public-url", url], {
      env: { ...process.env, BAMBOO_PANEL_TOKEN: token }, stdio: ["ignore", "ignore", "pipe"],
    });
    let said = "";
    child.stderr.setEncoding("utf8").on("data", text => said += text);
    const [code] = await once(child, "close");
    assert.equal(code, 1);
    assert.ok(!said.includes(token));
    return said;
  };
  assert.match(await start("password".repeat(4), PUBLIC), /太好猜[\s\S]*too easy to guess/);
  for (const url of ["http://panel.example.com", PUBLIC + "/bamboo", "panel.example.com"]) {
    assert.match(await start("0123456789abcdef".repeat(2), url), /--public-url/);
  }
});
