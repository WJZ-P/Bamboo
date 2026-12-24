import { type LogLine, onLogBatch, recentLogs } from "../api/bamboo";
import { isPanel, type Resync, subscribe } from "../api/panel";
import { throttled } from "./attention";
import { bootstrapLogs, logBuffer } from "./logBootstrap";

/** 界面最多留这么多行；列表是虚拟滚动的，行数多不影响渲染。 */
export const MAX_LINES = 10_000;

const lines = logBuffer(MAX_LINES);
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());
/**
 * 后端每 100 毫秒来一批。零星几条（比如命令的回显）立刻显示；刷屏时每秒画四次，
 * 再快也读不过来，白白重排。
 * The host sends a batch every 100 ms. Sparse lines show at once; a flood repaints four
 * times a second, which is already faster than anyone reads.
 */
const publish = throttled(notify, 250);

function append(batch: LogLine[]) {
  if (lines.append(batch)) publish();
}

/**
 * 日志放在 React 之外，只有显示日志的组件会订阅。
 * 日志是高频数据，放进顶层 state 会让整棵组件树跟着重渲染。
 */
export const logStore = {
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  getSnapshot: lines.read,
  clear() {
    lines.clear();
    notify();
  },
};

/** 应用启动时调用一次：先接上实时日志，再补齐历史日志。 */
export async function startLogStream() {
  if (isPanel) {
    await subscribe<Resync>("bamboo://resync", ({ payload }) => {
      if (lines.resume(payload.logs)) publish();
    });
  }
  await bootstrapLogs(onLogBatch, recentLogs, append, MAX_LINES);
}
