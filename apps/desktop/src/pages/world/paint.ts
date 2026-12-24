import type { WorldInfo } from "../../api";
import type { IslandNow } from "../../state/frames";
import { pictureFor, want, type Wanted } from "./atlas";
import { type Edge, levelFor, outline, REGION, type View } from "./view";

/** 地图怎么画上去。羊皮纸只在变大小时画一次，别的每一帧重画。 */

/** 羊皮纸的一格是 4 个 CSS 像素。 */
export const GRAIN = 4;

const speck = (x: number, y: number, seed: number) => {
  let h = Math.imul(x, 374761393) ^ Math.imul(y, 668265263) ^ Math.imul(seed, 982451653);
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
};

/** 一张空的羊皮纸，边是毛的。 */
export function drawPaper(canvas: HTMLCanvasElement, width: number, height: number) {
  const wide = Math.max(1, Math.round(width / GRAIN));
  const high = Math.max(1, Math.round(height / GRAIN));
  canvas.width = wide;
  canvas.height = high;
  const pen = canvas.getContext("2d");
  if (!pen) return;
  const image = pen.createImageData(wide, high);
  for (let y = 0; y < high; y += 1) {
    for (let x = 0; x < wide; x += 1) {
      const rim = Math.min(x, y, wide - 1 - x, high - 1 - y);
      if (rim < (speck(x >> 2, y >> 2, 8) > 0.55 ? 1 : 0)) continue;
      const roll = speck(x, y, 5);
      const light = (roll > 0.93 ? 0.93 : roll > 0.5 ? 1 : 0.975) * (rim < 3 ? 0.8 : 1);
      image.data.set([214 * light, 190 * light, 150 * light, 255], (y * wide + x) * 4);
    }
  }
  pen.putImageData(image, 0, 0);
}

const edges = new WeakMap<IslandNow["cells"], Edge[]>();
/** 形状没变时 `cells` 还是同一个数组，外沿不用再算。 */
function edgesOf({ cells }: IslandNow) {
  let found = edges.get(cells);
  if (!found) edges.set(cells, (found = outline(cells)));
  return found;
}

/** 去过和没去过的交界那圈网点：先把瓦片缩小画成剪影，往外涂一圈，再换成网点。 */
const shape = document.createElement("canvas");
const halo = document.createElement("canvas");
let dots: CanvasPattern | null = null;
function dotted(pen: CanvasRenderingContext2D) {
  if (dots) return dots;
  const tile = document.createElement("canvas");
  tile.width = tile.height = 2;
  const own = tile.getContext("2d")!;
  own.fillStyle = "rgb(176 150 112)";
  own.fillRect(0, 0, 1, 1);
  own.fillRect(1, 1, 1, 1);
  dots = pen.createPattern(tile, "repeat");
  return dots;
}
const REACH = 3;
const AROUND: readonly (readonly [number, number])[] = [
  [REACH, 0], [-REACH, 0], [0, REACH], [0, -REACH], [2, 2], [2, -2], [-2, 2], [-2, -2], [1, 0], [-1, 0], [0, 1], [0, -1],
];

export interface Scene {
  regions: readonly (readonly [x: number, z: number, version: number])[];
  islands: readonly IslandNow[];
  border: WorldInfo["borders"][number] | null;
}

export function drawMap(canvas: HTMLCanvasElement, view: View, ratio: number, { regions, islands, border }: Scene) {
  const pen = canvas.getContext("2d");
  if (!pen) return;
  const { width, height } = canvas;
  const size = view.scale * ratio;
  // 原点落在整个屏幕像素上，瓦片的边再各自取整：挨着的两张用同一条边，不会有缝。
  // The origin and every tile edge snap to device pixels, so neighbours share an edge and never leave a seam.
  const left = Math.round(width / 2 - view.x * size);
  const top = Math.round(height / 2 - view.z * size);
  const atX = (x: number) => Math.round(x * size) + left;
  const atZ = (z: number) => Math.round(z * size) + top;
  const level = levelFor(size);

  pen.clearRect(0, 0, width, height);
  const shown: { picture: ImageBitmap; x: number; z: number; wide: number; high: number }[] = [];
  const wanted: Wanted[] = [];
  for (const [x, z, version] of regions) {
    const x0 = atX(x * REGION);
    const z0 = atZ(z * REGION);
    const x1 = atX((x + 1) * REGION);
    const z1 = atZ((z + 1) * REGION);
    if (x1 <= 0 || z1 <= 0 || x0 >= width || z0 >= height) continue;
    wanted.push({ x, z, version, far: Math.hypot((x0 + x1 - width) / 2, (z0 + z1 - height) / 2) });
    const picture = pictureFor(level, x, z);
    if (picture) shown.push({ picture, x: x0, z: z0, wide: x1 - x0, high: z1 - z0 });
  }
  want(level, wanted);

  const dot = GRAIN * ratio;
  const wide = Math.ceil(width / dot) + 4;
  const high = Math.ceil(height / dot) + 4;
  if (shape.width !== wide || shape.height !== high) {
    shape.width = halo.width = wide;
    shape.height = halo.height = high;
  }
  const inner = shape.getContext("2d");
  const outer = halo.getContext("2d");
  if (inner && outer && shown.length) {
    // 网点跟着地一起走，两格一循环。 / The dots move with the land, two cells to a cycle.
    const shiftX = (((left / dot) % 2) + 2) % 2;
    const shiftZ = (((top / dot) % 2) + 2) % 2;
    inner.clearRect(0, 0, wide, high);
    inner.imageSmoothingEnabled = false;
    for (const { picture, x, z, wide: w, high: h } of shown) {
      inner.drawImage(picture, x / dot + 2 - shiftX, z / dot + 2 - shiftZ, w / dot, h / dot);
    }
    outer.globalCompositeOperation = "source-over";
    outer.clearRect(0, 0, wide, high);
    for (const [dx, dz] of AROUND) outer.drawImage(shape, dx, dz);
    outer.globalCompositeOperation = "source-in";
    outer.fillStyle = dotted(outer) ?? "transparent";
    outer.fillRect(0, 0, wide, high);
    pen.imageSmoothingEnabled = false;
    pen.drawImage(halo, (shiftX - 2) * dot, (shiftZ - 2) * dot, wide * dot, high * dot);
  }

  for (const { picture, x, z, wide: w, high: h } of shown) {
    // 缩到比一个屏幕像素还小时才抹平，不然全是杂点。 / Smooth only when shrinking.
    pen.imageSmoothingEnabled = w < picture.width;
    pen.drawImage(picture, x, z, w, h);
  }

  const line = 2 * Math.max(1, Math.round(ratio));
  const strokes = (list: readonly Edge[], color: string, shift: number) => {
    pen.fillStyle = color;
    for (const [x, z, length, down] of list) {
      const x0 = atX(x) - line / 2 + shift;
      const z0 = atZ(z) - line / 2 + shift;
      if (x0 > width || z0 > height) continue;
      if (down) pen.fillRect(x0, z0, line, atZ(z + length) - atZ(z) + line);
      else pen.fillRect(x0, z0, atX(x + length) - atX(x) + line, line);
    }
  };
  // 好好的先画，出事的压在上面。 / Trouble goes on top.
  for (const island of [...islands].sort((a, b) => Number(a.state !== "ok") - Number(b.state !== "ok"))) {
    const bad = island.state !== "ok";
    if (bad) {
      pen.fillStyle = "rgb(255 60 40 / 0.2)";
      for (const { x, z, chunks } of island.cells) {
        for (let row = 0; row < 4; row += 1) {
          const bits = (chunks >> (row * 4)) & 15;
          for (let from = 0; from < 4;) {
            if (!(bits & (1 << from))) { from += 1; continue; }
            let to = from;
            while (to < 4 && bits & (1 << to)) to += 1;
            const x0 = atX(x + from * 16);
            const z0 = atZ(z + row * 16);
            pen.fillRect(x0, z0, atX(x + to * 16) - x0, atZ(z + row * 16 + 16) - z0);
            from = to;
          }
        }
      }
    }
    const list = edgesOf(island);
    strokes(list, "rgb(0 0 0 / 0.5)", line);
    strokes(list, bad ? "#ff5a4a" : "rgb(255 255 255 / 0.8)", 0);
  }

  if (border) {
    const half = border.size / 2;
    const clip = (value: number, most: number) => Math.min(most + 40, Math.max(-40, value));
    const x0 = clip(atX(border.x - half), width);
    const x1 = clip(atX(border.x + half), width);
    const z0 = clip(atZ(border.z - half), height);
    const z1 = clip(atZ(border.z + half), height);
    pen.strokeStyle = "#20a0ff";
    pen.lineWidth = line * 2;
    pen.setLineDash([line * 4, line * 3]);
    pen.strokeRect(x0, z0, x1 - x0, z1 - z0);
    pen.setLineDash([]);
  }
}
