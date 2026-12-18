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

const outline = $("#outline");
if (outline) {
  const narrow = matchMedia("(max-width: 860px)");
  const resize = () => { outline.open = !narrow.matches; };
  resize();
  narrow.addEventListener("change", resize);
  outline.addEventListener("click", e => {
    if (narrow.matches && e.target.closest("a")) outline.open = false;
  });
  const active = () => {
    const current = [...outline.querySelectorAll("a")].find(a => a.hash === location.hash);
    outline.querySelector("[aria-current]")?.removeAttribute("aria-current");
    if (current) {
      current.setAttribute("aria-current", "location");
      if (outline.open) current.parentElement.scrollTop = current.offsetTop - 80;
    }
  };
  active();
  addEventListener("hashchange", active);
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

const input = $("#find-event");
if (input) {
  const runtime = $("#runtime");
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
        || (runtime.value && data.runtime !== runtime.value)
        || (cancel.value && data.cancel !== cancel.value)
        || !(id ? data.id === id[1] : names[i].includes(query) || data.key.toLowerCase().includes(query));
      if (!row.hidden) count++;
    });
    $("#event-count").textContent = count + " / " + rows.length;
    $("#empty").hidden = count > 0;
  }

  function reset() {
    input.value = runtime.value = cancel.value = "";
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
  runtime.addEventListener("change", filter);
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
