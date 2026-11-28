// 汇总 D0 真实刻负载基准。读 run-genload.sh 产出的每个 (场景, 轮, 档) 目录：
//   server.log  剖析报告（tick_total / chunks_delivered / ...）、ticks_over_50ms、
//               bench subtick（续派轮数 / 阻塞）、bench rss（峰值工作集）
//   client.json 每秒收到的区块数、心跳往返 p50/p95/p99
//   load.log    机器负载抽样
// 输出一张 Markdown 表（stdout）和一份 JSON（<OUT>/genload-summary.json）。
// 每轮先按报告样本数加权合并，再跨轮取中位数；吞吐比先逐轮配对再取中位。
//
// Summarise the D0 real-tick-load benchmark. See comments above.

const fs = require("fs");
const path = require("path");

const ANSI = /\x1b\[[0-9;]*m/g;
const HEADER = /tick profile: (\d+) ticks/;
const PHASE = /^\s+(\S+)\s+count=(\d+)\s+mean=\s*([\d.]+)\s+p50=\s*([\d.]+)\s+p95=\s*([\d.]+)\s+p99=\s*([\d.]+)\s+max=\s*([\d.]+)/;
const METRIC = /^\s+(\S+)\s+samples=(\d+)\s+mean=\s*([\d.]+)\s+p50=\s*([\d.]+)\s+p95=\s*([\d.]+)\s+p99=\s*([\d.]+)\s+max=\s*([\d.]+)\s+unit=(\S+)/;
const OVER = /ticks_over_50ms\s+total=(\d+)/;
const SUBTICK = /bench subtick rounds=(\d+) blocked_us=(\d+)/;
const RSS = /bench rss peak_mb=([\d.]+)/;
const READY = /bench scenario ready/;

// 一档「稳态」指标名，和 profiler.rs 的 Metric / Phase 名字一致。
const TICK_KEYS = ["tick_total"];
const LATE_KEYS = ["tick_start_lateness", "tick_interval_deviation"];
const COUNT_KEYS = ["chunks_delivered", "compute_in_flight", "compute_backlog", "loaded_chunks", "online_players"];
const LAT_KEYS = ["chunk_latency_us"];
const PHASE_KEYS = ["scheduled_ticks", "entities", "random_ticks", "light_updates", "inbox", "delivery"];

function num(x) { return Number(x) || 0; }

function parseServerLog(text) {
  const lines = text.replace(ANSI, "").split(/\r?\n/);
  let ready = false;
  let report = null;
  const reports = [];
  const subtickRounds = [];
  const subtickBlocked = [];
  let peakMb = 0;
  for (const line of lines) {
    if (READY.test(line)) ready = true;
    const h = HEADER.exec(line);
    if (h) {
      report = { ticks: num(h[1]), metrics: {}, phases: {}, over: null, afterReady: ready };
      reports.push(report);
      continue;
    }
    if (report) {
      const m = METRIC.exec(line);
      if (m) { report.metrics[m[1]] = [num(m[2]), num(m[3]), num(m[4]), num(m[5]), num(m[6]), num(m[7])]; continue; }
      const p = PHASE.exec(line);
      if (p) { report.phases[p[1]] = [num(p[2]), num(p[3]), num(p[4]), num(p[5]), num(p[6]), num(p[7])]; continue; }
      const o = OVER.exec(line);
      if (o) { report.over = num(o[1]); continue; }
    }
    const s = SUBTICK.exec(line);
    if (s) { subtickRounds.push(num(s[1])); subtickBlocked.push(num(s[2])); }
    const r = RSS.exec(line);
    if (r) peakMb = Math.max(peakMb, num(r[1]));
  }
  return { reports, subtickRounds, subtickBlocked, peakMb };
}

function weighted(values, weights) {
  const total = weights.reduce((a, b) => a + b, 0);
  if (total === 0) return 0;
  let sum = 0;
  for (let i = 0; i < values.length; i++) sum += values[i] * weights[i];
  return sum / total;
}

function percentile(sorted, p) {
  if (sorted.length === 0) return 0;
  const rank = Math.ceil(sorted.length * p / 100) - 1;
  return sorted[Math.max(0, Math.min(sorted.length - 1, rank))];
}

// 一份报告窗口合成的一组指标。
function analyseReport(report) {
  const m = report.metrics;
  const ph = report.phases;
  const get = (key, idx) => (m[key] ? m[key][idx] : 0);
  const pget = (key, idx) => (ph[key] ? ph[key][idx] : 0);
  const out = { samples: report.ticks, over: report.over || 0 };
  // tick_total: [samples, mean, p50, p95, p99, max]
  out.tick_p50 = get("tick_total", 2);
  out.tick_p95 = get("tick_total", 3);
  out.tick_p99 = get("tick_total", 4);
  out.tick_max = get("tick_total", 5);
  out.late_p95 = get("tick_start_lateness", 3);
  out.jitter_p95 = get("tick_interval_deviation", 3);
  // 数量指标的 mean 是「每刻多少个」；×20 换成每秒。
  out.chunks_delivered_per_sec = get("chunks_delivered", 1) * 20;
  out.compute_in_flight = get("compute_in_flight", 1);
  out.compute_backlog = get("compute_backlog", 1);
  out.loaded_chunks = get("loaded_chunks", 1);
  out.online_players = get("online_players", 5);
  // 区块延迟是「每个区块多少微秒」，mean/p50/p95。
  out.chunk_latency_p50 = get("chunk_latency_us", 2);
  out.chunk_latency_p95 = get("chunk_latency_us", 3);
  for (const k of PHASE_KEYS) out["phase_" + k] = pget(k, 1);
  return out;
}

// 一个 (场景,轮,档) 运行目录 -> 一组稳态指标。
function analyseRun(dir) {
  const serverPath = path.join(dir, "server.log");
  const clientPath = path.join(dir, "client.json");
  if (!fs.existsSync(serverPath)) return null;
  // 客户端先读：目标人数用来筛掉搭场景 / 放人还没完成的报告。
  // Read the client first: its target bot count filters out setup/ramp reports.
  let targetBots = 0;
  let client = null;
  if (fs.existsSync(clientPath)) client = JSON.parse(fs.readFileSync(clientPath, "utf8"));
  if (client) targetBots = num(client.bots) || num(client.connected) || 20;
  const parsed = parseServerLog(fs.readFileSync(serverPath, "utf8"));
  let reports = parsed.reports.filter(r => r.afterReady && r.ticks > 0).map(analyseReport);
  // 稳态：在线人数达到目标 90% 以上（搭场景那一慢刻、放人 ramp 期间的报告都没有满员）。
  // Steady: online players >= 90% of target (excludes the slow setup tick and ramp reports).
  if (targetBots > 0) {
    const steady = reports.filter(r => r.online_players >= 0.9 * targetBots);
    if (steady.length) reports = steady;
  }
  // 再丢掉第一份（可能跨了玩家刚连上那一刻）；没有剩余就全用。
  if (reports.length > 1) reports = reports.slice(1);
  if (!reports.length) return null;
  const weights = reports.map(r => r.samples);
  const merged = {};
  const keys = Object.keys(reports[0]).filter(k => k !== "samples" && k !== "over" && k !== "tick_max");
  for (const k of keys) merged[k] = weighted(reports.map(r => r[k]), weights);
  // max 是各报告最大值里的最大者，不是加权平均（对齐 summarize-heavy.py 的口径）。
  // max is the largest of the reports' maxima, not a weighted mean.
  merged.tick_max = Math.max(...reports.map(r => r.tick_max));
  merged.samples = weights.reduce((a, b) => a + b, 0);
  merged.over_50ms_pct = 100 * reports.reduce((a, r) => a + r.over, 0) / Math.max(1, merged.samples);
  // 子刻续派：每刻一轮的样本（日志行），算均值与分位。
  const rounds = parsed.subtickRounds.slice().sort((a, b) => a - b);
  const blocked = parsed.subtickBlocked;
  merged.subtick_samples = rounds.length;
  merged.subtick_rounds_mean = rounds.length ? rounds.reduce((a, b) => a + b, 0) / rounds.length : 0;
  merged.subtick_rounds_p50 = percentile(rounds, 50);
  merged.subtick_rounds_p95 = percentile(rounds, 95);
  merged.subtick_blocked_us_per_tick = blocked.length ? blocked.reduce((a, b) => a + b, 0) / blocked.length : 0;
  merged.peak_rss_mb = parsed.peakMb;
  // 客户端：每秒收到的区块数、心跳往返。
  if (client) {
    merged.client_chunks_per_sec = num(client.mean_chunks_in);
    merged.rtt_p50 = num(client.rtt_p50_ms);
    merged.rtt_p95 = num(client.rtt_p95_ms);
    merged.rtt_p99 = num(client.rtt_p99_ms);
    merged.connected = num(client.connected);
    merged.bots = num(client.bots);
  }
  return merged;
}

function median(values) {
  if (!values.length) return 0;
  const s = values.slice().sort((a, b) => a - b);
  const mid = Math.floor(s.length / 2);
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}

const MEDIAN_KEYS = [
  "tick_p50", "tick_p95", "tick_p99", "tick_max", "late_p95", "jitter_p95",
  "chunks_delivered_per_sec", "compute_in_flight", "compute_backlog", "loaded_chunks",
  "online_players", "chunk_latency_p50", "chunk_latency_p95", "over_50ms_pct",
  "subtick_rounds_mean", "subtick_rounds_p95", "subtick_blocked_us_per_tick",
  "peak_rss_mb", "client_chunks_per_sec", "rtt_p50", "rtt_p95", "rtt_p99", "connected",
  ...PHASE_KEYS.map(k => "phase_" + k),
];

function main() {
  const out = process.argv[2];
  if (!out) { console.error("usage: summarize-genload.js <result-dir>"); process.exit(1); }
  // 目录：<OUT>/<scene>/round-N/<mode>/
  const scenes = fs.readdirSync(out).filter(n => fs.statSync(path.join(out, n)).isDirectory() && !n.startsWith("."));
  const runs = [];
  const byKey = {}; // "<scene>|<mode>" -> [per-round metrics]
  const ratioByScene = {}; // scene -> {round -> {tick, subtick}}
  for (const scene of scenes) {
    const sceneDir = path.join(out, scene);
    const rounds = fs.readdirSync(sceneDir).filter(n => /^round-\d+$/.test(n) && fs.statSync(path.join(sceneDir, n)).isDirectory());
    for (const roundDir of rounds) {
      const round = Number(roundDir.replace("round-", ""));
      const rDir = path.join(sceneDir, roundDir);
      const modes = fs.readdirSync(rDir).filter(n => fs.statSync(path.join(rDir, n)).isDirectory());
      for (const mode of modes) {
        const metrics = analyseRun(path.join(rDir, mode));
        if (!metrics) continue;
        metrics.scene = scene;
        metrics.round = round;
        metrics.mode = mode;
        runs.push(metrics);
        (byKey[`${scene}|${mode}`] ||= []).push(metrics);
        (ratioByScene[scene] ||= {});
        (ratioByScene[scene][round] ||= {})[mode] = metrics;
      }
    }
  }
  // 每个 (场景,档)：跨轮取中位数。
  const summary = {};
  for (const key of Object.keys(byKey)) {
    const arr = byKey[key];
    const s = { rounds: arr.length };
    for (const k of MEDIAN_KEYS) s[k] = median(arr.map(r => r[k]));
    summary[key] = s;
  }
  // 吞吐比：逐轮配对 subtick/tick，再取中位。
  const ratios = {};
  for (const scene of Object.keys(ratioByScene)) {
    const rs = [];
    for (const round of Object.keys(ratioByScene[scene])) {
      const pair = ratioByScene[scene][round];
      if (pair.tick && pair.subtick && pair.tick.chunks_delivered_per_sec > 0) {
        rs.push(pair.subtick.chunks_delivered_per_sec / pair.tick.chunks_delivered_per_sec);
      }
      if (pair.tick && pair.subtick && pair.tick.client_chunks_per_sec > 0) {
        // 客户端侧比值也记一份。
      }
    }
    ratios[scene] = { per_round: rs, median: median(rs) };
  }

  const json = { runs, summary, throughput_ratio: ratios, load: readLoad(out) };
  fs.writeFileSync(path.join(out, "genload-summary.json"), JSON.stringify(json, null, 2));

  // Markdown 表。
  const fmt = (v, d = 2) => Number.isFinite(v) ? v.toFixed(d) : "-";
  const line = cells => "| " + cells.join(" | ") + " |";
  const rows = [];
  for (const scene of scenes.slice().sort()) {
    for (const mode of ["tick", "subtick"]) {
      const s = summary[`${scene}|${mode}`];
      if (!s) continue;
      const ratio = mode === "subtick" && ratios[scene] ? fmt(ratios[scene].median, 2) + "x" : "-";
      rows.push(line([
        scene, mode,
        `${fmt(s.tick_p50)}/${fmt(s.tick_p95)}/${fmt(s.tick_p99)}/${fmt(s.tick_max)}`,
        fmt(s.over_50ms_pct, 1) + "%",
        fmt(s.late_p95), fmt(s.jitter_p95),
        fmt(s.chunks_delivered_per_sec, 1), fmt(s.client_chunks_per_sec, 1),
        `${fmt(s.chunk_latency_p50, 0)}/${fmt(s.chunk_latency_p95, 0)}`,
        fmt(s.compute_in_flight, 1), fmt(s.compute_backlog, 1),
        fmt(s.subtick_rounds_mean, 1), fmt(s.subtick_blocked_us_per_tick, 0),
        fmt(s.peak_rss_mb, 0),
        `${fmt(s.rtt_p50, 0)}/${fmt(s.rtt_p95, 0)}/${fmt(s.rtt_p99, 0)}`,
        ratio,
      ]));
    }
  }
  console.log("# D0 真实刻负载基准（3 轮中位数；吞吐比逐轮配对再取中位）\n");
  console.log("单位：tick p50/p95/p99/max、晚到 p95、抖动 p95、心跳 p50/p95/p99 为 ms；区块延迟为 µs；交付/收到为块/s；在途/待办为个数；阻塞 µs/刻；RSS 为 MB。\n");
  console.log(line(["场景", "模式", "tick p50/p95/p99/max", ">50ms%", "晚到p95", "抖动p95", "交付块/s", "收到块/s", "延迟p50/p95", "在途", "待办", "子刻轮", "阻塞µs/刻", "RSS峰值", "心跳p50/p95/p99", "吞吐比"]));
  console.log(line(["---", "---", "---", "---", "---", "---", "---", "---", "---", "---", "---", "---", "---", "---", "---", "---"]));
  for (const r of rows) console.log(r);
  console.log("\n逐轮吞吐比（subtick / tick，服务端交付块/s）：");
  for (const scene of Object.keys(ratios).sort()) {
    const r = ratios[scene];
    console.log(`- ${scene}: ${r.per_round.map(x => x.toFixed(2) + "x").join(" / ")} → 中位 ${r.median.toFixed(2)}x`);
  }
  console.log("\n注：`子刻轮` 与 `阻塞µs/刻` 只有 subtick 档有意义；tick 档为 0。已知限制见 docs/performance-optimizations.md §34。");
}

function readLoad(out) {
  const p = path.join(out, "load.log");
  if (!fs.existsSync(p)) return [];
  return fs.readFileSync(p, "utf8").trim().split(/\r?\n/).filter(Boolean).map(line => {
    const o = { raw: line };
    for (const kv of line.split(/\s+/)) {
      const [k, v] = kv.split("=");
      if (v !== undefined) o[k] = v;
    }
    return o;
  });
}

main();
