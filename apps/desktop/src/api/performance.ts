import { invoke, listen } from "./transport";

/** 主控实际开刻速率和每刻耗时；不等于每个岛独立的推进速度。 */
export interface TickMetrics {
  phase: "running" | "emptyPaused" | "frozen" | "sprinting";
  targetTps: number;
  stale: boolean;
  window: {
    ticks: number;
    tps: number;
    meanMspt: number;
    peakMspt: number;
    overBudget: number | null;
    islands: {
      hybrid: boolean;
      total: number;
      occupied: number;
      inFlight: number;
      behind: number;
      maxDebt: number;
    };
  } | null;
}

/** 一次性能采样，每秒一次。CPU 都按整机算，0 到 100；内存是字节。 */
export interface MetricsSample {
  timestampMs: number;
  processCpu: number;
  systemCpu: number;
  /** Bamboo 进程的工作集。 */
  processMemory: number;
  systemMemoryUsed: number;
  systemMemoryTotal: number;
  /** 逻辑处理器个数。 */
  cpuCount: number;
  tick: TickMetrics | null;
}

/** 最近 60 秒，打开界面时补齐用。 */
export const recentMetrics = () => invoke<MetricsSample[]>("recent_metrics");
export const onMetrics = (handler: (sample: MetricsSample) => void) =>
  listen<MetricsSample>("bamboo://metrics", handler);

/** 时间花在哪类活上，和 Rust 侧 `LagCost` 一一对应。 */
export type LagCost =
  | "entities"
  | "redstone"
  | "machines"
  | "growth"
  | "light"
  | "functions"
  | "plugins"
  | "requests"
  | "sending"
  | "saving"
  | "chunks"
  | "queue"
  | "other";

/** 卡的原因，和 Rust 侧 `LagCause` 一一对应；百分比都按整机算。 */
export type LagCause =
  | { kind: "cpuElsewhere"; percent: number; program: string | null; programPercent: number }
  | { kind: "generating"; chunks: number }
  | { kind: "starved" }
  | { kind: "diskSlow" }
  | { kind: "plugin"; name: string }
  | { kind: "function"; name: string | null }
  | { kind: "work"; cost: LagCost };

export type LagPlace =
  | { kind: "area"; dimension: string; players: string[]; playerCount: number }
  | { kind: "server" }
  | { kind: "process" };

export interface Counted {
  id: string;
  count: number;
}

export interface LagSpot {
  dimension: string;
  x: number;
  y: number;
  z: number;
  ms: number;
  entities: number;
  kinds: Counted[];
  blocks: Counted[];
  players: string[];
}

export interface LagDetail {
  sinceMs: number;
  untilMs: number | null;
  /** 重要的在前，至少一条。 */
  causes: LagCause[];
  place: LagPlace;
  /** 卡的是哪个岛；整台都卡时是空的。 / The slow island, or null when it is the whole server. */
  island: number | null;
  tps: number;
  targetTps: number;
  tickMs: number;
  costs: { kind: LagCost; ms: number }[];
  spots: LagSpot[];
  entities: number;
  functions: { name: string; ms: number }[];
  plugins: { name: string; ms: number }[];
  machine: { system: number; server: number } | null;
}

/** 服务器为什么卡。 */
export interface LagReport {
  now: LagDetail | null;
  last: LagDetail | null;
  hitch: { atMs: number; ms: number; place: LagPlace; costs: { kind: LagCost; ms: number }[] } | null;
  online: number;
  laggy: { name: string; ms: number }[];
  disk: { ms: number; waiting: number } | null;
}

/** 开服约半分钟后才有。 */
export const getLag = () => invoke<LagReport | null>("lag_report");
/** 变了才推。 */
export const onLag = (handler: (report: LagReport | null) => void) => listen<LagReport | null>("bamboo://lag", handler);

export type HistoryRange = "10m" | "1h" | "24h" | "7d";

/**
 * 各列一样长，第 i 格是 `fromMs + i * stepMs` 起的那一段。null 是那会儿没开服，或者没采到
 * （没人时暂停了，刻率是空的，CPU 和内存照有）。单位和 `MetricsSample` 一样。
 *
 * 最多给 `points` 格，最细到：10 分钟按秒，1 小时和 24 小时按 10 秒，7 天按分钟。一格里 `tps`、
 * `mspt` 是平均，其余取最值；两项 CPU 是最细那几格各自的平均里最高的。
 *
 * Columns of one length, in the units of `MetricsSample`. Null while no server ran or the number
 * was not measured. At most `points` cells, no finer than a second, ten seconds or a minute.
 * Within a cell `tps` and `mspt` are means and the others keep their extreme; for the CPU that is
 * the highest mean of the finest cells.
 */
export interface History {
  fromMs: number;
  stepMs: number;
  tps: (number | null)[];
  /** 这一段里最低的一秒。 */
  tpsMin: (number | null)[];
  mspt: (number | null)[];
  msptPeak: (number | null)[];
  /** 最忙的那个岛一刻多久。 */
  islandPeak: (number | null)[];
  players: (number | null)[];
  islands: (number | null)[];
  cpu: (number | null)[];
  systemCpu: (number | null)[];
  memory: (number | null)[];
  systemMemory: (number | null)[];
}

export const getHistory = (range: HistoryRange, points = 480) => invoke<History>("history", { range, points });
