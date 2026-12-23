import type { Counted, LagSpot } from "./performance";
import { invoke, listen } from "./transport";

/** 约每秒一次，只在有人看 `islands` 时有。 / About once a second while `islands` is watched. */
export interface IslandsFrame {
  /**
   * 又有窗口来看时，最近的一帧会再推一次，`atMs` 不变，形状都带上。
   *
   * When another window starts watching, the latest frame is pushed again with the same `atMs` and
   * every shape.
   *
   * 帧由世界线程给，每秒都该有：三秒多没有新的，就是整台都没有响应（公用的那部分卡住了，或者
   * `island_threads = 0` 时岛卡住了）。这时手里的 `state` 和 `ageMs` 不会再变，要说「没有新数据」。
   *
   * The world thread makes a frame every second. More than three seconds without a new one means
   * the whole server is not responding: the part everyone shares is stuck, or an island is with
   * `island_threads = 0`. What is at hand then no longer changes, `state` and `ageMs` included, so
   * say that there is no news.
   */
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
  /**
   * 有窗口来看之前岛就卡住了时是 null，它回来才数得到；区块数和形状照样有。
   *
   * Null when the island got stuck before any window looked, until it is back. Chunks and shape
   * are known even then.
   */
  entities: number | null;
  chunks: number;
  /**
   * 和 `LagReport` 用同一套判断，不会一边说卡一边说没事：报的是整台都卡时，每个岛都是 `slow`。
   * `stuck` 是一刻跑了 5 秒以上还没回来。
   *
   * Decided the way `LagReport` is, so the two never disagree: every island is `slow` while the
   * whole server is reported. `stuck` is one tick running for more than five seconds.
   *
   * `islands = false` 时报告要等这一刻跑完才写得出来，所以会先看到 `stuck`，报告后到。
   *
   * With `islands = false` a report is only made once that tick is over, so `stuck` shows first.
   *
   * `LagDetail.island` 可能不在这里：报着的岛并进了别的岛，报告会改指那一个，但两份东西不是一起
   * 到的；卡死被放弃的岛则是真的没了。找不到就先不圈，用 `LagDetail.place` 说在哪。
   *
   * `LagDetail.island` may be missing here. When the reported island merges into another the
   * report follows, yet the two do not arrive together, and one given up for dead is gone for
   * good. Then mark nothing and tell where by `LagDetail.place`.
   */
  state: "ok" | "slow" | "stuck";
  /** 这些数字是多久前的：岛还没跑完回来时会涨。 */
  ageMs: number;
  /**
   * 岛的形状，只在变了或者刚开始看时带。base64，每格 6 字节小端：i16 x、i16 z（方块坐标除以 64）、
   * u16 这一格里 4×4 个区块哪些在加载（位 = z*4 + x）。空字符串是一块都没加载，没有这一项才是没变。
   *
   * The shape, sent when it changed or a window starts watching. Base64, six little-endian bytes
   * a cell: i16 x, i16 z (block position / 64) and a u16 of the loaded chunks among its 4×4. An
   * empty string means nothing is loaded; only a missing one means no change.
   */
  cells?: string;
  /**
   * 每格的 x、z 都要加上它。只有离原点两百万格以外的岛才有，和 `cells` 一起来。
   *
   * Added to every cell's x and z. Comes with `cells`, only for islands more than two million
   * blocks from the origin, where an i16 is too small.
   */
  origin?: [x: number, z: number];
}

export const onIslands = (handler: (frame: IslandsFrame) => void) => listen<IslandsFrame>("bamboo://islands", handler);

/** 数一数这个岛里有什么。它在自己的下一刻里数，不等别的岛。 */
export const surveyIsland = (id: number) =>
  invoke<{ atMs: number; entities: number; kinds: Counted[]; spots: LagSpot[] }>("survey_island", { id });
