import type { Counted, LagSpot } from "./performance";
import { invoke, listen } from "./transport";

/** 约每秒一次，只在有人看 `islands` 时有。 / About once a second while `islands` is watched. */
export interface IslandsFrame {
  atMs: number;
  /** 一刻的上限毫秒，按当前目标刻率算出来的。 */
  budgetMs: number;
  /** 跑岛的线程有几条。岛比它多，就要排队。 */
  threads: number;
  /** 下面 `dim` 对应的维度名。 */
  dims: string[];
  islands: Island[];
}

/**
 * 岛：离得近的玩家和他们周围加载着的区块，一起计算；各个岛互不拖累。
 *
 * An island: nearby players and the chunks loaded around them, computed together and
 * independently of every other island.
 */
export interface Island {
  id: number;
  dim: number;
  /** 岛上的人，`PlayerInfo.n`。 */
  players: number[];
  /** 这一秒真的跑了几刻。 */
  tps: number;
  /** 每刻平均、最慢用了多久。 */
  busyMs: number;
  peakMs: number;
  /** 等线程等了多久。 */
  queueMs: number;
  /** 落后几刻。 */
  debt: number;
  entities: number;
  chunks: number;
  /** 和 `LagReport` 用同一套判断，不会一边说卡一边说没事。 */
  state: "ok" | "slow" | "stuck";
  /** 这些数字是多久前的：岛还没跑完回来时会涨。 */
  ageMs: number;
  /**
   * 岛的形状，只在变了或者刚开始看时带。base64，每格 6 字节小端：i16 x、i16 z（方块坐标除以 64）、
   * u16 这一格里 4×4 个区块哪些在加载（位 = z*4 + x）。
   *
   * The shape, sent when it changed or a window starts watching. Base64, six little-endian bytes
   * a cell: i16 x, i16 z (block position / 64) and a u16 of the loaded chunks among its 4×4.
   */
  cells?: string;
}

export const onIslands = (handler: (frame: IslandsFrame) => void) => listen<IslandsFrame>("bamboo://islands", handler);

/** 数一数这个岛里有什么。它在自己的下一刻里数，不等别的岛。 */
export const surveyIsland = (id: number) =>
  invoke<{ atMs: number; entities: number; kinds: Counted[]; spots: LagSpot[] }>("survey_island", { id });
