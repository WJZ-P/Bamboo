import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { pixels } from "./texture-data.mjs";
import { writeTiles } from "./tiles.mjs";
import { inflateSync } from "node:zlib";
import { blocks, world } from "../../site/blocks.js";
import terrain from "./terrain.generated.json" with { type: "json" };

const dir = mkdtempSync(join(tmpdir(), "bamboo-tiles-"));
after(() => rmSync(dir, { recursive: true }));
writeTiles(dir);

test("the terrain strip matches the browser's block order and native pixels", () => {
  const png = readFileSync(join(dir, "terrain.png"));
  const width = png.readUInt32BE(16);
  assert.equal(width, blocks.length * 16);
  assert.equal(png.readUInt32BE(20), 16);
  const rgb = inflateSync(png.subarray(41, 41 + png.readUInt32BE(33)));
  function tile(name) {
    const x = blocks.indexOf(name);
    return Buffer.concat(Array.from({ length: 16 }, (_, row) => {
      const i = row * (width * 3 + 1) + x * 48 + 1;
      return rgb.subarray(i, i + 48);
    }));
  }
  for (const name of ["copper_ore", "deepslate_diamond_ore", "bedrock"]) {
    assert.deepEqual(tile(name), Buffer.from(pixels(name, terrain).data.filter((_, i) => i % 4 !== 3)));
  }
  assert.notDeepEqual(tile("poppy"), tile("grass_block_top"));
});

test("world coordinates survive redraws without repeating the former 24 by 16 map", () => {
  const sample = (seed, dx, dy, mode) => {
    const map = world(seed);
    return Array.from({ length: 384 }, (_, i) => map[mode](dx + i % 24, dy + Math.floor(i / 24)));
  };
  for (const mode of ["meadow", "rock"]) {
    const region = sample(41, 0, 32, mode);
    assert.deepEqual(sample(41, 0, 32, mode), region);
    assert.notDeepEqual(sample(42, 0, 32, mode), region);
    assert.notDeepEqual(sample(41, 24, 32, mode), region);
    assert.notDeepEqual(sample(41, 0, 48, mode), region);
  }
});

test("terraces step continuously and ore types follow the rock layer", () => {
  const { meadow, rock } = world(872);
  let previous;
  for (let x = -1; x < 100; x++) {
    const surface = Array.from({ length: 16 }, (_, y) => meadow(x, y));
    const ledge = surface.indexOf("grass_block_side");
    assert.ok(ledge >= 7 && ledge <= 11);
    if (previous !== undefined) assert.ok(Math.abs(ledge - previous) <= 1);
    previous = ledge;
    for (let y = 0; y < 64; y++) {
      const stone = rock(x, y);
      assert.ok(blocks.includes(stone) && blocks.includes(meadow(x, y)));
      if (y < 7) assert.ok(!stone.startsWith("deepslate"));
      if (y >= 11) assert.ok(stone.startsWith("deepslate") || stone === "tuff");
    }
  }
});

// Each SVG path is a group of same-color pixels. Missing cells should be transparent.
for (const [icon, texture, offset, size] of [
  ["crowd", "zombie", 8, 8],
  ["arrays", "redstone", 0, 16],
  ["clocks", "observer_front", 0, 16],
]) {
  test(`${icon}.svg matches the ${texture} texture`, () => {
    const { width, data } = pixels(texture);
    const svg = readFileSync(join(dir, icon + ".svg"), "utf8");
    assert.ok(svg.includes(`viewBox="0 0 ${size} ${size}"`));
    const cells = new Uint8Array(size * size * 4);
    for (const [, hex, path] of svg.matchAll(/<path fill="#([\da-f]+)" d="([^"]+)"/g)) {
      const rgba = Buffer.from(hex.length === 6 ? hex + "ff" : hex, "hex");
      for (const [, x, y] of path.matchAll(/M(\d+) (\d+)h1v1h-1z/g)) {
        assert.ok(+x < size && +y < size);
        cells.set(rgba, (y * size + Number(x)) * 4);
      }
    }
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        const i = (y * size + x) * 4;
        const j = ((y + offset) * width + x + offset) * 4;
        const expected = data[j + 3] ? data.subarray(j, j + 4) : new Uint8Array(4);
        assert.deepEqual(cells.subarray(i, i + 4), expected, `pixel (${x}, ${y})`);
      }
    }
  });
}
