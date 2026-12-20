import { blocks, world } from "./blocks.js";

const newWorld = () => world(Math.floor(Math.random() * 2 ** 32));
const offsets = new Map(blocks.map((name, i) => [name, i * 16]));
const atlas = new Image();
atlas.onload = mount;
atlas.src = new URL("./tiles/terrain.png", import.meta.url);

function mount() {
  let map = newWorld();
  const layer = document.createElement("div");
  layer.className = "terrain";
  layer.setAttribute("aria-hidden", "true");
  const grid = document.createElement("div");
  grid.className = "terrain-grid";
  layer.append(grid);
  document.body.append(layer);

  // Keep just the nearby strips rasterized, even on long API reference pages.
  const strip = 32;
  let columns, rows, block;
  function paint(canvas, first, dark) {
    canvas.width = columns * 16;
    canvas.height = strip * 16;
    const ctx = canvas.getContext("2d");
    for (let j = 0; j < strip; j++) {
      const y = first + j;
      for (let i = 0; i < columns; i++) {
        const x = i - 1;
        const name = !dark ? map.meadow(x, y) : y >= rows - 1 ? "bedrock" : map.rock(x, y);
        const flip = map.flip(x, y);
        ctx.setTransform(flip ? -1 : 1, 0, 0, 1, (flip ? i + 1 : i) * 16, j * 16);
        ctx.drawImage(atlas, offsets.get(name), 0, 16, 16, 0, 0, 16, 16);
      }
    }
  }

  // Prepare both surfaces together. Switching themes is a CSS visibility
  // change, never a redraw of every block during the transition.
  function prepare(band) {
    const first = Number(band.dataset.row);
    paint(band.firstChild, first, false);
    paint(band.lastChild, first, true);
  }

  const visible = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) {
      if (isIntersecting) prepare(target);
      else for (const canvas of target.children) canvas.width = 0;
    }
  }, { rootMargin: "600px 0px" });

  function repaint() {
    for (const band of grid.children) if (band.firstChild.width) prepare(band);
  }

  function layout() {
    const size = parseInt(getComputedStyle(layer).getPropertyValue("--block"), 10);
    const w = Math.ceil(layer.clientWidth / size) + 2;
    const h = Math.floor(layer.clientHeight / size);
    if (size === block && w === columns && h === rows) return;
    [block, columns, rows] = [size, w, h];
    // One spare block around the edges covers the full parallax range.
    const count = Math.ceil((rows + 3) / strip);
    while (grid.childElementCount > count) {
      visible.unobserve(grid.lastChild);
      grid.lastChild.remove();
    }
    for (let i = 0; i < count; i++) {
      let band = grid.children[i];
      if (!band) {
        band = document.createElement("div");
        band.dataset.row = i * strip - 1;
        for (const theme of ["light", "dark"]) {
          const canvas = document.createElement("canvas");
          canvas.dataset.surface = theme;
          canvas.width = 0;
          band.append(canvas);
        }
        grid.append(band);
        visible.observe(band);
      }
      band.style.width = columns * block + "px";
      band.style.height = strip * block + "px";
    }
    repaint();
  }
  new ResizeObserver(layout).observe(layer);

  // Pointer movement only translates the grid. Never reroll or repaint blocks.
  const motion = matchMedia("(prefers-reduced-motion: no-preference)");
  const reset = () => { grid.style.transform = ""; };
  const offset = fraction => Math.round(15 * (1 - 2 * Math.max(0, Math.min(1, fraction))));
  addEventListener("pointermove", event => {
    if (event.pointerType !== "mouse" || !motion.matches) return;
    const dx = offset(event.clientX / innerWidth);
    const dy = offset(event.clientY / innerHeight);
    grid.style.transform = `translate(${dx}px, ${dy}px)`;
  }, { passive: true });
  document.documentElement.addEventListener("pointerleave", reset);
  addEventListener("blur", reset);
  motion.addEventListener("change", reset);
  addEventListener("pageshow", event => {
    if (!event.persisted) return;
    reset();
    map = newWorld();
    repaint();
  });
}
