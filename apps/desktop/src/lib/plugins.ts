import type { PluginStateName, PluginView, SkipReasonName, Text } from "../api";
import { L, t } from "../i18n/language.ts";

/** 没装上的原因，几个字说完；怎么办写在插件页的 `trouble.tsx`。和 Rust 侧 `SkipReason` 一一对应。 */
export const SKIP_REASONS: Record<SkipReasonName, Text> = {
  turnedOff: L("停用着", "Turned off"),
  manifest: L("plugin.toml 写错了", "plugin.toml is wrong"),
  duplicateId: L("有好几份", "More than one copy"),
  abi: L("和这个 Bamboo 版本对不上", "Wrong Bamboo version"),
  missingLibrary: L("没有这台机器能用的版本", "Not built for this machine"),
  dependency: L("缺前置插件", "Needs another plugin"),
  cycle: L("互相等着对方", "Waiting on each other"),
  loadFailed: L("装的时候出错了", "Failed while loading"),
};

export const STATE_LABELS: Record<PluginStateName, Text> = {
  enabled: L("在跑", "Running"),
  disabled: L("出错停了", "Stopped by an error"),
  skipped: L("没装上", "Not loaded"),
  ready: L("开服时装上", "Loads at the next start"),
};

/** 状态的一句话：没装上的写原因。 */
export const stateSummary = (plugin: PluginView) =>
  t(plugin.state === "skipped" && plugin.reason ? SKIP_REASONS[plugin.reason] : STATE_LABELS[plugin.state]);

/** 有问题、要醒目标出的插件。 */
export const isTroubled = (plugin: PluginView) => plugin.state === "skipped" || plugin.state === "disabled";

export type PluginFilter = "all" | "troubled" | PluginStateName;

export const commandText = (root: string) => root.startsWith("/") ? root : `/${root}`;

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
    plugin.id, plugin.name, ...plugin.authors, plugin.description,
    plugin.version && `v${plugin.version}`, plugin.abi && `ABI${plugin.abi}`,
    plugin.datapack, plugin.source.target, plugin.detail, stateSummary(plugin),
    ...(loaded ? [...plugin.permissions, ...plugin.channels, commands] : []),
  ].join("\n").toLowerCase();
  return terms.every(term => (term.startsWith("/") ? commands : fields).includes(term));
}

/** 各状态计数只受搜索词影响，切换状态后仍看得到其它分类有多少条。 */
export function pluginResults(plugins: PluginView[], search: string, filter: PluginFilter) {
  const terms = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const counts: Record<PluginFilter, number> = { all: 0, enabled: 0, disabled: 0, ready: 0, skipped: 0, troubled: 0 };
  const visible = plugins.filter(plugin => {
    if (!matches(plugin, terms)) return false;
    counts.all++;
    counts[plugin.state]++;
    if (isTroubled(plugin)) counts.troubled++;
    return filter === "all" || filter === plugin.state || (filter === "troubled" && isTroubled(plugin));
  });
  return { counts, visible };
}

/** 一次多少毫秒，由总耗时（抽样估算的）除出来；还没跑过时是 null。 */
export const averageMs = (nanos: number, calls: number) => (calls ? nanos / calls / 1e6 : null);
