const { chromium } = require("playwright"),
  fs = require("fs"),
  path = require("path"),
  crypto = require("crypto"),
  net = require("net"),
  { once } = require("events"),
  { spawn } = require("child_process"),
  readline = require("readline"),
  assert = require("assert");
const out = path.resolve(process.env.TEASER_OUT || "target/teaser");
fs.mkdirSync(out, { recursive: true });
const dir = fs.mkdtempSync(path.resolve(out, "world-")),
  docs = path.join(out, "capture");
fs.mkdirSync(docs, { recursive: true });
let p, b, api, ended;
(async () => {
  let r = net.createServer();
  r.listen(0, "127.0.0.1");
  await once(r, "listening");
  const { port } = r.address();
  r.close();
  await once(r, "close");
  fs.writeFileSync(
    path.join(dir, "server.properties"),
    "server-ip=127.0.0.1\nserver-port=" +
      port +
      "\nlevel-type=minecraft:flat\nlevel-seed=0\nonline-mode=false\nview-distance=3\nsimulation-distance=3\npause-when-empty-seconds=-1\nmotd=Bamboo  0.1.0-beta.1\n",
  );
  fs.mkdirSync(path.join(dir, "plugins"));
  for (let name of ["bamboo_essentials", "bamboo_lands", "bamboo_welcome"])
    fs.copyFileSync(
      path.join(process.env.BAMBOO_BUILT_PLUGINS || "target/plugin-packages", name + ".zip"),
      path.join(dir, "plugins", name + ".zip"),
    );
  let key = crypto.randomBytes(32).toString("hex");
  p = spawn(
    path.resolve(
      process.env.PANEL_BIN || "target/release/bamboo-panel" + (process.platform === "win32" ? ".exe" : ""),
    ),
    ["--server-dir", dir, "--port", "0"],
    { env: { ...process.env, BAMBOO_PANEL_TOKEN: key }, windowsHide: true, stdio: ["ignore", "pipe", "inherit"] },
  );
  ended = once(p, "exit");
  const url = await new Promise((ok, no) => {
    readline
      .createInterface({ input: p.stdout })
      .on("line", (l) => l.startsWith("Bamboo panel http://127.0.0.1:") && ok(l.split(" ").pop()));
    ended.then(() => no(Error("panel exited before startup")), no);
  });
  api = async (method, args) => {
    let a = await fetch(url + "api", {
      method: "POST",
      body: JSON.stringify({ method, args }),
      headers: { authorization: "Bearer " + key, "content-type": "application/json" },
    });
    if (!a.ok) throw Error(method + " " + a.status);
    return a.json();
  };
  b = await chromium.launch({
    channel: process.env.CHROMIUM_CHANNEL || (process.platform === "win32" ? "msedge" : undefined),
    headless: true,
  });
  const page = await b.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1.5 });
  page.setDefaultTimeout(12500);
  await page.goto(url);
  await page.locator("#token").fill(key);
  await page.getByRole("button", { name: "连接服务器" }).click();
  await page.getByRole("button", { name: "启动服务器" }).waitFor();
  const frames = [],
    marks = {},
    wait = (ms) => new Promise((r) => setTimeout(r, ms));
  let start = performance.now();
  let end = false;
  const take = (async () => {
    while (!end) {
      let t = performance.now() - start;
      const buf = await page.screenshot({ type: "jpeg", quality: 93 });
      let id = frames.length;
      fs.writeFileSync(path.join(docs, id + ".jpg"), buf);
      frames.push(t);
      if (performance.now() - start - t < 55) await wait(55 - (performance.now() - start - t));
    }
  })();
  let mark = (name) => {
    marks[name] = performance.now() - start;
    console.log(name, marks[name]);
  };
  const cmd = (command) => api("send_command", { command });
  const until = async (fn) => {
    for (let i = 0; i < 120; i++) {
      const tick = (await api("recent_metrics")).at(-1)?.tick;
      if (tick && fn(tick)) return;
      await wait(100);
    }
    throw Error("timed out");
  };
  try {
    await wait(900);
    mark("click");
    await page.getByRole("button", { name: "启动服务器" }).click();
    await page.getByRole("button", { name: "停止服务器" }).waitFor();
    mark("live");
    await until((t) => t?.window && t.targetTps === 20);
    mark("twenty");
    await wait(850);
    await cmd("tick rate 10");
    await until((t) => t?.window && t.targetTps === 10);
    mark("ten");
    await page.getByRole("button", { name: /主控刻率与耗时/ }).click();
    await page.getByText("实际 TPS", { exact: true }).waitFor();
    mark("modal");
    await wait(1700);
    await cmd("tick rate 20");
    mark("request20");
    await until((t) => t?.window && t.targetTps === 20);
    mark("normal");
    await wait(2500);
    mark("endModal");
    const metrics = await api("recent_metrics");
    const plugins = (await api("list_plugins")).plugins.map(({ id, state, version }) => ({ id, state, version }));
    assert(plugins.length === 3 && plugins.every((p) => p.state === "enabled"));
    await page.keyboard.press("Escape");
    await wait(1800);
    mark("overview");
    end = true;
    await take;
    fs.writeFileSync(
      path.join(docs, "data.json"),
      JSON.stringify({ frames, marks, metrics, plugins, platform: process.platform }, null, 2),
    );
    console.log("frames", frames.length, plugins);
  } finally {
    end = true;
    await take;
    await api("stop_server");
  }
})()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(async () => {
    if (b) await b.close();
    if (p && p.exitCode == null) p.kill();
    if (ended) await ended;
  });
