import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { crc32, deflateSync } from "node:zlib";
import atlas from "./terrain.generated.json" with { type: "json" };
import { pixels } from "./texture-data.mjs";
import { blocks, plants } from "../../site/blocks.js";

const size = 16;

const tiles = new Map(Object.keys(atlas).map(name => [name, pixels(name, atlas).data]));
tiles.set("stone", pixels("stone").data);

// Bake the biome tint and transparent plants once, at native resolution.
const grass = [0.78, 1.08, 0.49];
const fern = [0.51, 0.92, 0.29];
function layers(name) {
  if (name === "grass_block_side") return [name, null, "grass_block_side_overlay", grass];
  if (name === "grass_block_top") return [name, grass];
  if (plants.includes(name)) {
    return ["grass_block_top", grass, name, name === "short_grass" ? fern : null];
  }
  return [name];
}

function render(names) {
  const width = size * names.length;
  const rgb = Buffer.alloc((1 + width * 3) * size);
  names.forEach((name, x) => {
    const [base, tint, sprite, color] = layers(name);
    const tile = tiles.get(base);
    const layer = tiles.get(sprite);
    for (let j = 0; j < size; ++j) {
      let dest = j * (1 + width * 3) + 1 + x * size * 3;
      for (let i = j * size * 4; i < (j + 1) * size * 4; i += 4) {
        const over = layer && layer[i + 3] === 255;
        for (let c = 0; c < 3; ++c) {
          const value = (over ? layer : tile)[i + c] * ((over ? color : tint)?.[c] ?? 1);
          rgb[dest++] = Math.min(255, Math.round(value));
        }
      }
    }
  });
  return png(width, size, rgb);
}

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
  writeFileSync(join(dir, "terrain.png"), render(blocks));
  for (const name of ["birch_planks", "deepslate", "grass_block_top"]) {
    writeFileSync(join(dir, name + ".png"), render([name]));
  }
}
