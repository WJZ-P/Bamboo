// Plugins from the web panel: upload, look, confirm with the token, install, switch, remove, edit.
// With BAMBOO_BUILT_PLUGINS (see test-panel-restart.mjs) real plugins are also run and restarted.
import assert from "node:assert/strict";
import { request } from "node:http";
import { mkdir, readdir, readFile, rm, stat, symlink, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { crc32, inflateRawSync } from "node:zlib";

import { startPanel } from "./lib/panel.mjs";

const built = process.env.BAMBOO_BUILT_PLUGINS;
const arm = process.arch === "arm64";
const [target, library] = {
  darwin: [(arm ? "aarch64" : "x86_64") + "-apple-darwin", id => `lib${id}.dylib`],
  linux: [(arm ? "aarch64" : "x86_64") + "-unknown-linux-gnu", id => `lib${id}.so`],
  win32: [(arm ? "aarch64" : "x86_64") + "-pc-windows-msvc", id => `${id}.dll`],
}[process.platform];

/** Just enough of a library to pass the look before installing. It cannot really be loaded. */
function hollowLibrary(salt) {
  const file = Buffer.alloc(1024);
  const u16 = (at, value) => file.writeUInt16LE(value, at);
  const u32 = (at, value) => file.writeUInt32LE(value, at);
  const entry = "bamboo_plugin_v1\0";
  if (process.platform === "darwin") {
    u32(0, 0xfeedfacf);
    u32(4, 0x01000000 | (arm ? 12 : 7));
    u32(16, 1);
    [2, 24, 56, 1, 72, entry.length + 1].forEach((word, i) => u32(32 + 4 * i, word));
    file[60] = 0x0f;
    file.write("_" + entry, 72, "latin1");
  } else if (process.platform === "linux") {
    file.write("\x7fELF\x02\x01", 0, "latin1");
    u16(18, arm ? 183 : 62);
    u32(40, 64);
    u16(58, 64);
    u16(60, 2);
    [[11, 1, 192, 24], [3, 0, 216, entry.length]].forEach(([kind, link, start, size], i) => {
      const at = 64 * (i + 1);
      u32(at + 4, kind);
      u32(at + 24, start);
      u32(at + 32, size);
      u32(at + 40, link);
    });
    file[198] = 1;
    file.write(entry, 216, "latin1");
  } else {
    file.write("MZ", 0, "latin1");
    u32(60, 64);
    file.write("PE\0\0", 64, "latin1");
    u16(68, arm ? 0xaa64 : 0x8664);
    u16(70, 1);
    u16(84, 240);
    u32(200, 0x1000);
    u32(340, 0x1000);
    u32(344, 512);
    u32(348, 400);
    u32(424, 1);
    u32(432, 0x1000 + 40);
    u32(440, 0x1000 + 44);
    file.write(entry, 444, "latin1");
  }
  file.write(salt, 1000, "latin1");
  return file;
}

/** A zip of stored files. */
function zip(files) {
  const parts = [];
  const directory = [];
  let at = 0;
  for (const [name, content] of Object.entries(files)) {
    const data = Buffer.from(content);
    const path = Buffer.from(name);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(20, 4);
    head.writeUInt32LE(crc32(data), 14);
    head.writeUInt32LE(data.length, 18);
    head.writeUInt32LE(data.length, 22);
    head.writeUInt16LE(path.length, 26);
    const entry = Buffer.alloc(46);
    entry.writeUInt32LE(0x02014b50, 0);
    entry.writeUInt16LE(20, 4);
    head.copy(entry, 6, 4, 28);
    entry.writeUInt32LE(at, 42);
    parts.push(head, path, data);
    directory.push(entry, path);
    at += 30 + path.length + data.length;
  }
  const size = directory.reduce((sum, part) => sum + part.length, 0);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(directory.length / 2, 8);
  end.writeUInt16LE(directory.length / 2, 10);
  end.writeUInt32LE(size, 12);
  end.writeUInt32LE(at, 16);
  return Buffer.concat([...parts, ...directory, end]);
}

/** The files of a zip, by name. */
function unzip(data) {
  const files = {};
  const end = data.lastIndexOf("PK\x05\x06", undefined, "latin1");
  let at = data.readUInt32LE(end + 16);
  for (let left = data.readUInt16LE(end + 10); left > 0; left--) {
    const [name, extra, comment] = [28, 30, 32].map(field => data.readUInt16LE(at + field));
    const head = data.readUInt32LE(at + 42);
    const start = head + 30 + data.readUInt16LE(head + 26) + data.readUInt16LE(head + 28);
    const packed = data.subarray(start, start + data.readUInt32LE(at + 20));
    const path = data.toString("utf8", at + 46, at + 46 + name);
    files[path] = data.readUInt16LE(at + 10) ? inflateRawSync(packed) : packed;
    at += 46 + name + extra + comment;
  }
  return files;
}

const manifest = (id, version, more = "") =>
  `id = "${id}"\nname = "The ${id}"\nversion = "${version}"\nabi = 1\nauthors = ["Alex"]\n${more}`;
const plugin = (id, version, more, extra = {}) => zip({
  "plugin.toml": manifest(id, version, more),
  [`lib/${target}/${library(id)}`]: hollowLibrary(version),
  ...extra,
});

function uploader({ url, headers }) {
  const send = (body, name = "a.zip", extra = {}) => fetch(url + "upload", {
    method: "POST",
    headers: { ...headers, "Content-Type": "application/zip", "X-File-Name": encodeURIComponent(name), ...extra },
    body,
    duplex: "half",
  });
  return {
    send,
    async upload(body, name) {
      const answer = await send(body, name);
      assert.equal(answer.status, 200, await answer.clone().text());
      return answer.json();
    },
    async refused(body, name) {
      const answer = await send(body, name);
      assert.equal(answer.status, 400);
      const reason = await answer.json();
      assert.ok(reason.zh && reason.en);
      return reason.en;
    },
  };
}

const visible = async folder => (await readdir(folder)).filter(name => !name.startsWith(".")).sort();
const byId = view => Object.fromEntries(view.plugins.map(one => [one.id, one]));

test("a package is looked at, installed, replaced, switched and removed while stopped", { timeout: 120000 }, async (t) => {
  const panel = await startPanel(t, []);
  const { dir, rpc, rejected } = panel;
  const { upload, refused, send } = uploader(panel);
  const plugins = join(dir, "plugins");
  const incoming = () => readdir(join(plugins, ".incoming"));

  assert.deepEqual((await rpc("list_plugins")).plugins, []);
  const draft = await upload(plugin("shop", "1.2.0", "[dependencies]\nvault = '>=2'"), "商店.zip");
  assert.equal(draft.id, "shop");
  assert.deepEqual(draft.authors, ["Alex"]);
  assert.deepEqual(draft.targets, [target]);
  assert.match(draft.sha256, /^[\da-f]{64}$/);
  assert.match(draft.trust.zh, /原生插件等于让别人的程序在这台机器上运行/);
  assert.match(draft.trust.en, /every file its account can reach/);
  assert.equal(draft.replaces, null);
  assert.equal(draft.problem, "dependency");
  assert.deepEqual(draft.missing, ["vault"]);
  assert.deepEqual(draft.facts, {
    kind: "dependency",
    needs: [{ id: "vault", requirement: ">=2", installed: null, off: false }],
  });
  assert.ok(draft.installable);
  // Looking installs nothing.
  assert.deepEqual(await visible(plugins), []);

  let view = await rpc("install_plugin", { token: draft.token });
  assert.deepEqual([view.running, view.restartNeeded, view.trouble], [false, false, 1]);
  assert.equal(view.plugins[0].file, "shop.zip");
  assert.equal(view.plugins[0].reason, "dependency");
  // A token works once.
  assert.match(await rejected("install_plugin", { token: draft.token }), /重新选一次/);
  assert.match(await rejected("install_plugin", { token: "../../server" }), /重新选一次/);
  await rpc("install_plugin", { token: (await upload(plugin("vault", "2.1.0"))).token });

  const older = await upload(plugin("shop", "1.1.0"));
  assert.deepEqual([older.replaces, older.downgrade, older.problem], ["1.2.0", true, null]);
  view = await rpc("install_plugin", { token: older.token });
  assert.equal(byId(view).shop.version, "1.1.0");
  assert.equal(view.trouble, 0);

  view = await rpc("set_plugin", { id: "vault", on: false });
  assert.equal(byId(view).vault.reason, "turnedOff");
  assert.equal(view.trouble, 0);
  view = await rpc("set_plugin", { id: "vault", on: true });
  assert.equal(byId(view).vault.state, "ready");
  await rejected("set_plugin", { id: "../shop", on: false });
  await rejected("remove_plugin", { file: "../server.properties", keepData: false });
  view = await rpc("remove_plugin", { file: "vault.zip", keepData: true });
  assert.deepEqual(view.plugins.map(one => one.id), ["shop"]);

  // What cannot be installed is told and not kept.
  const bad = await upload(plugin("shop", "9.0.0", "", { "../../outside": "x" }));
  assert.deepEqual([bad.installable, bad.problem, bad.facts], [false, "manifest", { kind: "layout", found: "unsafe" }]);
  await rejected("install_plugin", { token: bad.token });
  assert.equal((await upload("not a zip")).facts.found, "nothing");
  assert.match(await refused("PK", "EssentialsX.jar"), /Bukkit/);
  assert.match(await refused("\0asm", "greeter.wasm"), /wasm_host/);
  assert.deepEqual(await incoming(), []);

  await writeFile(join(plugins, "Essentials.jar"), "");
  view = await rpc("list_plugins");
  assert.deepEqual(view.strays, [{ file: "Essentials.jar", why: "bukkit" }]);

  // Every action is in the timeline.
  const { events } = await rpc("timeline", { limit: 50, kinds: ["plugin"] });
  assert.deepEqual(events.map(one => [one.by.kind, one.plugin, one.what, one.detail]).reverse(), [
    ["panel", "shop", "installed", "1.2.0"],
    ["panel", "vault", "installed", "2.1.0"],
    ["panel", "shop", "updated", "1.2.0 → 1.1.0"],
    ["panel", "vault", "off", null],
    ["panel", "vault", "on", null],
    ["panel", "vault", "removed", "2.1.0"],
  ]);

  const signedOut = await send(plugin("shop", "1.0.0"), "a.zip", { authorization: "Bearer nope" });
  assert.equal(signedOut.status, 401);
});

test("uploads are limited, and what breaks off leaves nothing behind", { timeout: 120000 }, async (t) => {
  const panel = await startPanel(t, []);
  const { dir, url, headers, rpc } = panel;
  const { upload, refused } = uploader(panel);
  const incoming = async () => (await readdir(join(dir, "plugins/.incoming")).catch(() => [])).length;
  const settled = async (count) => {
    for (let i = 0; i < 1500 && await incoming() !== count; i++) await delay(20);
    assert.equal(await incoming(), count);
  };
  // Without a declared size it is counted on arrival.
  // It ends a little past the limit: `fetch` may go on reading after the server has hung up, and a
  // stream without an end would then fill the memory.
  let left = 80;
  const long = new ReadableStream({
    pull: controller => left-- > 0 ? controller.enqueue(new Uint8Array(1 << 20)) : controller.close(),
  });
  const { hostname, port } = new URL(url);
  await assert.rejects(refused(long).then(why => { throw new Error(why); }));
  await settled(0);
  const begin = () => {
    const call = request({ hostname, port, path: "/upload", method: "POST", headers: { ...headers, "Content-Length": 1000 } });
    call.on("error", () => {});
    call.write("PK");
    return call;
  };
  const calls = [begin(), begin()];
  await settled(2);
  assert.match(await refused("PK"), /Two packages/);
  calls.forEach(call => call.destroy());
  await settled(0);
  // Those waiting for a decision are limited as well; the oldest goes first.
  const drafts = [];
  for (let i = 0; i < 9; i++) drafts.push(await upload(plugin("shop", `1.0.${i}`)));
  assert.equal(await incoming(), 8);
  await rpc("install_plugin", { token: drafts[8].token });
  assert.equal(await incoming(), 7);
});

test("a signed-in browser enters the token once more to install", { timeout: 120000 }, async (t) => {
  const { url, token, dir } = await startPanel(t, []);
  const origin = new URL(url).origin;
  const headers = { Origin: origin, "Content-Type": "application/json" };
  const login = await fetch(url + "login", { method: "POST", headers, body: JSON.stringify({ token }) });
  headers.Cookie = login.headers.get("set-cookie").split(";")[0];
  const call = (method, args) =>
    fetch(url + "api", { method: "POST", headers, body: JSON.stringify({ method, args }) });
  const answer = await fetch(url + "upload", { method: "POST", headers, body: plugin("shop", "1.0.0") });
  assert.equal(answer.status, 200);
  const draft = await answer.json();
  for (const key of [undefined, "", token + "x"]) {
    const refused = await call("install_plugin", { token: draft.token, key });
    assert.equal(refused.status, 403, "the session must survive");
    assert.ok((await refused.json()).zh);
  }
  assert.deepEqual(await visible(join(dir, "plugins")), []);
  assert.equal((await call("get_snapshot")).status, 200);
  // Guessing here counts like guessing at the sign-in.
  let last;
  for (let i = 0; i < 12 && last !== 429; i++) {
    last = (await call("install_plugin", { token: draft.token, key: "guess " + i })).status;
  }
  assert.equal(last, 429);
  const installed = await call("install_plugin", { token: draft.token, key: token });
  assert.equal(installed.status, 200);
  // Nothing else asks again.
  assert.equal((await call("set_plugin", { id: "shop", on: false })).status, 200);
  assert.equal((await call("remove_plugin", { file: "shop.zip", keepData: false })).status, 200);
  const log = await readFile(join(dir, "logs/latest.log"), "utf8");
  assert.ok(log.includes("installed a plugin"));
  assert.ok(!log.includes(token) && !log.includes(draft.token));
});

test("config files are edited in place and nothing else is reachable", { timeout: 120000 }, async (t) => {
  const { dir, rpc, rejected } = await startPanel(t, []);
  const home = join(dir, "plugins/shop");
  await mkdir(join(home, "lang"), { recursive: true });
  await writeFile(join(home, "config.toml"), "# note\r\npassword = \"hunter2\"\r\n");
  await writeFile(join(home, "lang/zh.json"), "{}");
  await writeFile(join(home, "data.db"), "");
  if (process.platform !== "win32") await symlink(join(dir, "server.properties"), join(home, "up.properties"));
  const files = await rpc("plugin_files", { id: "shop" });
  assert.deepEqual(files, [
    { name: "config.toml", bytes: 30, editable: true, checked: true },
    { name: "lang/zh.json", bytes: 2, editable: true, checked: true },
    { name: "data.db", bytes: 0, editable: false, checked: false },
  ]);
  for (const name of ["../../server.properties", "up.properties", "/etc/hosts", "lang/../config.toml"]) {
    await rejected("read_plugin_file", { id: "shop", name });
  }
  await rejected("plugin_files", { id: "../world" });
  const file = { id: "shop", name: "config.toml" };
  const { text, hash } = await rpc("read_plugin_file", file);
  assert.match(text, /hunter2/);
  assert.match(await rejected("write_plugin_file", { ...file, text: "a = 1\nb = ", hash }), /第 2 行/);
  const saved = await rpc("write_plugin_file", { ...file, text: "# note\npassword = \"hunter3\"\n", hash });
  assert.equal(await readFile(join(home, "config.toml"), "utf8"), "# note\r\npassword = \"hunter3\"\r\n");
  assert.match(await rejected("write_plugin_file", { ...file, text: "a = 1", hash }), /别的地方改过/);
  // Just under 256 KB of quotes doubles as JSON and still fits through.
  const large = `a = '${"\"".repeat(255 * 1024)}'`;
  await rpc("write_plugin_file", { ...file, text: large, hash: saved.hash });
  const log = await readFile(join(dir, "logs/latest.log"), "utf8");
  assert.ok(log.includes("edited a plugin's config file") && !log.includes("hunter"));
  await rejected("reload_plugin", { id: "shop" });
});

test("changes to running plugins wait for a restart and are told apart", {
  skip: !built && "set BAMBOO_BUILT_PLUGINS to the local build output",
  timeout: 120000,
}, async (t) => {
  const panel = await startPanel(t, []);
  const { dir, rpc } = panel;
  const { upload } = uploader(panel);
  const plugins = join(dir, "plugins");
  const real = async name => upload(await readFile(join(built, name + ".zip")), name + ".zip");
  const install = async draft => rpc("install_plugin", { token: draft.token });
  for (const name of ["bamboo_welcome", "bamboo_menus"]) {
    const draft = await real(name);
    assert.equal(draft.problem, null, JSON.stringify(draft));
    await install(draft);
  }
  // Passes the look, but there is nothing in it to load.
  await install(await upload(plugin("hollow", "1.0.0")));
  const settings = await rpc("load_settings");
  await rpc("start_server", { settings });
  let view = await rpc("list_plugins");
  assert.deepEqual([view.running, view.restartNeeded, view.trouble], [true, false, 1]);
  assert.equal(byId(view).hollow.reason, "loadFailed");
  assert.ok(view.plugins.every(one => one.pending === null));
  assert.equal(byId(view).bamboo_welcome.state, "enabled");
  const failures = async () => (await rpc("timeline", { limit: 50, kinds: ["plugin"] })).events
    .filter(one => one.what === "failed");
  for (let i = 0; i < 1000 && !(await failures()).length; i++) await delay(50);
  assert.equal((await failures()).length, 1);

  // Replace, turn off, add and remove while it runs.
  await install(await upload(plugin("hollow", "1.1.0")));
  await rpc("set_plugin", { id: "bamboo_menus", on: false });
  await install(await real("bamboo_essentials"));
  view = await rpc("remove_plugin", { file: "bamboo_welcome.zip", keepData: false });
  assert.ok(view.restartNeeded);
  const now = byId(view);
  assert.deepEqual([now.hollow.pending, now.hollow.version, now.hollow.pendingVersion], ["update", "1.0.0", "1.1.0"]);
  assert.deepEqual([now.bamboo_menus.pending, now.bamboo_menus.state], ["off", "enabled"]);
  assert.deepEqual([now.bamboo_essentials.pending, now.bamboo_essentials.state], ["install", "ready"]);
  assert.deepEqual([now.bamboo_welcome.pending, now.bamboo_welcome.state], ["remove", "enabled"]);
  // Its data stays until it has stopped writing.
  assert.deepEqual(await visible(plugins), [
    "bamboo_essentials.zip", "bamboo_menus", "bamboo_menus.off", "bamboo_menus.zip",
    "bamboo_welcome", "bamboo_welcome.remove", "hollow", "hollow.zip",
  ]);
  await rpc("restart_server", { settings });
  view = await rpc("list_plugins");
  assert.equal(view.restartNeeded, false);
  assert.deepEqual(
    view.plugins.map(one => [one.id, one.state, one.reason]).sort(),
    [["bamboo_essentials", "enabled", null], ["bamboo_menus", "skipped", "turnedOff"], ["hollow", "skipped", "loadFailed"]],
  );
  assert.ok(!(await visible(plugins)).some(name => name.startsWith("bamboo_welcome")));
  await rpc("stop_server", {});
  view = await rpc("list_plugins");
  assert.ok(!view.running && view.plugins.every(one => one.pending === null && one.msPerTick === 0));
});

test("a loose plugin runs its new code after a stop and start in the same panel", {
  skip: !built && "set BAMBOO_BUILT_PLUGINS to the local build output",
  timeout: 120000,
}, async (t) => {
  const { dir, rpc } = await startPanel(t, []);
  const home = join(dir, "plugins/bamboo_menus");
  const files = unzip(await readFile(join(built, "bamboo_menus.zip")));
  await mkdir(join(home, "lib", target), { recursive: true });
  await writeFile(join(home, "plugin.toml"), files["plugin.toml"]);
  const path = join(home, "lib", target, library("bamboo_menus"));
  await writeFile(path, files[`lib/${target}/${library("bamboo_menus")}`]);
  const settings = await rpc("load_settings");
  await rpc("start_server", { settings });
  assert.equal((await rpc("list_plugins")).plugins[0].state, "enabled");
  // The library it runs is a copy, so the original can go while it runs, on Windows as well.
  await rm(path);
  await writeFile(path, hollowLibrary("2"));
  assert.equal((await rpc("list_plugins")).plugins[0].pending, "update");
  await rpc("stop_server", {});
  await rpc("start_server", { settings });
  // The new file holds nothing to run; still running the old code would show as enabled.
  assert.equal((await rpc("list_plugins")).plugins[0].reason, "loadFailed");
  const view = await rpc("remove_plugin", { file: "bamboo_menus", keepData: true });
  assert.equal(view.plugins[0].pending, "remove");
  await stat(join(home, "plugin.toml"));
  await rpc("stop_server", {});
  assert.deepEqual((await rpc("list_plugins")).plugins, []);
  await rpc("start_server", { settings });
  await assert.rejects(stat(join(home, "plugin.toml")), { code: "ENOENT" });
  await rpc("stop_server", {});
});
