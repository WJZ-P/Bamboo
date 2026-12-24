import { useEffect, useSyncExternalStore } from "react";

import { onLogBatch, recentLogs } from "../api";
import { onGap } from "../api/panel";
import { throttled } from "./attention";
import { bootstrapLogs, logBuffer } from "./logBootstrap";

/** 界面最多留这么多行。 */
export const MAX_LINES = 10_000;

const lines = logBuffer(MAX_LINES);
const watchers = new Set<() => void>();
const notify = () => watchers.forEach((watcher) => watcher());
/**
 * 后端每 100 毫秒来一批。零星几条马上显示；刷屏时每秒画四次，再快也读不过来。
 * The host sends a batch every 100 ms. Sparse lines show at once; a flood repaints four times a second.
 */
const publish = throttled(notify, 250);

let started = false;
/** 头一次有人看日志时才接上、才取历史，不拖慢打开界面。 / Nothing is fetched until logs are looked at. */
function start() {
  if (started) return;
  started = true;
  onGap((gap) => {
    if (gap === "behind") return;
    void recentLogs().then((history) => lines.resume(history) && publish(), () => {});
  });
  void bootstrapLogs(onLogBatch, recentLogs, (batch) => lines.append(batch) && publish(), MAX_LINES);
}

/** 日志。`const lines = logs.useLines()`。 */
export const logs = {
  subscribe(watcher: () => void) {
    watchers.add(watcher);
    return () => {
      watchers.delete(watcher);
    };
  },
  getSnapshot: lines.read,
  clear() {
    lines.clear();
    notify();
  },
  useLines() {
    useEffect(start, []);
    return useSyncExternalStore(logs.subscribe, logs.getSnapshot);
  },
};
