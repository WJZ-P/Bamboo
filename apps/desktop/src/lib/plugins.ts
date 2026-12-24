import type { PluginStateName, PluginView, SkipReasonName } from "../api/bamboo";

/** 没装上的原因，列表里一眼看完的说法；怎么办在 `pluginTrouble.ts`。和 Rust 侧 `SkipReason` 一一对应。 */
export const SKIP_REASONS: Record<SkipReasonName, string> = {
  turnedOff: "你自己停用的",
  manifest: "清单写错了",
  duplicateId: "同一个插件有两份",
  abi: "和现在的 Bamboo 对不上",
  missingLibrary: "不是给这台电脑做的",
  dependency: "缺前置插件",
  cycle: "几个插件互相等着",
  loadFailed: "装到一半自己报错",
};

export const STATE_LABELS: Record<PluginStateName, string> = {
  enabled: "已启用",
  disabled: "出错停了",
  skipped: "没装上",
  ready: "待装载",
};

const isOff = ({ state, reason }: PluginView) => state === "skipped" && reason === "turnedOff";

/** 状态的一句话：没装上的带上原因，自己停用的不算没装上。 */
export function stateSummary(plugin: PluginView) {
  if (isOff(plugin)) return "已停用";
  return plugin.state === "skipped" && plugin.reason
    ? `${STATE_LABELS.skipped}：${SKIP_REASONS[plugin.reason]}`
    : STATE_LABELS[plugin.state];
}

/** 有问题、要醒目标出的插件：没装上的，跑着跑着出错停了的。自己停用的不算。 */
export const isTroubled = (plugin: PluginView) => plugin.state === "disabled" || (plugin.state === "skipped" && !isOff(plugin));

/** 插件叫什么：清单里的名字，坏包没有名字就用文件名。 */
export const nameOf = (plugin: Pick<PluginView, "name" | "id" | "file">) => plugin.name || plugin.id || plugin.file;

/** 重启以后会怎样；没有改动时是 null。 */
export function pendingText({ pending, pendingVersion }: PluginView) {
  switch (pending) {
    case "install": return "重启后装上";
    case "update": return pendingVersion ? `重启后换成 ${pendingVersion}` : "重启后换新";
    case "remove": return "重启后删掉";
    case "on": return "重启后启用";
    case "off": return "重启后停用";
    default: return null;
  }
}

/** 下次开服还装不装它，「启用」开关照这个画。没装上的只要没停用，下次还会再试。 */
export const isWanted = (plugin: PluginView) =>
  plugin.pending === "on" || (plugin.pending !== "off" && plugin.pending !== "remove" && !isOff(plugin));

/** 多出来的一份和读不出 id 的坏包：开关、配置、数据都不是它的，只能删。 */
export const isSpare = ({ reason, id }: PluginView) => !id || reason === "duplicateId" || reason === "manifest";

export type PluginFilter = "all" | "off" | "troubled" | PluginStateName;
export const FILTER_LABELS: Record<PluginFilter, string> = { all: "全部", ...STATE_LABELS, off: "已停用", troubled: "有问题" };

export const commandText = (root: string) => root.startsWith("/") ? root : `/${root}`;

/** 插件爱用、官方也有的名字。照短的打，跑的是官方那条，所以给全名。
 * Names plugins like that the game has too. The short form runs the game's own, so show the full one. */
const TAKEN = new Set(["reload", "help", "list", "msg", "tp", "give", "time", "weather", "kick", "ban", "seed", "spawnpoint"]);
export const typedCommand = (id: string, root: string) => {
  const name = root.replace(/^\//, "");
  return TAKEN.has(name) ? `/${id}:${name}` : `/${name}`;
};

/** All words must match, but they may match different fields. Slash-prefixed words
 * only search registered commands, never examples in the manifest description. */
function matches(plugin: PluginView, terms: string[]) {
  if (!terms.length) return true;
  const loaded = plugin.state === "enabled" || plugin.state === "disabled";
  const commands = loaded ? plugin.commands.flatMap(root => {
    const command = commandText(root);
    return [command, `/${plugin.id}:${command.slice(1)}`];
  }).join("\n").toLowerCase() : "";
  const fields = [
    plugin.id, plugin.name, plugin.file, ...plugin.authors, plugin.description,
    plugin.version && `v${plugin.version}`, plugin.abi && `ABI${plugin.abi}`,
    plugin.datapack, plugin.source.target, plugin.detail, stateSummary(plugin),
    ...(loaded ? [...plugin.permissions, ...plugin.channels, commands] : []),
  ].join("\n").toLowerCase();
  return terms.every(term => (term.startsWith("/") ? commands : fields).includes(term));
}

/** 各状态计数只受搜索词影响，切换状态后仍看得到其它分类有多少条。 */
export function pluginResults(plugins: PluginView[], search: string, filter: PluginFilter) {
  const terms = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const counts: Record<PluginFilter, number> = { all: 0, enabled: 0, disabled: 0, ready: 0, skipped: 0, off: 0, troubled: 0 };
  const visible = plugins.filter(plugin => {
    if (!matches(plugin, terms)) return false;
    counts.all++;
    counts[plugin.state]++;
    if (isOff(plugin)) counts.off++;
    if (isTroubled(plugin)) counts.troubled++;
    return filter === "all" || filter === plugin.state || (filter === "off" && isOff(plugin)) || (filter === "troubled" && isTroubled(plugin));
  });
  return { counts, visible };
}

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
