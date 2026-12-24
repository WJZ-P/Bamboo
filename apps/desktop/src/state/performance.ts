import {
  getHistory,
  getLag,
  type History,
  type HistoryRange,
  type LagReport,
  type MetricsSample,
  onLag,
  onMetrics,
  recentMetrics,
} from "../api";
import { subscribe } from "../api/panel";
import { throttled } from "./attention";
import { createQuery, createStore, follow, type Query } from "./store";

/**
 * 服务器跑得怎么样。
 *
 *     const tps = metrics.use((v) => v.at(-1)?.tick?.window?.tps);   // 最近 60 秒，每秒一条
 *     const now = lag.use((v) => v?.now);                            // 正在卡：哪里、为什么
 *     const { value } = historyOf("24h").useAnswer();                // 画曲线，每分钟自己更新
 *
 * How well the server runs: the last minute, why it is slow, and longer histories.
 */
export const KEPT_SECONDS = 60;

export const metrics = createStore<readonly MetricsSample[]>([]);
/** 开服约半分钟以后才有。 */
export const lag = createStore<LagReport | null>(null);

let samples: readonly MetricsSample[] = [];
/** 窗口看不见时只存不画，回来补一次。 */
const publish = throttled(() => metrics.set(samples), 0);

/** 历史可能比第一条实时的晚到，按时间并进去。 / History may arrive after the first live sample. */
function add(batch: readonly MetricsSample[]) {
  const known = new Set(samples.map((sample) => sample.timestampMs));
  const fresh = batch.filter((sample) => !known.has(sample.timestampMs));
  if (!fresh.length) return;
  samples = [...samples, ...fresh].sort((a, b) => a.timestampMs - b.timestampMs).slice(-KEPT_SECONDS);
  publish();
}

let listening: Promise<unknown> | null = null;
export async function readMetrics() {
  await (listening ??= Promise.all([
    onMetrics((sample) => add([sample])),
    subscribe<MetricsSample[]>("bamboo://catchup", ({ payload }) => add(payload)),
  ]));
  add(await recentMetrics());
}

export const readLag = follow({ listen: onLag, read: getLag, accept: lag.set });

const histories = new Map<HistoryRange, Query<History>>();
/** 一段时间的曲线。多开几处也只有一份。 */
export function historyOf(range: HistoryRange) {
  let query = histories.get(range);
  if (!query) histories.set(range, (query = createQuery(() => getHistory(range))));
  return query;
}
/** 每分钟看一眼：开着哪张图就补哪张。 */
export const touchHistories = () => histories.forEach((query) => query.touch());
