// Inventory icons share the scene's textures. Background tiles are generated separately.
import { writeFileSync, mkdirSync } from "node:fs";
import { pixels } from "./texture-data.mjs";

function sprite(texture, left = 0, top = 0, size = 16) {
  const { width, data } = pixels(texture);
  const bytes = Buffer.from(data.buffer, data.byteOffset, data.byteLength);
  return Array.from({ length: size }, (_, y) =>
    Array.from({ length: size }, (_, x) => {
      const i = ((top + y) * width + left + x) * 4;
      const alpha = bytes[i + 3];
      return alpha ? "#" + bytes.toString("hex", i, i + (alpha === 255 ? 3 : 4)) : ".";
    }),
  );
}

export function writeTiles(dir) {
  mkdirSync(dir, { recursive: true });
  function save(name, rows, palette) {
    const paths = {};
    rows.forEach((row, y) =>
      [...row].forEach((key, x) => {
        if (key !== ".") paths[key] = (paths[key] || "") + "M" + x + " " + y + "h1v1h-1z";
      }),
    );
    const body = Object.keys(paths)
      .map((k) => '<path fill="' + (palette?.[k] ?? k) + '" d="' + paths[k] + '"/>')
      .join("");
    writeFileSync(
      dir + "/" + name + ".svg",
      `<svg xmlns="http://www.w3.org/2000/svg" shape-rendering="crispEdges" width="64" height="64" viewBox="0 0 ${rows[0].length} ${rows.length}">` +
        body +
        "</svg>",
    );
  }
  save("crowd", sprite("zombie", 8, 8, 8));
  save("arrays", sprite("redstone"));
  save("clocks", sprite("observer_front"));
  // A fixed seed keeps the textures identical between page builds.
  let seed = 141;
  const random = () => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 4294967296;
  const grid = (fn) => Array.from({ length: 16 }, (_, y) => Array.from({ length: 16 }, (_, x) => fn(x, y)));
  save(
    "stone",
    grid((x, y) => Math.floor(random() * 4)),
    ["#646664", "#70716e", "#696c69", "#626563"],
  );
  save(
    "slate",
    grid((x, y) => (y % 4 === 0 ? (random() < 0.82 ? 0 : 1) : Math.floor(random() * 3) + 1)),
    ["#171a20", "#20242a", "#262a2f", "#24262b"],
  );
  const depth = Array.from({ length: 16 }, () => 3 + Math.floor(random() * 4));
  save(
    "grass",
    grid((x, y) =>
      y === 0 ? 0 : y < depth[x] ? Math.floor(random() * 3) + 1 : y === depth[x] ? 4 : Math.floor(random() * 4) + 5,
    ),
    ["#9fce62", "#518633", "#6aa143", "#477731", "#443525", "#664230", "#755038", "#5a392e", "#865f40"],
  );
}
