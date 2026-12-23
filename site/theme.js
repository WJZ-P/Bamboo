// Set the palette before loading CSS. The home page and generated pages share this preference.
(() => {
  const root = document.documentElement;
  const base = new URL(".", document.currentScript.src);
  const key = "bamboo-theme";
  const meta = document.querySelector('meta[name="theme-color"]');
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const images = new Map();
  let switching = false;
  let animation;
  let requested;
  let button;

  function preload(src) {
    const url = new URL(src, base).href;
    if (!images.has(url)) {
      const image = new Image();
      image.src = url;
      images.set(url, image.decode().catch(() => images.delete(url)));
    }
    return images.get(url);
  }

  // Fetch the other palette's art only when someone reaches for the switch.
  // Charts further down stay lazy: the browser fetches those on scroll.
  function prepare(theme) {
    const files = theme === "dark" ? ["tiles/deepslate.png"] : ["tiles/birch_planks.png", "tiles/grass_block_top.png"];
    if (document.getElementById("hero-bg")) {
      const size = matchMedia("(max-width: 720px)").matches ? "tall" : "wide";
      files.push(`img/${theme === "dark" ? "night" : "hero"}-${size}.webp`, `img/${theme === "dark" ? "stars" : "sky"}.webp`);
      for (const chart of document.querySelectorAll('img[src^="gen/"][src$=".svg"]')) {
        const { top, bottom } = chart.getBoundingClientRect();
        const src = chart.currentSrc; // phones show the narrow version
        if (chart.offsetWidth && bottom > 0 && top < innerHeight && /-(dark|light)\.svg$/.test(src)) files.push(themed(src, theme));
      }
    }
    return Promise.all(files.map(preload));
  }

  const themed = (src, theme) => src.replace(/-(dark|light)\.svg$/, "-" + theme + ".svg");

  // One stepped outline on the viewport snapshot. A column can lag behind
  // its neighbours, but once a block is revealed it never changes back.
  function erosion() {
    const size = parseInt(getComputedStyle(root).getPropertyValue("--block"), 10) || 48;
    const columns = Math.ceil(innerWidth / size);
    const rows = Math.ceil(innerHeight / size);
    const heights = Array(columns).fill(0);
    const frames = [];
    for (let step = 0; step <= rows * 2 + 5; step++) {
      const points = ["0 0", "100% 0"];
      for (let x = columns - 1; x >= 0; x--) {
        const lead = Math.floor((step - Math.random() * 5) / 2);
        heights[x] = Math.max(heights[x], Math.min(rows, lead));
        const y = heights[x] * size + "px";
        points.push(`${(x + 1) * size}px ${y}`, `${x * size}px ${y}`);
      }
      frames.push({ clipPath: `polygon(${points.join(",")})`, easing: "step-end" });
    }
    return frames;
  }

  function apply(value) {
    const dark = value === "dark";
    const theme = dark ? "dark" : "light";
    root.dataset.theme = theme;
    meta.content = dark ? "#0a0b10" : "#edf2e8";
    if (!button) return;
    button.setAttribute("aria-pressed", String(dark));
    for (const chart of document.querySelectorAll('img[src^="gen/"], source[srcset^="gen/"]')) {
      const name = chart.localName === "source" ? "srcset" : "src";
      const src = chart.getAttribute(name);
      const next = themed(src, theme);
      if (src !== next) chart.setAttribute(name, next);
    }
  }

  function restore() {
    let saved = null;
    try { saved = localStorage.getItem(key); } catch {}
    // First visit: follow the system until the reader picks a palette here.
    apply(saved ?? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"));
    requested = root.dataset.theme;
  }

  function update() {
    apply(requested);
    try { localStorage.setItem(key, requested); } catch {}
  }

  async function toggle() {
    requested = requested === "dark" ? "light" : "dark";
    // A second click finishes the existing snapshot rather than nesting
    // transitions. Commit the latest request once that snapshot is gone.
    if (switching) return animation?.finish();
    if (reduced.matches || !document.startViewTransition) return update();
    switching = true;
    // Slow connections switch anyway rather than leaving the button dead.
    await Promise.race([prepare(requested), new Promise(resolve => setTimeout(resolve, 500))]);
    const transition = document.startViewTransition(update);
    try {
      await transition.ready;
      animation = root.animate(erosion(), {
        duration: 640,
        pseudoElement: "::view-transition-new(root)",
      });
    } catch {
      // A background tab or a viewport change can skip the snapshots.
      transition.skipTransition();
    }
    await transition.finished;
    animation = null;
    switching = false;
    if (root.dataset.theme !== requested) update();
  }

  restore();
  document.addEventListener("DOMContentLoaded", () => {
    button = document.getElementById("sky");
    apply(root.dataset.theme);
    const reach = () => prepare(root.dataset.theme === "dark" ? "light" : "dark");
    for (const type of ["pointerenter", "pointerdown", "focus"]) button.addEventListener(type, reach);
    button.addEventListener("click", toggle);
  });
  const finish = () => animation?.finish();
  addEventListener("resize", finish);
  addEventListener("scroll", finish, { passive: true });
  reduced.addEventListener("change", finish);
  addEventListener("pageshow", event => { if (event.persisted) restore(); });
})();
