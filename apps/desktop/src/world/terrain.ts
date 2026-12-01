/**
 * 背景世界的地形数据。
 *
 * 世界是 256×256 列、四边首尾相接的一小块：中间一条蜿蜒的河，两岸是沙滩、草地、
 * 橡树和白桦，河边长着竹林，远处是丘陵。每一列压成一个 RGBA 像素交给着色器：
 *
 * - R：低 6 位是地面高度（地面方块占 `[0, 高度)`），高 2 位是地表材质
 *   （0 草、1 沙、2 石头、3 雪）；
 * - G：低 6 位是树干或竹竿的顶，高 2 位是种类（0 橡木、1 白桦、2 竹子）；
 * - B：低 6 位是树叶的底，高 2 位是种类（0 橡树叶、1 白桦叶、2 竹叶）；
 * - A：树叶的顶。
 *
 * 一列里地面、树干、树叶各自都是连续的一段，所以这样存不丢东西。
 * 全部由固定种子的噪声生成，不含任何外部素材。
 *
 * Terrain for the backdrop world: a 256×256 tileable patch with a meandering river,
 * packed one column per RGBA texel for the shader. Everything is generated from
 * seeded noise; no external assets.
 */

export const WORLD_SIZE = 256;
/** 海平面：地面低于它的列有水，水面在 `SEA_LEVEL - 0.125`。 */
export const SEA_LEVEL = 20;

const TAU = Math.PI * 2;

function createRandom(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

/** 周期为 `period` 格的值噪声，返回 0 到 1。 */
function createNoise(period: number, seed: number) {
  const random = createRandom(seed);
  const lattice = Float32Array.from({ length: period * period }, () => random());
  const at = (x: number, y: number) =>
    lattice[(((y % period) + period) % period) * period + (((x % period) + period) % period)];
  const fade = (t: number) => t * t * (3 - 2 * t);
  return (x: number, y: number) => {
    const x0 = Math.floor(x);
    const y0 = Math.floor(y);
    const fx = fade(x - x0);
    const fy = fade(y - y0);
    const top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx;
    const bottom = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx;
    return top + (bottom - top) * fy;
  };
}

/** 河道中心线的 x 坐标，沿 z 方向周期 256。相机也沿这条线飞。 */
export function riverX(z: number) {
  const phase = (z / WORLD_SIZE) * TAU;
  return 128 + 20 * Math.sin(phase) + 7 * Math.sin(phase * 2 + 1.3) + 3 * Math.sin(phase * 3 + 4.1);
}

/** 河的半宽，沿途变化：有的地方窄，有的地方宽成小湖。最窄也留出相机飞过去的空当。 */
function riverWidth(z: number) {
  const phase = (z / WORLD_SIZE) * TAU;
  return 6.5 + 2.6 * Math.sin(phase * 3 + 0.7) + 1.4 * Math.sin(phase * 5);
}

const smoothstep = (edge0: number, edge1: number, value: number) => {
  const t = Math.min(1, Math.max(0, (value - edge0) / (edge1 - edge0)));
  return t * t * (3 - 2 * t);
};

export function generateTerrain(): Uint8Array {
  const size = WORLD_SIZE;
  const data = new Uint8Array(size * size * 4);
  const ground = new Uint8Array(size * size);
  const material = new Uint8Array(size * size);

  // 几层不同尺度的噪声，周期都整除 256，四边才能接上。
  const hills = createNoise(4, 11);
  const bumps = createNoise(8, 23);
  const detail = createNoise(32, 37);
  const forest = createNoise(8, 53);
  const grove = createNoise(16, 71);

  const index = (x: number, z: number) =>
    (((z % size) + size) % size) * size + (((x % size) + size) % size);

  for (let z = 0; z < size; z += 1) {
    const center = riverX(z);
    const width = riverWidth(z);
    for (let x = 0; x < size; x += 1) {
      const raw = Math.abs(x - center);
      const distance = Math.min(raw, size - raw);
      const bank = distance - width;

      const rolling = bumps(x / 32, z / 32) * 5 + detail(x / 8, z / 8) * 1.6;
      const far = smoothstep(24, 80, bank) * (hills(x / 64, z / 64) * 26 + 4);
      let height: number;
      if (bank < 0) {
        // 河床：越靠中间越深。
        height = SEA_LEVEL - 1 - Math.min(4, -bank * 0.8);
      } else {
        const shore = smoothstep(0, 9, bank);
        height = SEA_LEVEL + shore * (1.2 + rolling) + far;
      }
      const level = Math.max(8, Math.min(60, Math.round(height)));
      const i = index(x, z);
      ground[i] = level;
      // 水边是沙滩，高处露出石头，再高盖雪；交界处用细噪声打散。
      const jitter = detail(x / 4 + 9, z / 4 + 5);
      if (bank < 1.6 + jitter * 2.4 && level <= SEA_LEVEL + 1) {
        material[i] = 1;
      } else if (level >= 49 + jitter * 3) {
        material[i] = 3;
      } else if (level >= 39 + jitter * 6) {
        material[i] = 2;
      }
    }
  }

  // 陡坡也露出石头：四邻里有比自己矮三格以上的。
  for (let z = 0; z < size; z += 1) {
    for (let x = 0; x < size; x += 1) {
      const i = index(x, z);
      const drop = Math.max(
        ground[i] - ground[index(x + 1, z)],
        ground[i] - ground[index(x - 1, z)],
        ground[i] - ground[index(x, z + 1)],
        ground[i] - ground[index(x, z - 1)],
      );
      if (material[i] === 0 && drop >= 3) {
        material[i] = 2;
      }
    }
  }

  const trunk = new Uint8Array(size * size);
  const leafBottom = new Uint8Array(size * size);
  const leafTop = new Uint8Array(size * size);
  const leafKind = new Uint8Array(size * size);

  const addLeaves = (x: number, z: number, bottom: number, top: number, kind: number) => {
    const i = index(x, z);
    const from = Math.max(bottom, ground[i]);
    if (top <= from || trunk[i] !== 0) {
      return;
    }
    if (leafTop[i] === 0) {
      leafBottom[i] = from;
      leafTop[i] = top;
      leafKind[i] = kind;
    } else {
      leafBottom[i] = Math.min(leafBottom[i], from);
      leafTop[i] = Math.max(leafTop[i], top);
    }
  };

  const random = createRandom(97);

  // 竹林：贴着河岸的几片，竹竿细、密、高矮不一。
  for (let z = 0; z < size; z += 1) {
    const center = riverX(z);
    for (let x = 0; x < size; x += 1) {
      const i = index(x, z);
      const raw = Math.abs(x - center);
      const distance = Math.min(raw, size - raw);
      const density = grove(x / 16, z / 16);
      const roll = random();
      if (
        material[i] === 0 &&
        ground[i] > SEA_LEVEL &&
        ground[i] <= SEA_LEVEL + 5 &&
        distance < 30 &&
        density > 0.62 &&
        roll < (density - 0.62) * 1.4
      ) {
        const height = 6 + Math.floor(random() * 8);
        const top = ground[i] + height;
        trunk[i] = top | (2 << 6);
        leafBottom[i] = top - 3;
        leafTop[i] = top + 1;
        leafKind[i] = 2;
      }
    }
  }

  // 树：在 5×5 的抖动网格上撒点，密度跟着森林噪声走。
  for (let cellZ = 0; cellZ < size; cellZ += 5) {
    for (let cellX = 0; cellX < size; cellX += 5) {
      const x = cellX + Math.floor(random() * 5);
      const z = cellZ + Math.floor(random() * 5);
      const roll = random();
      const birch = random() < 0.28;
      const trunkHeight = (birch ? 5 : 4) + Math.floor(random() * 3);
      const i = index(x, z);
      const density = forest(x / 32, z / 32);
      if (material[i] !== 0 || ground[i] <= SEA_LEVEL || trunk[i] !== 0 || leafTop[i] !== 0) {
        continue;
      }
      if (roll > smoothstep(0.3, 0.75, density) * 0.85 + 0.04) {
        continue;
      }
      // 地势起伏太大的地方树叶会插进山里，跳过。
      const slope = Math.abs(ground[index(x + 2, z)] - ground[index(x - 2, z)]);
      if (slope > 3) {
        continue;
      }
      const kind = birch ? 1 : 0;
      const top = ground[i] + trunkHeight;
      const base = top - 2;
      trunk[i] = top | (kind << 6);
      leafBottom[i] = top;
      leafTop[i] = base + 4;
      leafKind[i] = kind;
      for (let dz = -2; dz <= 2; dz += 1) {
        for (let dx = -2; dx <= 2; dx += 1) {
          if (dx === 0 && dz === 0) {
            continue;
          }
          const reach = Math.max(Math.abs(dx), Math.abs(dz));
          const corner = Math.abs(dx) === 2 && Math.abs(dz) === 2;
          if (corner && random() < 0.6) {
            continue;
          }
          const cross = Math.abs(dx) + Math.abs(dz) === 1;
          const height = reach === 2 ? 2 : cross ? 4 : 3;
          addLeaves(x + dx, z + dz, base, base + height, kind);
        }
      }
    }
  }

  for (let i = 0; i < size * size; i += 1) {
    data[i * 4] = ground[i] | (material[i] << 6);
    data[i * 4 + 1] = trunk[i];
    data[i * 4 + 2] = leafTop[i] === 0 ? 0 : leafBottom[i] | (leafKind[i] << 6);
    data[i * 4 + 3] = leafTop[i];
  }
  return data;
}
