// Node 24: node --test apps/desktop/scripts/test-world-map.mjs
import assert from "node:assert/strict";
import test from "node:test";

import { around, fit, gather, levelFor, MAX_SCALE, MIN_SCALE, outline, regionsBox, zoomAbout } from "../src/components/world/view.ts";

test("zooming keeps the block under the pointer where it is, and stops at both ends", () => {
  const view = { x: 100, z: -40, scale: 0.5 };
  const under = (at, dx, dz) => [at.x + dx / at.scale, at.z + dz / at.scale];
  const next = zoomAbout(view, 2, 120, -75);
  const [x, z] = under(view, 120, -75);
  const [x2, z2] = under(next, 120, -75);
  assert.ok(Math.abs(x - x2) < 1e-9 && Math.abs(z - z2) < 1e-9);
  assert.equal(zoomAbout(view, 999).scale, MAX_SCALE);
  assert.equal(zoomAbout(view, 0).scale, MIN_SCALE);
  assert.deepEqual(zoomAbout(view, 2), { x: 100, z: -40, scale: 2 });
});

test("the tile level never asks for more pixels than the screen shows", () => {
  assert.deepEqual([4, 1, 0.9, 0.25, 0.2].map(levelFor), [0, 0, 1, 1, 2]);
});

test("everything asked for fits in the frame", () => {
  const box = regionsBox([[0, 0, 1], [-2, 1, 1]]);
  assert.deepEqual(box, { left: -1024, top: 0, right: 512, bottom: 1024 });
  const view = fit(box, 600, 300);
  assert.ok((box.right - box.left) * view.scale <= 600 && (box.bottom - box.top) * view.scale <= 300);
  assert.equal(regionsBox([]), null);
  assert.equal(around([], 10), null);
  assert.deepEqual(around([{ x: 5, z: 5 }], 10), { left: -5, top: -5, right: 15, bottom: 15 });
});

test("pins never overlap and nobody is lost, however many there are", () => {
  let seed = 7;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const people = Array.from({ length: 1000 }, (_, id) => ({ id, x: random() * 4000, z: random() * 4000 }));
  for (const scale of [0.03, 0.15, 1]) {
    const groups = gather(people, scale);
    assert.equal(new Set(groups.flatMap(({ items }) => items.map(({ id }) => id))).size, 1000);
    const wide = (count) => (count === 1 ? 40 : count === 2 ? 68 : 120);
    groups.forEach((a, i) => groups.slice(i + 1).forEach((b) => {
      const apart = Math.abs(a.x - b.x) * scale >= (wide(a.items.length) + wide(b.items.length)) / 2 || Math.abs(a.z - b.z) * scale >= 32;
      assert.ok(apart, `scale ${scale}`);
    }));
  }
  assert.equal(gather([{ x: 0, z: 0 }, { x: 100, z: 0 }], 1).length, 2);
});

test("an island's outline joins the outer sides of its chunks", () => {
  // 四乘四全满：四条边各一条线。 / A full four by four has four sides.
  const full = outline([{ x: 0, z: 0, chunks: 0xffff }]);
  assert.deepEqual([...full].sort(), [[0, 0, 64, false], [0, 64, 64, false], [0, 0, 64, true], [64, 0, 64, true]].sort());
  // 挨着的两格之间没有线。
  assert.equal(outline([{ x: 0, z: 0, chunks: 0xffff }, { x: 64, z: 0, chunks: 0xffff }]).length, 4);
  // 中间空一块也描出来。
  assert.equal(outline([{ x: 0, z: 0, chunks: 0xffff & ~(1 << 5) }]).length, 8);
});
