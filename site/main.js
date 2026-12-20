// 语言、导航、性能数据和控制台预览。lab.js 与此处共用测量记录。
// 没有脚本时页面照样能读：中文正文、静态的 SVG 图。
"use strict";

const SERVERS = [
  { id: "bamboo", name: "Bamboo", color: "var(--green-face)", text: "var(--green)" },
  { id: "paper", name: "Paper", color: "var(--paper-face)", text: "var(--paper)" },
  { id: "folia", name: "Folia", color: "var(--folia-face)", text: "var(--folia)" },
];

const I18N = {
  "zh-CN": {
    title: "Bamboo · 用 Rust 从零写的 Minecraft Java 26.3 服务端",
    description:
      "Bamboo 是用 Rust 从零写的 Minecraft Java 26.3 服务端：按岛多线程，和官方代码逐位对拍，支持原生和 WASM 插件，提供桌面和 Web 控制台。",
    higher: "越高越好",
    lower: "越低越好",
    notMeasured: "未测",
    coresPE: "{n} 核（{p}P+{e}E）",
    setup: "线程数对齐，Java 堆初始 1 GB、上限 10 GB、不预触，每个场景 3 轮取中位数",
    appendix: "附录：开箱线程数",
    memoryNote: "三家都量进程常驻内存（RSS）。留意 Java 的堆设置：从 1 GB 起步，最多 10 GB，不预触。G1 回收了对象，内存仍可能留在进程里。换个堆上限，数字也可能变，这次没测。",
    heapNote: "再看一眼回收之后：这是 Paper 和 Folia 在 GC 后还在使用的 Java 堆，不是整个进程的内存。",
    noHeap: "没有 Java 堆",
    against: "对 {name}",
    median: "中位数",
    runs: "{n} 轮：{list}",
    noRuns: "没有逐轮数字",
    readoutHint: "横条表示中位数，细线标出三轮读数。点一下横条，或按 Tab 选中，就能看到具体数字。",
    cores: "{n} 核",
    memory: "{n} GiB 内存",
    measured: "测于 {date}",
    method: "测试方法和每轮数据：",
    benchmark: "同机实测",
    data: "数据",
    source: "出处",
    shotAlt: "桌面控制台截图。{caption}",
    copied: "已复制",
    copyFailed: "复制失败",
    colon: "：",
    semicolon: "；",
    stat: {
      tests: (n) => String(n),
      oracle_subcommands: (n) => String(n),
      rust_lines: (n) => (n >= 10000 ? `${Math.round(n / 10000)} 万` : String(n)),
      crates: (n) => String(n),
    },
  },
  en: {
    title: "Bamboo · A Minecraft Java 26.3 server written from scratch in Rust",
    description:
      "Bamboo is a Minecraft Java 26.3 server written from scratch in Rust: island-parallel ticking, bit-for-bit checks against vanilla code, native and WASM plugins, and desktop and web consoles.",
    higher: "higher is better",
    lower: "lower is better",
    notMeasured: "not measured",
    coresPE: "{n} cores ({p}P+{e}E)",
    setup: "threads matched, Java heap 1 GB initial, 10 GB cap, not pre-touched, median of 3 runs per scenario",
    appendix: "Appendix: default thread counts",
    memoryNote: "All three bars show resident memory (RSS). The Java heap started at 1 GB with a 10 GB cap and no pre-touch. G1 can hold on to memory after collecting objects. A different cap might change the results; we didn’t test that here.",
    heapNote: "This is the Java heap still in use after garbage collection on Paper and Folia, not total process memory.",
    noHeap: "no Java heap",
    against: "vs {name}",
    median: "median",
    runs: "{n} runs: {list}",
    noRuns: "no per-run numbers",
    readoutHint: "The bar shows the median. Thin lines mark individual runs. Click a bar or press Tab to see the numbers.",
    cores: "{n} cores",
    memory: "{n} GiB",
    measured: "measured {date}",
    method: "Test setup and individual runs:",
    benchmark: "Benchmarks",
    data: "Data",
    source: "Source",
    shotAlt: "Desktop console screenshot. {caption}",
    copied: "Copied",
    copyFailed: "Copy failed",
    colon: ": ",
    semicolon: "; ",
    stat: {
      tests: (n) => n.toLocaleString("en"),
      oracle_subcommands: (n) => String(n),
      rust_lines: (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(2)}M` : n.toLocaleString("en")),
      crates: (n) => String(n),
    },
  },
};

const root = document.documentElement;
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const lang = () => (root.lang === "en" ? "en" : "zh-CN");
const short = () => (lang() === "en" ? "en" : "zh");
const text = (key, values = {}) =>
  String(I18N[lang()][key]).replace(/\{(\w+)\}/g, (_, name) => (name in values ? values[name] : `{${name}}`));
const $ = (selector, scope = document) => scope.querySelector(selector);
const $$ = (selector, scope = document) => [...scope.querySelectorAll(selector)];

function el(tag, attrs = {}, children = []) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key === "text") node.textContent = value;
    else if (key === "style") node.style.cssText = value;
    else node.setAttribute(key, value === true ? "" : value);
  }
  for (const child of [].concat(children)) {
    if (child !== null && child !== undefined) node.append(child);
  }
  return node;
}

async function loadJson(path) {
  try {
    const response = await fetch(path, { cache: "no-cache" });
    return response.ok ? await response.json() : null;
  } catch {
    return null;
  }
}

/** 和 tools/readme-charts/charts.py 的 format_number 一样的取舍。 */
function formatNumber(value) {
  const magnitude = Math.abs(value);
  if (magnitude >= 1000) return Math.round(value).toLocaleString("en");
  if (magnitude >= 100) return value.toFixed(0);
  if (magnitude >= 10) return value.toFixed(1);
  return value.toFixed(2);
}

// ------------------------------------------------------------------ 语言

const renderers = [];

function applyLanguage(next, remember) {
  root.lang = next;
  if (remember) {
    try {
      localStorage.setItem("bamboo-lang", next);
    } catch {}
  }
  document.title = text("title");
  $('meta[name="description"]').setAttribute("content", text("description"));
  for (const node of $$("[data-aria-zh]")) {
    node.setAttribute("aria-label", next === "en" ? node.dataset.ariaEn : node.dataset.ariaZh);
  }
  for (const render of renderers) render();
}

$("#lang-toggle").addEventListener("click", () => applyLanguage(lang() === "en" ? "zh-CN" : "en", true));

// ------------------------------------------------------------------ 导航

const nav = $("#nav");
const menu = $("#nav-links");
const menuToggle = $("#menu-toggle");

function setMenu(open) {
  menu.classList.toggle("open", open);
  menuToggle.setAttribute("aria-expanded", String(open));
}

menuToggle.addEventListener("click", () => setMenu(!menu.classList.contains("open")));
menu.addEventListener("click", (event) => {
  if (event.target.closest("a")) setMenu(false);
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") setMenu(false);
});
document.addEventListener("click", (event) => {
  if (!nav.contains(event.target)) setMenu(false);
});

const sectionLinks = new Map($$("a", menu).map((link) => [link.hash.slice(1), link]));
const sectionObserver = new IntersectionObserver(
  (entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      for (const [id, link] of sectionLinks) {
        if (id === entry.target.id) link.setAttribute("aria-current", "true");
        else link.removeAttribute("aria-current");
      }
    }
  },
  { rootMargin: "-45% 0px -50% 0px" },
);
for (const id of sectionLinks.keys()) {
  const section = document.getElementById(id);
  if (section) sectionObserver.observe(section);
}

// 首屏的风景随滚动慢一点走，导航条离开首屏后加底色。
const heroBg = $("#hero-bg");
let scrollQueued = false;
function onScroll() {
  scrollQueued = false;
  const y = window.scrollY;
  nav.classList.toggle("scrolled", y > 24);
  if (!reducedMotion.matches && y < window.innerHeight * 1.2) {
    heroBg.style.transform = `translate3d(0, ${Math.round(y * 0.3)}px, 0)`;
  }
}
window.addEventListener(
  "scroll",
  () => {
    if (!scrollQueued) {
      scrollQueued = true;
      requestAnimationFrame(onScroll);
    }
  },
  { passive: true },
);
onScroll();

// ------------------------------------------------------------------ 渐显

const revealObserver = new IntersectionObserver(
  (entries) => {
    for (const entry of entries) {
      if (entry.isIntersecting) {
        entry.target.classList.add("in");
        revealObserver.unobserve(entry.target);
      }
    }
  },
  { rootMargin: "0px 0px -8% 0px" },
);
for (const node of $$(".reveal")) revealObserver.observe(node);

// ------------------------------------------------------------------ 仓库统计

const statNodes = $$("[data-stat]");
let statsCounted = false;

function renderStats(progress = 1) {
  const format = I18N[lang()].stat;
  for (const node of statNodes) {
    const value = Number(node.dataset.value);
    const shown = progress >= 1 ? value : Math.round(value * progress);
    node.textContent = format[node.dataset.stat](shown);
  }
}

function countStats() {
  if (statsCounted) return;
  statsCounted = true;
  if (reducedMotion.matches) {
    renderStats();
    return;
  }
  const start = performance.now() + 1100;
  const step = (now) => {
    const t = Math.min(1, Math.max(0, (now - start) / 1000));
    renderStats(1 - (1 - t) ** 3);
    if (t < 1) requestAnimationFrame(step);
  };
  renderStats(0);
  requestAnimationFrame(step);
}

renderers.push(() => renderStats());
loadJson("data/project-stats.json").then((stats) => {
  if (stats) {
    for (const node of statNodes) {
      const value = stats[node.dataset.stat];
      if (Number.isFinite(value)) node.dataset.value = String(value);
    }
  }
  countStats();
});

// ------------------------------------------------------------------ Bamboo 自己的优化

const internalChart = $("#internal-chart");
let internalData = null;
const SPEEDUP_MAX = 48;
const SPEEDUP_TICKS = [1, 2, 4, 8, 16, 32];
const logShare = (value) => Math.min(1, Math.max(0, Math.log(value) / Math.log(SPEEDUP_MAX)));

function renderInternal() {
  if (!internalData) return;
  const s = short();
  const open = new Set($$('.row-head[aria-expanded="true"]', internalChart).map((b) => b.dataset.id));
  const axis = el("div", { class: "axis", "aria-hidden": "true" }, [
    el(
      "div",
      { class: "axis-scale" },
      SPEEDUP_TICKS.map((tick) => el("span", { style: `left:${logShare(tick) * 100}%`, text: `${tick}×` })),
    ),
  ]);
  const rows = el(
    "ol",
    { class: "rows" },
    internalData.items.map((item) => {
      const detailId = `speedup-${item.id}`;
      const expanded = open.has(item.id);
      const track = el(
        "span",
        { class: "track", "aria-hidden": "true" },
        [
          ...SPEEDUP_TICKS.slice(1).map((tick) => el("i", { style: `left:${logShare(tick) * 100}%` })),
          el("span", { class: "fill", style: `--w:${logShare(item.speedup).toFixed(4)}` }),
        ],
      );
      const head = el(
        "button",
        {
          class: "row-head",
          type: "button",
          "aria-expanded": String(expanded),
          "aria-controls": detailId,
          "data-id": item.id,
        },
        [
          el("span", { class: "row-title", text: item[`title_${s}`] }),
          el("span", { class: "row-values", text: `${item.before} → ${item.after}` }),
          track,
          el("span", { class: "row-ratio", text: item.speedup_text }),
        ],
      );
      const detail = el("div", { class: "row-detail", id: detailId, hidden: !expanded }, [
        el("p", { text: item[`detail_${s}`] }),
        el("p", {}, [
          `${text("source")}${text("colon")}`,
          el("a", { href: item.source.replace(/\.md(?=#|$)/, ".html"), text: item.source.split("#")[0].replace(/^docs\//, "").replace(/\.md$/, "") }),
        ]),
      ]);
      head.addEventListener("click", () => {
        const now = head.getAttribute("aria-expanded") !== "true";
        head.setAttribute("aria-expanded", String(now));
        detail.hidden = !now;
      });
      return el("li", { class: "row" }, [head, detail]);
    }),
  );
  internalChart.replaceChildren(axis, rows);
}

// 插件监听实体事件的开销：同一份 JSON 里的 plugin 一节，画成横条。
const pluginChart = $("#plugin-chart");
const BAR_COLORS = { baseline: "#6f6f6f", before: "#b3271d", after: "#3f8f27" };

function renderPlugin() {
  const plugin = internalData && internalData.plugin;
  if (!plugin || !Array.isArray(plugin.bars)) return;
  const s = short();
  const maximum = Math.max(...plugin.bars.map((bar) => bar.value));
  const rows = plugin.bars.map((bar) =>
    el("div", { class: "bar-row", style: `--c:${BAR_COLORS[bar.kind] || BAR_COLORS.baseline}` }, [
      el("span", { class: "bar-label", text: bar[`label_${s}`] }),
      el("span", { class: "track", "aria-hidden": "true" }, [
        el("span", { class: "fill", style: `--w:${(bar.value / maximum).toFixed(4)}` }),
      ]),
      el("span", { class: "bar-value", text: `${bar.value.toFixed(2)} ms` }),
    ]),
  );
  const detail = el("p", { class: "vs-readout", "aria-live": "polite" });
  rows.forEach((row, i) => {
    row.tabIndex = 0;
    row.setAttribute("role", "button");
    const pick = () => {
      const selected = plugin.bars[i];
      const diff = selected.value - plugin.bars[0].value;
      const delta = Math.abs(diff).toFixed(2);
      const comparison = s === "zh"
        ? `比不装插件${diff > 0 ? "多" : "少"}用 ${delta} 毫秒`
        : `${delta} ms ${diff > 0 ? "more" : "less"} than without a plugin`;
      detail.textContent = selected[`label_${s}`] + " · " + selected.value.toFixed(2) + " ms" +
        (diff ? " · " + comparison : "");
      rows.forEach(r => r.setAttribute("aria-pressed",String(row === r)));
    };
    row.addEventListener("click",pick);
    row.addEventListener("keydown", e => {
      if (e.key === " " || e.key === "Enter") { e.preventDefault(); pick(); }
    });
  });
  rows.at(-1)?.click();
  pluginChart.classList.add("rendered");
  pluginChart.replaceChildren(
    el("h4", { text: plugin[`title_${s}`] }),
    el("p", { class: "panel-note", text: `${plugin[`metric_${s}`]} · ${plugin[`detail_${s}`]}` }),
    ...rows, detail,
  );
}

renderers.push(renderInternal, renderPlugin);
loadJson("data/bamboo-internal.json").then((data) => {
  if (data && Array.isArray(data.items) && data.items.length) {
    internalData = data;
    renderInternal();
    renderPlugin();
  }
});

// ------------------------------------------------------------------ 和 Paper、Folia 的同机对比

const vsBody = $("#vs-body");
const vsPending = $("#vs-pending");
let vsData = null;
let vsScenario = 0;

const metricValue = (metric, server) => {
  const value = (metric.median || {})[server];
  return typeof value === "number" && Number.isFinite(value) ? value : null;
};
const metricRuns = (metric, server) =>
  ((metric.runs || {})[server] || []).filter((value) => typeof value === "number" && Number.isFinite(value));

/** Bamboo 比对方好几倍，大于 1 是 Bamboo 好。 */
function advantage(metric, server) {
  const ours = metricValue(metric, "bamboo");
  const theirs = metricValue(metric, server);
  if (ours === null || theirs === null || ours <= 0 || theirs <= 0) return null;
  return (metric.better || "higher") === "higher" ? ours / theirs : theirs / ours;
}

function renderVs() {
  if (!vsData) return;
  const s = short();
  const scenarios = vsData.scenarios;
  const scenario = scenarios[Math.min(vsScenario, scenarios.length - 1)];
  const machine = vsData.machine || {};
  const machineParts = ["cpu", "os"].filter((key) => machine[key]).map((key) => machine[key]);
  if (machine.cores && machine.performance_cores && machine.efficiency_cores)
    machineParts.push(text("coresPE", { n: machine.cores, p: machine.performance_cores, e: machine.efficiency_cores }));
  else if (machine.cores) machineParts.push(text("cores", { n: machine.cores }));
  if (machine.memory_gib) machineParts.push(text("memory", { n: machine.memory_gib }));
  // The startup suite, zombie runs and redstone sweeps use separate builds.
  // Only show the base suite's version and timestamp on its own tabs.
  const source = scenario.source || "results.json";
  const versions = SERVERS.map(server => {
    const version = server.id === "bamboo" && scenario.source ? "" : vsData.servers?.[server.id]?.version;
    return version ? `${server.name} ${version}` : server.name;
  });
  const meta = el("p", { class: "vs-meta" }, [
    [machineParts.join(" · "), text("setup"), versions.join(" · "), !scenario.source && vsData.generated ? text("measured", { date: vsData.generated }) : ""]
      .filter(Boolean)
      .join(" | "),
  ]);

  const tabs =
    scenarios.length > 1
      ? el(
          "div",
          { class: "vs-tabs", role: "tablist" },
          scenarios.map((item, index) => {
            const button = el("button", {
              class: "btn btn-small",
              type: "button",
              role: "tab",
              "aria-selected": String(item === scenario),
              text: item[`title_${s}`] || item.id,
            });
            button.addEventListener("click", () => {
              vsScenario = index;
              renderVs();
            });
            return button;
          }),
        )
      : el("p", { class: "metric-head" }, [el("span", { text: scenario[`title_${s}`] || scenario.id })]);

  const readout = el("p", { class: "vs-readout", "aria-live": "polite", text: text("readoutHint") });
  const metrics = (scenario.metrics || []).map((metric) => {
    const unit = s === "zh" && metric.unit === "% of one core" ? "% 单核" : metric.unit || "";
    const memory = ["memory", "memory_at_join", "idle_memory"].includes(metric.id);
    const heap = ["heap_after_gc", "idle_heap_after_gc"].includes(metric.id);
    const values = SERVERS.flatMap((server) => [metricValue(metric, server.id), ...metricRuns(metric, server.id)]);
    // Keep the same full-speed reference across redstone and entity loads.
    const maximum = Math.max(metric.id === "tps" ? 20 : 0, ...values.filter(value => value !== null)) || 1;
    const showNumber = metric.id === "tps" ? value => value.toFixed(2) : formatNumber;
    const series = SERVERS.map((server) => {
      const value = metricValue(metric, server.id);
      const runs = metricRuns(metric, server.id);
      const none = heap && server.id === "bamboo" ? text("noHeap") : text("notMeasured");
      const shown = value === null ? none : `${showNumber(value)} ${unit}`.trim();
      const summary = [
        server.name,
        text("colon"),
        value === null ? none : `${text("median")} ${shown}`,
        text("semicolon"),
        runs.length ? text("runs", { n: runs.length, list: runs.map(showNumber).join(" / ") }) : text("noRuns"),
      ].join("");
      const track = el(
        "span",
        { class: "track", "aria-hidden": "true" },
        value === null
          ? [el("span", { class: "missing" })]
          : [
              el("span", { class: "fill", style: `--w:${(value / maximum).toFixed(4)}` }),
              ...runs.map((run) => el("span", { class: "run", style: `left:calc(${(run / maximum) * 100}% - 1px)` })),
            ],
      );
      const row = el(
        "div",
        {
          class: "series",
          tabindex: "0",
          role: "button",
          "aria-label": summary,
          style: `--c:${server.color};--c-text:${server.text}`,
        },
        [el("span", { class: "series-name", text: server.name }), track, el("span", { class: "series-value", text: shown })],
      );
      const show = () => {
        for(const other of $$(".series.selected",vsBody))other.classList.remove("selected");
        row.classList.add("selected");
        readout.textContent = `${metric[`title_${s}`] || metric.id} · ${summary}`;
      };
      row.addEventListener("mouseenter", show);
      row.addEventListener("focus", show);
      row.addEventListener("click", () => {
        show();
        const existing=$(".trial",row);
        if(existing)existing.remove();
        else row.append(el("span",{class:"trial",text:summary}));
      });
      row.addEventListener("keydown", event => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          row.click();
        }
      });
      return row;
    });
    const chips = el(
      "div",
      { class: "chips" },
      SERVERS.slice(1).map((server) => {
        const ratio = advantage(metric, server.id);
        const label = text("against", { name: server.name });
        if (ratio === null) return el("span", { class: "chip none", text: `${label} ${text("notMeasured")}` });
        return el("span", { class: `chip ${ratio >= 1 ? "good" : "bad"}`, text: `${label} ${ratio.toFixed(2)}×` });
      }),
    );
    return el("div", { class: "metric" }, [
      el("div", { class: "metric-head" }, [
        el("h4", { text: metric[`title_${s}`] || metric.id }),
        el("span", { text: `${unit ? `${unit} · ` : ""}${metric.better === "lower" ? text("lower") : text("higher")}` }),
      ]),
      ...(memory || heap ? [el("p", { class: "vs-note", text: text(memory ? "memoryNote" : "heapNote") })] : []),
      ...series,
      // GC 后的堆只有 Java 两家，不出倍数
      ...(heap ? [] : [chips]),
    ]);
  });

  const notes = scenario[`notes_${s}`] ? el("p", { class: "vs-meta", text: scenario[`notes_${s}`] }) : null;
  const foot = el("p", { class: "panel-foot" }, [
    `${text("method")} `,
    el("a", { href: "docs/benchmarks.html", text: text("benchmark") }),
    " · ",
    `${text("data")}: `,
    el("a", { href: `data/${source}`, text: source }),
  ]);
  vsBody.replaceChildren(meta, tabs, ...(notes ? [notes] : []), ...metrics, readout, foot);
}

// Keep the source records intact. The landing page and full report serve
// different purposes, and the report is linked above and below the chart.
function comparisonHighlights(data, stress, arrays, clocks) {
  const selected = {
    "startup-idle": ["join_secs", "idle_cpu", "idle_memory"],
    "explore-20": ["tps"],
    "spread-200": ["memory"],
  };
  const scenarios = data.scenarios.map(({ id, title_zh, title_en, metrics }) => ({
    id, title_zh, title_en, metrics: metrics.filter(m => selected[id]?.includes(m.id)),
  }));
  function tpsMetrics(groups, label) {
    return groups.map(group => {
      const median = {};
      const runs = {};
      for (const item of group.cases) {
        if (!["default", "cache", "ac"].includes(item.mode)) continue;
        median[item.server] = item.median_tps;
        runs[item.server] = item.runs.map(run => run.tps);
      }
      const n = group.count.toLocaleString("en");
      return { id: "tps", title_zh: n + label, title_en: n, unit: "TPS", better: "higher", median, runs };
    });
  }
  scenarios.push({
    id: "crowd", source: "stress.json", title_zh: "单区块僵尸", title_en: "Zombies in one chunk",
    metrics: tpsMetrics((stress || []).filter(g => g.kind === "crowd"), " 只僵尸"),
  }, {
    id: "arrays", source: "array-limits.json", title_zh: "15×15 红石阵列", title_en: "15×15 redstone arrays",
    notes_zh: "先看 2,304 台，再看 3,072 台。每轮都跑 60 秒，Bamboo 开缓存，Paper 和 Folia 用 Alternate Current。",
    notes_en: "Compare 2,304 arrays with 3,072. Each run lasted 60 seconds. Bamboo used caching; Paper and Folia used Alternate Current.",
    metrics: tpsMetrics((arrays || []).filter(g => g.count % 512 === 0 || g.count === 2304), " 台阵列"),
  });
  const group = clocks?.find(g => g.count === 8000);
  if (group) {
    const runs = {}, median = {};
    for (const item of group.cases) {
      const cpu = item.runs.map(run => run.cpu_cores);
      runs[item.server] = cpu;
      median[item.server] = [...cpu].sort((a, b) => a - b)[1];
    }
    scenarios.push({
      id: "clocks", source: "clock-pressure.json", title_zh: "8,000 台时钟", title_en: "8,000 wire clocks",
      notes_zh: "8,000 台时钟一起跑，三家都接近 20 TPS。这次看 CPU：占满一个逻辑核心算 1 核。Bamboo 开缓存，Paper 和 Folia 用 Alternate Current。",
      notes_en: "With 8,000 clocks ticking, all three servers ran close to 20 TPS. Compare CPU use instead: one core means one fully occupied logical core. Bamboo used caching; Paper and Folia used Alternate Current.",
      metrics: [{id: "cores", title_zh: "服务端平均 CPU 占用（核）", title_en: "Mean server CPU use (cores)", better: "lower", runs, median}],
    });
  }
  for (const scenario of scenarios) {
    scenario.metrics = scenario.metrics.filter(metric =>
      SERVERS.slice(1).every(server => advantage(metric, server.id) > 1 &&
        formatNumber(metricValue(metric, "bamboo")) !== formatNumber(metricValue(metric, server.id))));
  }
  return scenarios.filter(item => item.metrics.length);
}

renderers.push(renderVs);
const measurements = Promise.all(["results", "stress", "array-limits", "clock-pressure"].map(name => loadJson(`data/${name}.json`)));
measurements
  .then(([data, stress, arrays, clocks]) => {
    if (!Array.isArray(data?.scenarios)) return;
    const scenarios = comparisonHighlights(data, stress, arrays, clocks);
    if (!scenarios.length) return;
    vsData = { ...data, scenarios };
    vsPending.hidden = true;
    vsBody.hidden = false;
    renderVs();
  });

// ------------------------------------------------------------------ 控制台截图

const tabs = $$('[role="tab"][data-shot]');
const shot = $("#shot");
const shotImage = $("#shot-img");

function shotCaption(name) {
  const item = $(`[data-caption="${name}"] [lang="${lang()}"]`);
  return item ? item.textContent : "";
}

function selectShot(tab, focus) {
  const name = tab.dataset.shot;
  for (const other of tabs) {
    const selected = other === tab;
    other.setAttribute("aria-selected", String(selected));
    other.tabIndex = selected ? 0 : -1;
  }
  for (const caption of $$("[data-caption]")) caption.hidden = caption.dataset.caption !== name;
  shot.setAttribute("aria-labelledby", tab.id);
  const source = `gen/${name}.webp`;
  if (!shotImage.src.endsWith(source)) {
    shotImage.classList.add("loading");
    shotImage.src = source;
  }
  shotImage.alt = text("shotAlt", { caption: shotCaption(name) });
  if (focus) tab.focus();
}

shotImage.addEventListener("load", () => shotImage.classList.remove("loading"));
for (const tab of tabs) {
  tab.addEventListener("click", () => selectShot(tab, false));
  tab.addEventListener("keydown", (event) => {
    const index = tabs.indexOf(tab);
    const moves = { ArrowRight: 1, ArrowLeft: -1, Home: -index, End: tabs.length - 1 - index };
    if (event.key in moves) {
      event.preventDefault();
      selectShot(tabs[(index + moves[event.key] + tabs.length) % tabs.length], true);
    }
  });
}
renderers.push(() => selectShot(tabs.find((tab) => tab.getAttribute("aria-selected") === "true") || tabs[0], false));

// 截图区快到视口时把另外三张也取回来，切页不用等。
new IntersectionObserver(
  (entries, observer) => {
    if (entries.some((entry) => entry.isIntersecting)) {
      for (const tab of tabs) new Image().src = `gen/${tab.dataset.shot}.webp`;
      observer.disconnect();
    }
  },
  { rootMargin: "400px 0px" },
).observe(shot);

// ------------------------------------------------------------------ 复制命令

for (const button of $$("[data-copy]")) {
  const original = button.innerHTML;
  let timer = 0;
  button.addEventListener("click", async () => {
    const source = document.getElementById(button.dataset.copy);
    let ok = true;
    try {
      await navigator.clipboard.writeText(source.innerText.trim() + "\n");
    } catch {
      ok = false;
    }
    button.classList.toggle("done", ok);
    button.textContent = text(ok ? "copied" : "copyFailed");
    clearTimeout(timer);
    timer = setTimeout(() => {
      button.classList.remove("done");
      button.innerHTML = original;
    }, 1600);
  });
}

applyLanguage(lang(), false);
