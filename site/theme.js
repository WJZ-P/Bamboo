// Set the palette before loading CSS. The home page and generated pages share this preference.
(() => {
  const root = document.documentElement;
  const key = "bamboo-theme";
  const meta = document.querySelector('meta[name="theme-color"]');
  let button;

  function apply(value) {
    const dark = value === "dark";
    const theme = dark ? "dark" : "light";
    root.dataset.theme = theme;
    meta.content = dark ? "#0a0b10" : "#edf2e8";
    if (!button) return;
    button.setAttribute("aria-pressed", String(dark));
    for (const chart of document.querySelectorAll('img[src^="gen/"][src$=".svg"]')) {
      const src = chart.getAttribute("src");
      const next = src.replace(/-(dark|light)\.svg$/, "-" + theme + ".svg");
      if (src !== next) chart.src = next;
    }
  }

  function restore() {
    try { apply(localStorage.getItem(key)); } catch { apply("light"); }
  }

  restore();
  document.addEventListener("DOMContentLoaded", () => {
    button = document.getElementById("sky");
    apply(root.dataset.theme);
    button.addEventListener("click", () => {
      apply(root.dataset.theme === "dark" ? "light" : "dark");
      try { localStorage.setItem(key, root.dataset.theme); } catch {}
    });
  });
  addEventListener("pageshow", event => { if (event.persisted) restore(); });
})();
