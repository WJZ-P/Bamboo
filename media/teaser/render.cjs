const fs = require("fs"),
  path = require("path"),
  { spawn } = require("child_process"),
  { once } = require("events"),
  { chromium } = require("playwright");
const root = process.cwd(),
  dir = path.resolve(process.env.TEASER_OUT || "target/teaser"),
  td = path.join(root, "tools/pages"),
  r = (f) => fs.readFileSync(path.join(dir, f)),
  read = (f) => fs.readFileSync(path.join(root, f));
const esbuild = require(path.join(td, "node_modules/esbuild"));
const scene = read("tools/pages/scene.js") + "\nwindow.engine={T,crowd,batch,redstone,texture,block,machine};";
const bound = esbuild.buildSync({
  stdin: { contents: scene, resolveDir: td },
  format: "iife",
  platform: "browser",
  bundle: true,
  minify: true,
  write: false,
}).outputFiles[0].text;
const data = JSON.parse(r("pixels.json"));
const scenarios = JSON.parse(read("docs/bench/results.json")).scenarios;
const p = JSON.parse(r("capture/data.json"));
const players = ["bamboo", "paper", "folia"];
const ordered = (cases, file) =>
  players.map((name) => {
    const mode = file === "stress" ? "default" : name === "bamboo" ? "cache" : "ac";
    const match = cases.find((c) => c.server === name && c.mode === mode);
    if (!match) throw Error("Missing benchmark: " + [file, name, mode].join("/"));
    return match;
  });
const series = (filename, count, metric) =>
  ordered(
    JSON.parse(read("docs/bench/" + filename + ".json")).find((row) => row.count === count).cases,
    filename,
  ).map((entry) => {
    if (entry.runs.length !== 3) throw Error("Expected three rounds");
    return entry.runs.map((k) => k[metric]).sort((a, b) => a - b)[1];
  });
const metrics = {
  flight: players.map(
    (id) => scenarios.find((s) => s.id === "explore-20").metrics.find((m) => m.id === "tps").median[id],
  ),
  crowd: series("stress", 5000, "tps"),
  rss: series("stress", 5000, "rss_mib_peak"),
  array: series("array-limits", 2304, "tps"),
  clockTps: series("clock-pressure", 8000, "tps"),
  clock: series("clock-pressure", 8000, "cpu_cores"),
};
console.log(metrics);
fs.writeFileSync(path.join(dir, "medians.json"), JSON.stringify(metrics, null, 2));
const preview = process.argv[2] === "stills",
  start = parseInt(process.argv[3]) || 0,
  end = parseInt(process.argv[4]) || 1440;
(async () => {
  const b = await chromium.launch({
    channel: process.env.CHROMIUM_CHANNEL || (process.platform === "win32" ? "msedge" : undefined),
    headless: true,
    args: [
      "--enable-webgl",
      "--ignore-gpu-blocklist",
      "--enable-unsafe-swiftshader",
      "--disable-background-timer-throttling",
      "--disable-renderer-backgrounding",
    ],
  });
  try {
    const page = await b.newPage({ viewport: { width: 1920, height: 1080 } });
    page.on("pageerror", (e) => console.error(e));
    page.on("console", (e) => {
      if (e.type() === "error") console.log(e.text());
    });
    const files = {
      "/engine.js": bound,
      "/film.js": fs.readFileSync(path.join(__dirname, "film.js")),
      "/pixel.woff2": read("apps/desktop/src/assets/fonts/fusion-pixel-12px-proportional-zh_hans.otf.woff2"),
      "/word.svg": read("assets/readme/wordmark.svg"),
      "/logo.svg": read("assets/readme/logo.svg"),
    };
    await page.route("**/*", (route) => {
      let url = new URL(route.request().url()).pathname;
      if (url === "/")
        return route.fulfill({
          contentType: "text/html",
          body: '<!doctype html><meta charset="utf-8"><style>@font-face{font-family:pix;src:url("/pixel.woff2")}body{margin:0;}</style><canvas id="v" width="1920" height="1080"></canvas><script src="/engine.js"></script><script src="/film.js"></script>',
        });
      if (/^\/capture\/\d+\.jpg$/.test(url))
        return route.fulfill({ body: r(url.slice(1)), contentType: "image/jpeg" });
      if (url in files)
        return route.fulfill({
          body: files[url],
          contentType: url.endsWith("js")
            ? "application/javascript"
            : url.endsWith("svg")
              ? "image/svg+xml"
              : "font/woff2",
        });
      return route.abort();
    });
    await page.goto("http://bamboo.test/");
    await page.evaluate((w) => window.init(w), {
      data,
      metrics,
      frames: p.frames,
      marks: p.marks,
      platform: p.platform,
    });
    const take = async (t) =>
      Buffer.from(
        await page.evaluate(async (t) => {
          await window.shot(t);
          return document.getElementById("v").toDataURL("image/jpeg", 0.972).split(",")[1];
        }, t),
        "base64",
      );
    if (preview) {
      for (let t of process.argv.slice(3).length
        ? process.argv.slice(3).map(Number)
        : [0.9, 2.8, 6, 8.7, 12, 15, 17, 20.6, 22.7, 25.5, 28, 31.3, 34.7, 37, 39.9, 44, 47])
        fs.writeFileSync(path.join(dir, "shot" + t + ".jpg"), await take(t));
    } else {
      const out = path.join(dir, "video" + start + ".mp4"),
        proc = spawn(
          "ffmpeg",
          [
            "-hide_banner",
            "-v",
            "error",
            "-y",
            "-f",
            "image2pipe",
            "-framerate",
            "30",
            "-vcodec",
            "mjpeg",
            "-i",
            "pipe:0",
            "-vf",
            "scale=in_range=full:out_range=limited:out_color_matrix=bt709,format=yuv420p",
            "-c:v",
            "libx264",
            "-threads",
            "6",
            "-crf",
            "16",
            "-preset",
            "fast",
            "-g",
            "60",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-an",
            out,
          ],
          { stdio: ["pipe", "ignore", "inherit"], windowsHide: true },
        );
      const done = once(proc, "close");
      try {
        for (let i = start; i < end; i++) {
          if (!proc.stdin.write(await take(i / 30))) await once(proc.stdin, "drain");
          if (i % 60 === 0) console.log("frame", i, new Date().toISOString());
        }
      } finally {
        proc.stdin.end();
      }
      if ((await done)[0]) throw Error("encoding failed");
    }
  } finally {
    await b.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
