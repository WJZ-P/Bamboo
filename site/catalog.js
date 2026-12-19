"use strict";

(() => {
  const query = document.getElementById("catalog-search");
  const category = document.getElementById("catalog-kind");
  const platform = document.getElementById("catalog-platform");
  const count = document.getElementById("catalog-count");
  const empty = document.getElementById("catalog-empty");
  const cards = [...document.querySelectorAll(".catalog-card")];
  const normalize = s => s.toLowerCase().replace(/[\s_-]/g, "");
  // Index both languages, excluding repeated link labels and installation instructions.
  const entries = cards.map(card => ({
    card,
    terms: normalize([...card.querySelectorAll("h2,.byline,.catalog-id code,.catalog-tags,:scope > p,.catalog-commands")]
      .map(node => node.textContent).join(" ")),
  }));
  const fields = { q: query, kind: category, runtime: platform };
  const language = () => document.documentElement.lang === "en" ? "en" : "zh";

  function includeFilters(url) {
    for (const [key, input] of Object.entries(fields)) {
      if (input.value.trim()) url.searchParams.set(key, input.value.trim());
      else url.searchParams.delete(key);
    }
  }

  function updateAddress() {
    const url = new URL(location.href);
    includeFilters(url);
    if (url.searchParams.has("lang")) url.searchParams.set("lang", language());
    if (document.getElementById(location.hash.slice(1))?.hidden) url.hash = "";
    if (url.href !== location.href) history.replaceState(history.state, "", url);
  }

  function filter(syncAddress = true) {
    const term = normalize(query.value);
    let visible = 0;
    for (const { card, terms } of entries) {
      card.hidden = !terms.includes(term) ||
        (category.value !== "" && category.value !== card.dataset.kind) ||
        (platform.value !== "" && platform.value !== card.dataset.platform);
      if (!card.hidden) visible++;
    }
    empty.hidden = visible > 0;
    count.textContent = `${visible} / ${entries.length}`;
    if (syncAddress) updateAddress();
  }

  function reset() {
    query.value = category.value = platform.value = "";
    filter();
  }

  function restore() {
    const params = new URLSearchParams(location.search);
    // Back/forward within this document skips language.js. Apply an explicit language
    // from the history entry without changing the user's saved site preference.
    const requested = params.get("lang");
    if (requested && /^(zh|en)/i.test(requested)) {
      const next = /^zh/i.test(requested) ? "zh-CN" : "en";
      if (next !== document.documentElement.lang) {
        document.documentElement.lang = next;
        localize(); // Shared labels and select options from reference.js.
      }
    }
    for (const [key, input] of Object.entries(fields)) {
      input.value = params.get(key) ?? "";
      if (input.selectedIndex === -1) input.value = "";
    }
    // An explicit plugin anchor wins over filters that would hide that card.
    const target = document.getElementById(location.hash.slice(1));
    filter(false);
    if (target?.matches(".catalog-card") && target.hidden) {
      reset();
      target.scrollIntoView();
    }
  }

  const feedback = document.getElementById("catalog-feedback");
  let timer;
  async function share(button) {
    // Never forward unrelated query parameters. Plugin permalinks are independent of filters.
    const url = new URL(location.href);
    url.search = "";
    url.hash = button.dataset.share;
    url.searchParams.set("lang", language());
    if (!url.hash) includeFilters(url);

    clearTimeout(timer);
    const en = language() === "en";
    try {
      await navigator.clipboard.writeText(url.href);
      feedback.textContent = en ? "Link copied" : "链接已复制";
      timer = setTimeout(() => feedback.replaceChildren(), 1800);
    } catch {
      const input = document.createElement("input");
      input.readOnly = true;
      input.value = url.href;
      input.setAttribute("aria-label", en ? "Link to copy" : "待复制链接");
      const close = document.createElement("button");
      close.className = "btn btn-small";
      close.type = "button";
      close.textContent = en ? "Close" : "关闭";
      close.onclick = () => {
        feedback.replaceChildren();
        button.focus();
      };
      feedback.replaceChildren(en ? "Copy this link:" : "请手动复制链接：", input, close);
      input.select();
    }
  }

  for (const button of document.querySelectorAll("[data-share]")) {
    button.addEventListener("click", () => share(button));
  }
  query.addEventListener("input", () => filter());
  category.addEventListener("change", () => filter());
  platform.addEventListener("change", () => filter());
  document.getElementById("catalog-reset").addEventListener("click", () => {
    reset();
    query.focus();
  });
  document.getElementById("lang-toggle").addEventListener("click", updateAddress);
  addEventListener("popstate", restore);
  addEventListener("hashchange", restore);
  restore();
})();
