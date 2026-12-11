import type { PluginStateName, PluginView, SkipReasonName } from "../api/bamboo";

/** 跳过原因的中文说明，和 Rust 侧 `SkipReason` 一一对应。 */
export const SKIP_REASONS: Record<SkipReasonName, string> = {
  manifest: "清单有错",
  duplicateId: "ID 重复",
  abi: "ABI 版本不符",
  missingLibrary: "缺当前平台的库",
  dependency: "缺依赖",
  cycle: "依赖成环",
  loadFailed: "装载失败",
};

export const STATE_LABELS: Record<PluginStateName, string> = {
  enabled: "已启用",
  disabled: "已禁用",
  skipped: "已跳过",
  ready: "待装载",
};

/** 状态的一句话：跳过的写原因分类，禁用的写「回调出错」。 */
export function stateSummary(plugin: PluginView) {
  if (plugin.state === "skipped" && plugin.reason) {
    return `${STATE_LABELS.skipped}：${SKIP_REASONS[plugin.reason]}`;
  }
  if (plugin.state === "disabled") {
    return `${STATE_LABELS.disabled}：回调出错`;
  }
  return STATE_LABELS[plugin.state];
}

/** 有问题、要醒目标出的插件。 */
export const isTroubled = (plugin: PluginView) => plugin.state === "skipped" || plugin.state === "disabled";

/** 纳秒写成人看的时长：不到 1 毫秒写微秒，不到 1 秒写毫秒。 */
export function formatNanos(nanos: number) {
  if (nanos < 1_000_000) {
    return `${(nanos / 1_000).toFixed(nanos < 10_000 ? 1 : 0)} µs`;
  }
  if (nanos < 1_000_000_000) {
    return `${(nanos / 1_000_000).toFixed(nanos < 10_000_000 ? 2 : 1)} ms`;
  }
  return `${(nanos / 1_000_000_000).toFixed(2)} s`;
}

/** 平均每次回调的耗时（总耗时是抽样估算的）；还没被调过时是「-」。 */
export const averageCallback = (plugin: PluginView) =>
  plugin.callbackCalls === 0 ? "-" : formatNanos(plugin.callbackNanos / plugin.callbackCalls);

/** 平均每个 run_async 任务的耗时；还没跑过时是「-」。 */
export const averageAsync = (plugin: PluginView) =>
  plugin.asyncCalls === 0 ? "-" : formatNanos(plugin.asyncNanos / plugin.asyncCalls);
