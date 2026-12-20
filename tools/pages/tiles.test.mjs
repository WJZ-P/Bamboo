import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { pixels } from "./texture-data.mjs";
import { writeTiles } from "./tiles.mjs";
import { inflateSync } from "node:zlib";
import terrain from "./terrain.generated.json" with { type: "json" };

const dir = mkdtempSync(join(tmpdir(), "bamboo-tiles-"));
after(() => rmSync(dir, { recursive: true }));
writeTiles(dir);

test("quarry switches from surface ore to matching deepslate strata on whole blocks", () => {
  function tile(file, x, y) {
    const png = readFileSync(join(dir, file + ".png"));
    const width = png.readUInt32BE(16);
    assert.equal(width, 24 * 16);
    assert.equal(png.readUInt32BE(20), 16 * 16);
    const rgb = inflateSync(png.subarray(41, 41 + png.readUInt32BE(33)));
    return Buffer.concat(Array.from({ length: 16 }, (_, row) => {
      const i = (16 * y + row) * (width * 3 + 1) + x * 48 + 1;
      return rgb.subarray(i, i + 48);
    }));
  }
  const source = name => Buffer.from(pixels(name, terrain).data.filter((_, i) => i % 4 !== 3));
  assert.deepEqual(tile("quarry", 1, 1), source("copper_ore"));
  assert.deepEqual(tile("depths", 1, 11), source("deepslate_diamond_ore"));
  assert.deepEqual(tile("quarry", 1, 11), tile("depths", 1, 11));
  assert.notDeepEqual(tile("meadow", 1, 1), tile("quarry", 1, 1));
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
