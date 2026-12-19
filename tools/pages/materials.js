// Client pixels are stored in scanline order. The UV origin is the upper left,
// including for block models, so there is no upload-time flip or smoothing.
import * as T from "three";
import { mergeGeometries } from "three/addons/utils/BufferGeometryUtils.js";
import { pixels } from "./texture-data.mjs";

const maps = new Map();
export function texture(name) {
  if (!maps.has(name)) {
    const { data, width, height } = name === "wire" || name === "cross" ? dust(name === "cross") : pixels(name);
    const map = new T.DataTexture(data, width, height);
    map.colorSpace = T.SRGBColorSpace;
    map.magFilter = map.minFilter = T.NearestFilter;
    map.wrapS = map.wrapT = T.RepeatWrapping;
    map.needsUpdate = true;
    maps.set(name, map);
  }
  return maps.get(name);
}

// The stress commands place straight east-west lines or four-way connections.
// The east and west halves use line1 rotated 270° about Y; north/south use line0.
function dust(cross) {
  const horizontal = pixels("redstone_dust_line1").data;
  const vertical = pixels("redstone_dust_line0").data;
  const dot = pixels("redstone_dust_dot").data;
  const data = new Uint8Array(16 * 16 * 4);
  for (let z = 0; z < 16; z++) {
    for (let x = 0; x < 16; x++) {
      const out = (z * 16 + x) * 4;
      const src = (x * 16 + 15 - z) * 4;
      if (cross && dot[out + 3]) data.set(dot.subarray(out, out + 4), out);
      if (cross && vertical[out + 3]) data.set(vertical.subarray(out, out + 4), out);
      if (horizontal[src + 3]) data.set(horizontal.subarray(src, src + 4), out);
    }
  }
  return { data, width: 16, height: 16 };
}

// BoxGeometry faces: +X, -X, +Y, -Y, +Z (front), -Z (back). Rectangles are
// [left, top, width, height] in source pixels. Negative extents flip a face.
export function mapFaces(geometry, rects, size) {
  const uv = geometry.attributes.uv;
  for (let i = 0; i < uv.count; i++) {
    const [x, y, w, h] = rects[Math.floor(i / 4)];
    uv.setXY(i, (x + w * uv.getX(i)) / size, (y + h * (1 - uv.getY(i))) / size);
  }
  return geometry;
}

export function humanoid(zombie) {
  const parts = [];
  function part(u, v, w, h, d, x, y, joint = 0, inflate = 0) {
    const sides = [
      [u + d + w, v + d, d, h], [u, v + d, d, h],
      [u + d, v, w, d], [u + d + w, v + d, w, -d],
      [u + d, v + d, w, h], [u + d + w + d, v + d, w, h],
    ];
    // Zombies share the right limb's texture on both sides. The player has
    // independent left limbs, sleeves and trouser overlays in the lower half.
    if (zombie && joint > 0) {
      [sides[0], sides[1]] = [sides[1], sides[0]];
      for (const rect of sides) {
        rect[0] += rect[2];
        rect[2] *= -1;
      }
    }
    const geo = mapFaces(new T.BoxGeometry(w + inflate, h + inflate, d + inflate), sides, 64);
    if (zombie && Math.abs(joint) === 2) {
      geo.rotateX(-Math.PI / 2);
      geo.translate(x, 22, 4);
    } else {
      geo.translate(x, y, 0);
    }
    geo.scale(1 / 16, 1 / 16, 1 / 16);
    geo.setAttribute("joint", new T.Float32BufferAttribute(new Array(24).fill(joint), 1));
    parts.push(geo);
  }
  part(0, 0, 8, 8, 8, 0, 28);
  part(16, 16, 8, 12, 4, 0, 18);
  part(0, 16, 4, 12, 4, -2, 6, -1);
  part(40, 16, 4, 12, 4, -6, 18, -2);
  part(zombie ? 0 : 16, zombie ? 16 : 48, 4, 12, 4, 2, 6, 1);
  part(zombie ? 40 : 32, zombie ? 16 : 48, 4, 12, 4, 6, 18, 2);
  if (!zombie) {
    part(32, 0, 8, 8, 8, 0, 28, 0, 1);
    part(16, 32, 8, 12, 4, 0, 18, 0, 0.5);
    part(0, 32, 4, 12, 4, -2, 6, 0, 0.5);
    part(0, 48, 4, 12, 4, 2, 6, 0, 0.5);
    part(40, 32, 4, 12, 4, -6, 18, 0, 0.5);
    part(48, 48, 4, 12, 4, 6, 18, 0, 0.5);
  }
  return mergeGeometries(parts);
}

export function block(name, options) {
  return new T.MeshLambertMaterial({ map: texture(name), alphaTest: 0.5, ...options });
}

export function place(scene, geometry, material, x, y, z) {
  const mesh = new T.Mesh(geometry, material);
  mesh.position.set(x, y, z);
  scene.add(mesh);
  return mesh;
}

export function enclosure(scene) {
  // Only the exposed faces of touching glass blocks are drawn. A single
  // repeating quad per surface keeps the edges aligned without internal seams.
  const glass = block("glass", { side: T.DoubleSide });
  const nearWall = [];
  function plane(w, h, x, y, z, turns, horizontal = false) {
    const geo = new T.PlaneGeometry(w, h);
    const uv = geo.attributes.uv;
    for (let i = 0; i < uv.count; i++) uv.setXY(i, w * uv.getX(i), h * (1 - uv.getY(i)));
    if (horizontal) geo.rotateX(-Math.PI / 2);
    geo.rotateY(turns * Math.PI / 2);
    const sheet = place(scene, geo, glass, x, y, z);
    if (z > 0) nearWall.push(sheet);
  }
  plane(14, 14, 0, 0, 0, 0, true);
  plane(16, 16, 0, -1, 0, 0, true);
  for (const side of [-1, 1]) {
    plane(16, 5, 0, 1.5, 8 * side, 0);
    plane(16, 5, 8 * side, 1.5, 0, 1);
    plane(14, 4, 0, 2, 7 * side, 0);
    plane(14, 4, 7 * side, 2, 0, 1);
    plane(16, 1, 0, 4, 7.5 * side, 0, true);
    plane(14, 1, 7.5 * side, 4, 0, 1, true);
  }
  place(scene, new T.BoxGeometry(), block("stone"), 0.5, 3.5, 0.5);
  const player = place(scene, humanoid(false), block("player"), 0.5, 4, 0.5);
  player.scale.setScalar(0.9375);
  return nearWall;
}

// Use the client model's face rectangles for the two observers and the
// one-tick repeater. Change maps on the existing meshes rather than rebuilding.
export function observer(scene, x, east) {
  const full = [0, 0, 16, 16];
  const geo = mapFaces(new T.BoxGeometry(), [full, full, [0, 16, 16, -16], full, full, full], 16);
  const side = block("observer_side"), top = block("observer_top"), back = block("observer_back");
  const model = place(scene, geo, [side, side, top, top, back, block("observer_front")], x, 0.5, 0);
  model.rotation.y = (east ? -1 : 1) * Math.PI / 2;
  return on => { back.map = texture(on ? "observer_back_on" : "observer_back"); };
}

export function repeater(scene, x) {
  const edge = [0, 14, 16, 2], full = [0, 0, 16, 16];
  const slab = mapFaces(new T.BoxGeometry(1, 2 / 16, 1), [edge, edge, full, full, edge, edge], 16);
  const stone = block("smooth_stone"), top = block("repeater");
  const model = place(scene, slab, [stone, stone, top, stone, stone, stone], x, 1 / 16, 0);
  model.rotation.y = -Math.PI / 2;
  const torch = block("redstone_torch_off");
  const stem = [7, 6, 2, 5], tip = [7, 6, 2, 2];
  for (const offset of [1, 5]) {
    const geo = mapFaces(new T.BoxGeometry(2 / 16, 5 / 16, 2 / 16), [stem, stem, tip, tip, stem, stem], 16);
    place(scene, geo, torch, x + offset / 16, 4.5 / 16, 0);
  }
  return on => {
    top.map = texture(on ? "repeater_on" : "repeater");
    torch.map = texture(on ? "redstone_torch" : "redstone_torch_off");
  };
}
