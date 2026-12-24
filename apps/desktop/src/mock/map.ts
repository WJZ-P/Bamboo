import type { MapIndex, MapLevel } from "../api";
import { DIMS } from "./sites";
import { params, sleep } from "./stage";

/**
 * 地图：几层噪声现画，颜色照地图物品的那几种，不往仓库里放图片。去过的地方是几条路两边的一片。
 *
 * The map is drawn from a few layers of noise on demand, so no picture is kept in the repository.
 */
const REGION = 512;

const hash = (x: number, y: number, seed: number) => {
  let h = Math.imul(x, 374761393) ^ Math.imul(y, 668265263) ^ Math.imul(seed, 982451653);
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
};
function noise(x: number, y: number, seed: number) {
  const i = Math.floor(x);
  const j = Math.floor(y);
  const f = x - i;
  const g = y - j;
  const u = f * f * (3 - 2 * f);
  const v = g * g * (3 - 2 * g);
  return (
    (hash(i, j, seed) * (1 - u) + hash(i + 1, j, seed) * u) * (1 - v) +
    (hash(i, j + 1, seed) * (1 - u) + hash(i + 1, j + 1, seed) * u) * v
  );
}
const layered = (x: number, y: number, seed: number) =>
  noise(x, y, seed) * 0.58 + noise(x * 2.1, y * 2.1, seed + 1) * 0.28 + noise(x * 4.7, y * 4.7, seed + 2) * 0.14;

/** 走过的路：从一处到另一处，两边各看得见这么宽。 */
const WALKS: Record<string, readonly [number, number, number, number][]> = {
  [DIMS[0]]: [[24, 40, -742, 388], [24, 40, 1130, -410], [24, 40, 520, 905], [24, 40, -300, -700]],
  [DIMS[1]]: [[0, 0, -120, 55], [-120, 55, -420, 260]],
  [DIMS[2]]: [[100, 0, 60, -30]],
};
const SIGHT = 190;

/** 离走过的路还有多远，负的是看见过的。 */
function unseen(dim: string, x: number, z: number) {
  let best = Infinity;
  for (const [ax, az, bx, bz] of WALKS[dim] ?? []) {
    const length = (bx - ax) ** 2 + (bz - az) ** 2;
    const t = Math.max(0, Math.min(1, ((x - ax) * (bx - ax) + (z - az) * (bz - az)) / length));
    best = Math.min(best, Math.hypot(x - ax - t * (bx - ax), z - az - t * (bz - az)));
  }
  return best - SIGHT;
}

type Colour = readonly [number, number, number];
const WATER: Colour = [64, 64, 255];
const SAND: Colour = [247, 233, 163];
const GRASS: Colour = [127, 178, 56];
const WOODS: Colour = [0, 124, 0];
const ROCK: Colour = [112, 112, 112];
const SNOW: Colour = [255, 255, 255];
const NETHERRACK: Colour = [112, 2, 0];
const LAVA: Colour = [255, 90, 0];
const END_STONE: Colour = [247, 233, 163];

const height = (x: number, z: number) => layered(x / 260, z / 260, 11) + 0.1 * layered(x / 46, z / 46, 29);

function paint(dim: string, x: number, z: number, step: number): Colour | null {
  const shadeOf = (now: number, north: number) => (now - north > 0.0016 * step ? 1 : now - north < -0.0016 * step ? 0.71 : 0.86);
  const lit = (colour: Colour, shade: number): Colour => [colour[0] * shade, colour[1] * shade, colour[2] * shade];
  if (dim === DIMS[1]) {
    const h = layered(x / 90, z / 90, 71);
    return h < 0.4 ? LAVA : lit(NETHERRACK, shadeOf(h, layered(x / 90, (z - step) / 90, 71)));
  }
  if (dim === DIMS[2]) return Math.hypot(x, z) + 90 * noise(x / 40, z / 40, 3) < 170 ? lit(END_STONE, 0.86) : null;
  const h = height(x, z);
  const shade = shadeOf(h, height(x, z - step));
  if (h < 0.47) return lit(WATER, h < 0.36 ? 0.71 : h < 0.42 && (Math.floor(x / step) + Math.floor(z / step)) % 2 ? 0.71 : 0.86);
  if (h < 0.49) return lit(SAND, shade);
  if (h > 0.78) return lit(SNOW, shade);
  if (h > 0.71) return lit(ROCK, shade);
  return layered(x / 150, z / 150, 91) > 0.53 ? lit(WOODS, hash(x, z, 5) > 0.5 ? shade : 0.71) : lit(GRASS, shade);
}

/** 一块瓦片的 PNG。一像素是 1、4、16 格。 */
export async function tile({ dim, level, x, z }: { dim: string; level: MapLevel; x: number; z: number }): Promise<ArrayBuffer> {
  await sleep(30);
  const step = [1, 4, 16][level];
  const size = REGION / step;
  const canvas = new OffscreenCanvas(size, size);
  const context = canvas.getContext("2d")!;
  const image = context.createImageData(size, size);
  for (let row = 0; row < size; row += 1) {
    for (let column = 0; column < size; column += 1) {
      const bx = x * REGION + column * step;
      const bz = z * REGION + row * step;
      // 去过没去过按区块算，边是锯齿的。 / Explored by whole chunks.
      if (unseen(dim, (bx >> 4) * 16, (bz >> 4) * 16) > 0) continue;
      const colour = paint(dim, bx, bz, step);
      if (colour) image.data.set([...colour, 255], (row * size + column) * 4);
    }
  }
  context.putImageData(image, 0, 0);
  return (await canvas.convertToBlob({ type: "image/png" })).arrayBuffer();
}

export const map = {
  map_index({ dim }: { dim: string }): MapIndex {
    if (params.first) return { dim, dims: [], world: "", regions: [], pending: 0 };
    const regions: MapIndex["regions"] = [];
    for (let z = -3; z <= 3; z += 1) {
      for (let x = -3; x <= 3; x += 1) {
        // 边上有一角看得见就算。 / Any visible part counts.
        const near = [0, 128, 256, 384, 511].some((dx) =>
          [0, 128, 256, 384, 511].some((dz) => unseen(dim, x * REGION + dx, z * REGION + dz) <= 0));
        if (near) regions.push([x, z, 1]);
      }
    }
    return { dim, dims: [...DIMS], world: "world-1", regions, pending: params.quiet ? 0 : 2 };
  },
};
