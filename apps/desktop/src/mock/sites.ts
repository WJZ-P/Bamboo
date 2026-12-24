import type { Island, IslandsFrame, LagSpot } from "../api";
import { params, refuse, sleep } from "./stage";

/** 有人待着的几处地方。一处就是一个岛，离得远，各算各的。 */
export interface Site {
  id: number;
  dim: string;
  x: number;
  y: number;
  z: number;
  /** 加载着的一圈有多大（方块）。 */
  reach: number;
  /** 每秒往哪走，跑图的那一处。 */
  drift?: [number, number];
}

export const DIMS = ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"];
const [OVERWORLD, NETHER, END] = DIMS;

const SITES: Site[] = [
  { id: 1, dim: OVERWORLD, x: 24, y: 71, z: 40, reach: 176 },
  { id: 2, dim: OVERWORLD, x: -742, y: 68, z: 388, reach: 160 },
  { id: 3, dim: OVERWORLD, x: 1130, y: -51, z: -410, reach: 160 },
  { id: 4, dim: NETHER, x: -120, y: 98, z: 55, reach: 160 },
  { id: 5, dim: END, x: 60, y: 63, z: -30, reach: 160 },
  { id: 6, dim: OVERWORLD, x: 520, y: 64, z: 905, reach: 192, drift: [3, 1.5] },
];
/** 人多了就再往外排。 */
function more(id: number): Site {
  const ring = Math.floor(id / 7);
  const angle = id * 2.4;
  return {
    id, dim: OVERWORLD, x: Math.round(Math.cos(angle) * 900 * ring), y: 70, z: Math.round(Math.sin(angle) * 900 * ring), reach: 160,
  };
}
const ORDER = [0, 0, 1, 0, 2, 3, 1, 0, 4, 5];

/** 第几个来的人待在哪。每十个人占前六处，人多了慢慢往外开新地方。 */
export function siteAt(place: number): Site {
  const wanted = place < 60 ? ORDER[place % 10] : 6 + (Math.floor(place / 5) % 34);
  while (SITES.length <= wanted) SITES.push(more(SITES.length + 1));
  return SITES[wanted];
}

/** 卡的是哪一处。 */
export const SLOW = 2;
/** 重新问过一次（换了窗口、重连）以后形状要再带上。 */
const sent = new Map<number, string>();
export const forgetShapes = () => sent.clear();

function shape({ x, z, reach }: Site) {
  const bytes: number[] = [];
  const reachCells = Math.ceil(reach / 64) + 1;
  const [cx, cz] = [Math.floor(x / 64), Math.floor(z / 64)];
  let chunks = 0;
  for (let gz = cz - reachCells; gz <= cz + reachCells; gz += 1) {
    for (let gx = cx - reachCells; gx <= cx + reachCells; gx += 1) {
      let mask = 0;
      for (let bit = 0; bit < 16; bit += 1) {
        const px = gx * 64 + (bit % 4) * 16 + 8;
        const pz = gz * 64 + Math.floor(bit / 4) * 16 + 8;
        if (Math.hypot(px - x, pz - z) <= reach) {
          mask |= 1 << bit;
          chunks += 1;
        }
      }
      if (mask) bytes.push(gx & 255, (gx >> 8) & 255, gz & 255, (gz >> 8) & 255, mask & 255, mask >> 8);
    }
  }
  return { cells: btoa(String.fromCharCode(...bytes)), chunks };
}

const startedAt = Date.now();

export function islandsFrame(peopleAt: (site: Site) => readonly { n: number }[]): IslandsFrame {
  const islands = SITES.flatMap((site): Island[] => {
    const here = peopleAt(site);
    if (!here.length) return [];
    if (site.drift && !params.quiet) {
      site.x += site.drift[0];
      site.z += site.drift[1];
    }
    const { cells, chunks } = shape(site);
    const fresh = sent.get(site.id) !== cells;
    sent.set(site.id, cells);
    const all = params.lag === "cpu";
    const slow = all || (params.lag !== "past" && params.lag !== undefined && site.id === SLOW);
    const stuck = params.lag === "stuck" && site.id === SLOW;
    const busyMs = slow ? 88 + Math.random() * 9 : 2.4 + here.length * 1.6 + Math.random() * 2;
    return [{
      id: site.id,
      dim: DIMS.indexOf(site.dim),
      players: here.map(({ n }) => n),
      tps: stuck ? 0 : slow ? 11.3 : 20,
      busyMs,
      peakMs: busyMs * 1.7,
      queueMs: all ? 24 : 0.2,
      debt: slow ? 14 : 0,
      entities: stuck ? null : slow ? 1530 : 90 + here.length * 48,
      chunks,
      state: stuck ? "stuck" : slow ? "slow" : "ok",
      ageMs: stuck ? 5200 + Date.now() - startedAt : 60,
      ...(fresh && { cells }),
    }];
  });
  return { atMs: Date.now(), budgetMs: 50, threads: 10, dims: [...DIMS], islands };
}

const spot = ({ id, dim, x, y, z }: Site): LagSpot => ({
  dimension: dim, x: Math.round(x) + 6, y: y - 3, z: Math.round(z) - 11, ms: id === SLOW && params.lag ? 71.2 : 0.8,
  entities: id === SLOW && params.lag ? 352 : 24,
  kinds: [{ id: "minecraft:zombie", count: 212 }, { id: "minecraft:skeleton", count: 140 }],
  blocks: [{ id: "minecraft:hopper", count: 12 }],
  players: [],
});

export const islands = {
  async survey_island({ id }: { id: number }) {
    await sleep(60);
    const site = SITES.find((each) => each.id === id);
    if (!site) throw refuse("这个岛已经没了，上面的人走开或者并进别的岛了。", "That island is gone: its players left or it merged.");
    return {
      atMs: Date.now(),
      entities: 1214,
      kinds: [
        { id: "minecraft:zombie", count: 212 }, { id: "minecraft:skeleton", count: 140 },
        { id: "minecraft:cow", count: 61 }, { id: "minecraft:item", count: 38 }, { id: "minecraft:bat", count: 9 },
      ],
      spots: [spot(site)],
    };
  },
};
