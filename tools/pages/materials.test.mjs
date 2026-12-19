import test from "node:test";
import assert from "node:assert/strict";
import * as T from "three";
import { enclosure, humanoid, observer, repeater, texture } from "./materials.js";
import { pixels } from "./texture-data.mjs";

function face(model, index) {
  const corners = [];
  const uv = model.getAttribute("uv");
  for (let i = index * 4; i < index * 4 + 4; ++i) {
    corners.push([uv.getX(i) * 64, uv.getY(i) * 64]);
  }
  return corners;
}

test("character faces sample the 64×64 skin without blurring or replacing the palette", () => {
  for (const name of ["zombie", "player"]) {
    const map = texture(name);
    assert.equal(map, texture(name));
    assert.equal(map.colorSpace, T.SRGBColorSpace);
    assert.equal(map.magFilter, T.NearestFilter);
    assert.equal(map.minFilter, T.NearestFilter);
    assert.equal(map.flipY, false);
    assert.deepEqual(map.image.data, pixels(name).data);
    const body = humanoid(name === "zombie");
    assert.deepEqual(face(body, 4), [[8, 8], [16, 8], [8, 16], [16, 16]]);
    assert.deepEqual(face(body, 10), [[20, 20], [28, 20], [20, 32], [28, 32]]);
    assert.deepEqual(face(body, 34), name === "zombie"
      ? [[48, 20], [44, 20], [48, 32], [44, 32]]
      : [[36, 52], [40, 52], [36, 64], [40, 64]]);
    assert.equal(body.attributes.position.count, (name === "zombie" ? 6 : 12) * 24);
  }
});

test("enclosure uses glass, stone and the player skin with a removable near wall", () => {
  const scene = new T.Scene();
  const near = enclosure(scene);
  assert.equal(near.length, 3);
  assert.ok(near.every(p => p.material.map === texture("glass")));
  const stand = scene.children.find(p => p.material.map === texture("stone"));
  const player = scene.children.find(p => p.material.map === texture("player"));
  assert.deepEqual(stand.position.toArray(), [0.5, 3.5, 0.5]);
  assert.deepEqual(player.position.toArray(), [0.5, 4, 0.5]);
});

test("observers face each other and switch only their output face", () => {
  const scene = new T.Scene();
  const pulse = observer(scene, 0, true);
  observer(scene, 1, false);
  const [left, right] = scene.children;
  for (const [box, facing] of [[left, 1], [right, -1]]) {
    assert.equal(box.material[5].map, texture("observer_front"));
    assert.equal(box.material[2].map, texture("observer_top"));
    assert.equal(Math.round(new T.Vector3(0, 0, -1).applyQuaternion(box.quaternion).x), facing);
  }
  pulse(true);
  assert.equal(left.material[4].map, texture("observer_back_on"));
  assert.equal(right.material[4].map, texture("observer_back"));
  pulse(false);
  assert.equal(left.material[4].map, texture("observer_back"));
});

test("repeater switches both torches and surface; wire keeps its transparent gaps", () => {
  const scene = new T.Scene();
  const pulse = repeater(scene, 0);
  const [base, a, b] = scene.children;
  assert.equal(base.geometry.parameters.height, 2 / 16);
  pulse(true);
  assert.equal(base.material[2].map, texture("repeater_on"));
  assert.equal(a.material.map, texture("redstone_torch"));
  pulse(false);
  assert.equal(b.material.map, texture("redstone_torch_off"));
  const line = texture("wire").image.data;
  const cross = texture("cross").image.data;
  const alpha = bytes => bytes.filter((_, i) => i % 4 === 3 && bytes[i]).length;
  assert.equal(alpha(line), alpha(pixels("redstone_dust_line1").data));
  assert.ok(alpha(cross) > alpha(line) && alpha(cross) < 256);
});
