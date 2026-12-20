// Static, tile-aligned scenery for all Pages routes. The maps are in blocks,
// not CSS pixels. They wrap horizontally, including on ultrawide displays.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { crc32, deflateSync } from "node:zlib";
import atlas from "./terrain.generated.json" with { type: "json" };
import { pixels } from "./texture-data.mjs";

const size = 16;
const columns = 24;
const rows = 16;
const tiles = new Map(Object.keys(atlas).map(name => [name, pixels(name, atlas).data]));
tiles.set("stone", pixels("stone").data);

// A continuous, stepped boundary, including the join at x = 0.
const ledge = [9, 9, 8, 8, 9, 10, 10, 10, 9, 9, 8, 8, 8, 9, 9, 10, 9, 9, 10, 10, 10, 9, 9, 9];
const meadow = {
  dirt_path_top: [[0, 5], [1, 5], [1, 6], [2, 6], [3, 6], [4, 6], [4, 7], [5, 7],
    [18, 3], [19, 3], [20, 4], [21, 4], [22, 4], [22, 5], [23, 5]],
  mossy_cobblestone: [[4, 2], [5, 2], [5, 3], [14, 6], [15, 6], [22, 13], [21, 14], [22, 14]],
  coarse_dirt: [[0, 6], [6, 7], [19, 4], [23, 4], [2, 12], [3, 12], [11, 13]],
  moss_block: [[1, 2], [1, 3], [8, 6], [9, 6], [12, 1], [13, 1], [17, 5], [21, 6], [21, 7],
    [0, 14], [1, 14], [1, 15], [8, 13], [9, 13], [9, 14], [18, 12], [18, 13], [23, 14]],
};
const plants = {
  poppy: [[1, 1], [6, 4], [12, 6], [18, 1], [22, 7], [3, 14], [15, 12]],
  oxeye_daisy: [[2, 4], [11, 1], [17, 7], [21, 2], [22, 2], [1, 12], [13, 15], [20, 13]],
  dandelion: [[0, 3], [4, 5], [15, 3], [20, 6], [6, 12], [22, 15]],
  cornflower: [[3, 1], [9, 4], [23, 3], [2, 15], [21, 12]],
};
const quarry = {
  andesite: [[2, 2], [3, 2], [3, 3], [9, 7], [10, 7], [11, 7], [20, 6], [21, 6], [22, 6]],
  granite: [[4, 6], [4, 7], [5, 7], [14, 2], [14, 3], [15, 3], [23, 2], [0, 2]],
  coal_ore: [[0, 4], [1, 4], [1, 5], [2, 5], [8, 1], [8, 2], [9, 1], [18, 5], [18, 6], [19, 5], [22, 0]],
  copper_ore: [[1, 1], [2, 1], [6, 7], [7, 7], [7, 8], [16, 5], [21, 4], [22, 4], [22, 5]],
  iron_ore: [[2, 7], [3, 7], [6, 3], [6, 4], [13, 5], [14, 5], [21, 1], [20, 1], [20, 2], [23, 7], [0, 7]],
  emerald_ore: [[3, 4], [12, 2], [17, 8], [21, 8]],
};
const depths = {
  tuff: [[1, 6], [1, 7], [2, 7], [11, 3], [10, 3], [10, 4], [22, 13], [23, 13]],
  deepslate_lapis_ore: [[3, 5], [4, 5], [9, 1], [20, 8], [21, 8], [21, 9], [0, 15]],
  deepslate_gold_ore: [[1, 3], [2, 3], [10, 10], [11, 10], [21, 0], [21, 1], [5, 13], [22, 11], [21, 11]],
  deepslate_redstone_ore: [[0, 9], [1, 9], [2, 9], [6, 1], [6, 2], [15, 6], [16, 6], [16, 7],
    [21, 5], [22, 5], [22, 4], [2, 14], [3, 14], [4, 14]],
  deepslate_diamond_ore: [[1, 0], [2, 0], [2, 1], [12, 5], [13, 5], [18, 3], [23, 8],
    [1, 11], [2, 11], [1, 12], [16, 14], [21, 14], [22, 14], [21, 15]],
};

function at(map, x, y) {
  return Object.keys(map).find(key => map[key].some(([a, b]) => a === x && b === y));
}

// Vanilla grass is greyscale before biome tinting. The texture underneath
// grass_block_side_overlay stays untinted (it includes the dirt pixels).
const grass = [0.78, 1.08, 0.49];
const fern = [0.51, 0.92, 0.29];
function surface(x, y) {
  const level = y - ledge[x];
  if (level === 0) return ["grass_block_side", null, "grass_block_side_overlay", grass];
  if (level === 1 && x % 5 < 3) return [x % 2 ? "dirt" : "coarse_dirt"];
  const block = at(meadow, x, y);
  if (block && block !== "moss_block") return [block];
  const plant = at(plants, x, y) ?? ((x * 7 + y * 13 + x * y) % 9 === 1 ? "short_grass" : null);
  return [block ?? "grass_block_top", block ? null : grass, plant, plant === "short_grass" ? fern : null];
}

function rock(x, y) {
  if (y >= ledge[x]) return [at(depths, x, y) ?? "deepslate"];
  if (y === ledge[x] - 1 && x % 3) return ["tuff"];
  return [at(quarry, x, y) ?? "stone"];
}

function render(cols, height, cell) {
  const width = size * cols;
  const rgb = Buffer.alloc((1 + width * 3) * height * size);
  for (let y = 0; y < height; ++y) {
    for (let x = 0; x < cols; ++x) {
      const [base, tint, sprite, color] = cell(x, y);
      const tile = tiles.get(base);
      const layer = tiles.get(sprite);
      for (let j = 0; j < size; ++j) {
        let dest = (y * size + j) * (1 + width * 3) + 1 + x * size * 3;
        for (let i = j * size * 4; i < (j + 1) * size * 4; i += 4) {
          const over = layer && layer[i + 3] === 255;
          for (let c = 0; c < 3; ++c) {
            const value = (over ? layer : tile)[i + c] * ((over ? color : tint)?.[c] ?? 1);
            rgb[dest++] = Math.min(255, Math.round(value));
          }
        }
      }
    }
  }
  return png(width, height * size, rgb);
}

// One unfiltered RGB scanline per row. Only build-time Node APIs, no
// browser canvas, remote textures or per-block DOM elements.
function png(width, height, rgb) {
  function chunk(type, data) {
    const frame = Buffer.alloc(data.length + 12);
    frame.writeUInt32BE(data.length);
    frame.write(type, 4);
    data.copy(frame, 8);
    frame.writeUInt32BE(crc32(frame.subarray(4, -4)), frame.length - 4);
    return frame;
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", header), chunk("IDAT", deflateSync(rgb, { level: 9 })), chunk("IEND", Buffer.alloc(0)),
  ]);
}

export function writeTerrain(dir) {
  const save = (name, data) => writeFileSync(join(dir, name + ".png"), data);
  save("meadow", render(columns, rows, surface));
  save("quarry", render(columns, rows, rock));
  save("depths", render(columns, rows, (x, y) => [at(depths, x, y) ?? "deepslate"]));
  for (const name of ["birch_planks", "deepslate", "bedrock"]) save(name, render(1, 1, () => [name]));
}
