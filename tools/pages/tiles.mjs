// Hand drawn inventory items and repeatable tiles. No resource pack required.
import { writeFileSync, mkdirSync } from "node:fs";
const sprites = {
  crowd: [
    "................",
    "..kkkkkkkkkkkk..",
    ".kqqqqqllqqqllk.",
    ".kqlnnnllllnlgk.",
    ".kqnlglnglnnggk.",
    ".knnnnllnnnngdk.",
    ".kllkkkkllkkkgk.",
    ".klkwyykgkwyykk.",
    ".knnggllllgggdk.",
    ".kngggddddggddk.",
    ".kllgkkkkkkgdgk.",
    ".kggkwwrrwwkgdk.",
    "..kgddggggdddk..",
    "...kkkkkkkkkk...",
    "..kbbbaaaabbbk..",
    "..kkkkkkkkkkkk..",
  ],
  arrays: [
    "................",
    "........kkk.....",
    ".......kwwrk....",
    ".....kkwyrrsk...",
    ".....kwyrsssk...",
    "...kkkrrsrrkk...",
    "..kwrskrskkwrk..",
    "..kyrrkkkwrrsk..",
    ".krsrrsyrrsskk..",
    "kyrkrwrrskrwrsk.",
    "krrsrrsrrsrrssk.",
    ".kksskrsskksssk.",
    "...kkkssskkkkk..",
    "......kkk.......",
    "................",
    "................",
  ],
  clocks: [
    "................",
    "......kkkk......",
    "....kkwwttkk....",
    "..kkwtttttttkk..",
    ".kwttteeettteek.",
    ".kttteeeeeeeffk.",
    ".kwwwwwwwwwtefk.",
    ".kteggggggteefk.",
    ".keekkeeekkeefk.",
    ".ketkreetrkeefk.",
    ".keteffffeteefk.",
    ".keeeffffeeeefk.",
    ".keeeeeeeeeefkk.",
    ".kffffffffffkk..",
    "..kkkkkkkkkk....",
    "................",
  ],
};
const colors = {
  k: "#10141c",
  q: "#c7ee78",
  n: "#96ce5e",
  l: "#69aa48",
  g: "#407438",
  d: "#275034",
  b: "#40b4ad",
  a: "#147079",
  y: "#ffa53d",
  r: "#ed3b28",
  s: "#981829",
  w: "#fff5cb",
  t: "#c1c4c9",
  e: "#757785",
  f: "#464452",
};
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
      .map((k) => '<path fill="' + palette[k] + '" d="' + paths[k] + '"/>')
      .join("");
    writeFileSync(
      dir + "/" + name + ".svg",
      '<svg xmlns="http://www.w3.org/2000/svg" shape-rendering="crispEdges" width="64" height="64" viewBox="0 0 16 16">' +
        body +
        "</svg>",
    );
  }
  for (const [name, sprite] of Object.entries(sprites)) save(name, sprite, colors);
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
