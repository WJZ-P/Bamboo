import type { Island, IslandsFrame, LivePlayersFrame } from "../api";

/** 每秒一帧的数据怎么并进手里的。只有算法，没有状态，`scripts/test-state.mjs` 单独测。 */

/** 一个人这一秒的样子。 / One player during the last second. */
export interface Living {
  n: number;
  dim: string;
  x: number;
  /**
   * 岛卡住了、只知道他在哪个区块时是 null，`x`、`z` 是区块中间：画成一片，别画成一点。后面四个也是 null。
   * Null when only his chunk is known because the island is stuck, and so are the four below.
   */
  y: number | null;
  z: number;
  health: number | null;
  maxHealth: number | null;
  food: number | null;
  level: number | null;
  pingMs: number;
  island: number;
  asleep: boolean;
  dead: boolean;
}

function same<T extends object>(a: T, b: T) {
  for (const key in a) if (a[key] !== b[key]) return false;
  return true;
}

/** 没变的人还是原来那个对象，所以只有变了的那几行会重画。 / Unchanged players keep their object. */
export function mergeRows(before: ReadonlyMap<number, Living>, frame: LivePlayersFrame): Map<number, Living> {
  return new Map(
    frame.rows.map(([n, dim, x, y, z, health, maxHealth, food, level, pingMs, island, flags]) => {
      const now: Living = {
        n, dim: frame.dims[dim], x, y, z, health, maxHealth, food, level, pingMs, island,
        asleep: (flags & 1) !== 0,
        dead: (flags & 2) !== 0,
      };
      const old = before.get(n);
      return [n, old && same(old, now) ? old : now];
    }),
  );
}

/** 岛的一格：方块坐标 64×64，里面 4×4 个区块哪些加载着（位 = z*4 + x）。 */
export interface Cell {
  /** 格子左上角的方块坐标。 */
  x: number;
  z: number;
  chunks: number;
}

export const CELL = 64;

export function readCells(cells: string, [ox, oz]: readonly [number, number] = [0, 0]): readonly Cell[] {
  const bytes = Uint8Array.from(atob(cells), (char) => char.charCodeAt(0));
  const view = new DataView(bytes.buffer);
  return Array.from({ length: bytes.length / 6 }, (_, i) => ({
    x: (view.getInt16(i * 6, true) + ox) * CELL,
    z: (view.getInt16(i * 6 + 2, true) + oz) * CELL,
    chunks: view.getUint16(i * 6 + 4, true),
  }));
}

/** 一个岛这一秒的样子，维度写成名字，形状解开了。 */
export interface IslandNow extends Omit<Island, "dim" | "cells" | "origin"> {
  dim: string;
  /** 形状没变时还是原来那个数组。还没拿到时是空的。 */
  cells: readonly Cell[];
}

export function mergeIslands(before: ReadonlyMap<number, IslandNow>, frame: IslandsFrame): Map<number, IslandNow> {
  return new Map(
    frame.islands.map(({ dim, cells, origin, ...rest }) => [
      rest.id,
      {
        ...rest,
        dim: frame.dims[dim],
        cells: cells === undefined ? (before.get(rest.id)?.cells ?? []) : readCells(cells, origin),
      },
    ]),
  );
}

/** 一天 24000 刻，一秒 20 刻。 */
export const DAY = 24_000;

/** 对过表以后过了 `ms`，现在是第几天的几刻。 */
export function worldClock(at: { day: number; dayTime: number; timeRunning: boolean }, ms: number) {
  if (!at.timeRunning) return { day: at.day, dayTime: at.dayTime };
  const ticks = at.dayTime + Math.floor(ms / 50);
  return { day: at.day + Math.floor(ticks / DAY), dayTime: ticks % DAY };
}
