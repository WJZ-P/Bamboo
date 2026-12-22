"use strict";

const $ = selector => document.querySelector(selector);
const root = document.documentElement;
function localize() {
  for (const el of document.querySelectorAll("[data-zh]")) {
    const label = root.lang === "en" ? el.dataset.en : el.dataset.zh;
    if (el.tagName === "OPTION") el.textContent = label;
    else el.setAttribute("aria-label", label);
    if (el.tagName === "INPUT") el.placeholder = label;
  }
}
$("#lang-toggle").addEventListener("click", () => {
  root.lang = root.lang === "en" ? "zh-CN" : "en";
  try { localStorage.setItem("bamboo-lang", root.lang); } catch {}
  localize();
});
localize();

const copyAI = $("#copy-ai");
if (copyAI) {
  const url = $(".ai-notice a").href;
  const label = copyAI.innerHTML;
  let timer;
  copyAI.addEventListener("click", async () => {
    const en = root.lang === "en";
    const prompt = en
      ? `Help me write a Bamboo plugin. Read ${url} first. Confirm the server version and native or WASM target. Check the listed SDK signatures, events and callback restrictions before writing code. Include build and test steps. My requirements: `
      : `请帮我写一个 Bamboo 插件。先读 ${url} ，确认服务端版本和插件类型（原生或 WASM），按需查阅其中的接口签名、事件字段和回调限制，再给出实现、构建和测试步骤。我的需求是：`;
    try {
      await navigator.clipboard.writeText(prompt);
      copyAI.textContent = en ? "Copied" : "已复制";
      clearTimeout(timer);
      timer = setTimeout(() => { copyAI.innerHTML = label; }, 1800);
    } catch {
      window.prompt(en ? "Copy this prompt" : "请手动复制提示词", prompt);
    }
  });
}

const outline = $("#outline");
if (outline) {
  const narrow = matchMedia("(max-width: 860px)");
  const resize = () => { outline.open = !narrow.matches; };
  resize();
  narrow.addEventListener("change", resize);
  outline.addEventListener("click", e => {
    if (narrow.matches && e.target.closest("a")) outline.open = false;
  });
  // 目录跟着正文走：最后一个越过导航条的标题就是正在读的一节。
  const nav = outline.querySelector("nav");
  const links = new Map([...nav.querySelectorAll("a")].map(a => [decodeURIComponent(a.hash.slice(1)), a]));
  const heads = [...document.querySelectorAll(".prose :is(h2, h3, h4)[id]")].filter(h => links.has(h.id));
  const now = $("#outline-now");
  let current;
  function follow() {
    if (!heads.length || !heads[0].getClientRects().length) return;
    const line = parseFloat(getComputedStyle(root).scrollPaddingTop) + 12;
    let low = 0, high = heads.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (heads[middle].getBoundingClientRect().top <= line) low = middle + 1;
      else high = middle;
    }
    const link = low ? links.get(heads[low - 1].id) : nav.querySelector("a");
    if (link === current) return;
    current?.removeAttribute("aria-current");
    current = link;
    link.setAttribute("aria-current", "location");
    if (now) now.textContent = low ? link.textContent : "";
    if (outline.open && (link.offsetTop < nav.scrollTop || link.offsetTop > nav.scrollTop + nav.clientHeight - 60)) {
      nav.scrollTop = link.offsetTop - nav.clientHeight / 3;
    }
  }
  let queued = false;
  addEventListener("scroll", () => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => { queued = false; follow(); });
  }, { passive: true });
  follow();
  addEventListener("hashchange", follow);
}

const docs = $("#doc-search");
if (docs) {
  const find = () => {
    const query = docs.value.trim().toLowerCase();
    $(".prose").hidden = Boolean(query);
    const rows = document.querySelectorAll(".directory li");
    for (const row of rows) row.hidden = !row.textContent.toLowerCase().includes(query);
    $("#empty").hidden = Boolean($(".directory li:not([hidden])"));
  };
  docs.addEventListener("input", find);
  outline.addEventListener("click", e => {
    if (e.target.closest("a")) {
      docs.value = "";
      find();
    }
  });
  find();
}

// Both SDKs cover the whole catalog. The selector changes the displayed code,
// leaving results, category counts and deep links intact.
function configureExamples(select) {
  const mode = new URLSearchParams(location.search).get("sdk");
  if (mode === "native" || mode === "wasm") select.value = mode;
  function apply() {
    root.dataset.examples = select.value;
  }
  select.addEventListener("change", () => {
    apply();
    const url = new URL(location.href);
    if (select.value) url.searchParams.set("sdk", select.value);
    else url.searchParams.delete("sdk");
    history.replaceState(null, "", url);
  });
  apply();
}

const input = $("#find-event");
if (input) {
  configureExamples($("#runtime"));
  const cancel = $("#cancel");
  const categories = document.querySelectorAll("[data-filter]");
  const rows = [...document.querySelectorAll(".event")];
  const normalize = s => s.toLowerCase().replace(/[\s_-]/g, "");
  const names = rows.map(row => normalize(row.id + " " + row.querySelector(".event-name").textContent));
  let group = "all";

  function filter() {
    const query = normalize(input.value.trim());
    const id = /^#?(\d+)$/.exec(query);
    let count = 0;
    for (const button of categories) button.setAttribute("aria-pressed", String(button.dataset.filter === group));
    rows.forEach((row, i) => {
      const data = row.dataset;
      row.hidden = (group !== "all" && data.group !== group)
        || (cancel.value && data.cancel !== cancel.value)
        || !(id ? data.id === id[1] : names[i].includes(query) || data.key.toLowerCase().includes(query));
      if (!row.hidden) count++;
    });
    $("#event-count").textContent = count + " / " + rows.length;
    $("#empty").hidden = count > 0;
  }

  function reset() {
    input.value = cancel.value = "";
    group = "all";
    filter();
  }

  function reveal() {
    const target = document.getElementById(location.hash.slice(1));
    if (!target?.matches(".event")) return;
    if (target.hidden) reset();
    target.open = true;
    target.scrollIntoView({ behavior: "instant" });
  }

  for (const button of categories) {
    button.addEventListener("click", () => {
      group = button.dataset.filter;
      filter();
      if ($(".events").getBoundingClientRect().top < 64) $(".events").scrollIntoView();
    });
  }
  input.addEventListener("input", filter);
  cancel.addEventListener("change", filter);
  $("#reset").addEventListener("click", () => {
    reset();
    for (const row of rows) row.open = false;
    history.replaceState(null, "", location.pathname + location.search);
    input.focus();
  });
  filter();
  addEventListener("hashchange", reveal);
  reveal();
}

// 代码块保留原始换行，单击复制时不带按钮文字。
for (const block of document.querySelectorAll("pre > code")) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "copy-code";
  button.innerHTML = '<span lang="zh-CN">复制</span><span lang="en">Copy</span>';
  block.parentElement.prepend(button);
  button.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(block.textContent);
      button.dataset.result = root.lang === "en" ? "Copied" : "已复制";
    } catch {
      button.dataset.result = root.lang === "en" ? "Copy failed" : "复制失败";
    }
    setTimeout(() => delete button.dataset.result, 1600);
  });
}

// The Markdown reference is readable without scripts. Filtering is local,
// and fragment links still reveal an entry hidden by a previous search.
const apiQuery = $("#api-query");
if (apiQuery) {
  configureExamples($("#api-runtime"));
  const norm = value => value.toLowerCase().replace(/[\s_.:#-]/g, "");
  const entries = [...document.querySelectorAll(".api-entry")].map(row => ({
    row,
    text: norm(row.textContent),
    name: norm(row.id),
  }));
  const groups = [...document.querySelectorAll(".api-group")];
  const help = [...document.querySelectorAll(".api-help, .api-explain")];
  function update() {
    const value = norm(apiQuery.value);
    const filtered = Boolean(value);
    let found = 0;
    for (const entry of entries) {
      const { row, text } = entry;
      row.hidden = !text.includes(value);
      if (!row.hidden) found++;
    }
    for (const group of groups) group.hidden = !group.querySelector(".api-entry:not([hidden])");
    for (const item of help) item.hidden = filtered;
    $("#api-total").textContent = found + " / " + entries.length;
    $("#api-empty").hidden = found > 0;
  }
  function clearSearch() {
    apiQuery.value = "";
    update();
  }
  function jump() {
    const target = document.getElementById(location.hash.slice(1));
    if (!target?.matches(".api-entry")) return;
    if (target.hidden) clearSearch();
    target.open = true;
    target.scrollIntoView({ block: "start", behavior: "instant" });
  }
  apiQuery.addEventListener("input", update);
  apiQuery.addEventListener("keydown", e => {
    if (e.key === "Escape") clearSearch();
    if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      const visible = entries.filter(e => !e.row.hidden);
      const hit = visible.find(e => e.name === norm(apiQuery.value)) || visible[0];
      if (hit) {
        location.hash = hit.row.id;
        jump();
        hit.row.querySelector("summary").focus({ preventScroll: true });
      }
    }
  });
  $("#api-clear").addEventListener("click", () => {
    clearSearch();
    for (const { row } of entries) row.open = false;
    history.replaceState(null, "", location.pathname + location.search);
    apiQuery.focus();
  });
  outline.addEventListener("click", e => { if (e.target.closest("a")) clearSearch(); });
  addEventListener("hashchange", jump);
  update();
  jump();
}
