/**
 * 假后端的插件数据：每一种状态和每一种跳过原因都有一个，运行时累计回调和异步任务耗时，
 * 也有登记了通道、带随附数据包的插件。装、停、删在 `plugin-desk.ts`。
 *
 * Demo plugins for the fake backend: one of every state and skip reason, with callback time growing
 * while the server runs. Installing, switching and removing is in `plugin-desk.ts`.
 */

import type { PluginView, PluginsView } from "../api";

const TARGET = "aarch64-apple-darwin";

export const pluginOf = (directory: string, id: string, overrides: Partial<PluginView>): PluginView => ({
  file: overrides.source?.kind === "archive" ? `${id}.zip` : id,
  id,
  name: id,
  version: "1.0.0",
  description: "",
  authors: [],
  dependencies: [],
  abi: "1",
  source: { kind: "directory", path: `${directory}/${id}`, target: null },
  state: "ready",
  reason: null,
  detail: null,
  facts: null,
  targets: [TARGET],
  commands: [],
  permissions: [],
  channels: [],
  datapack: null,
  callbackNanos: 0,
  callbackCalls: 0,
  asyncNanos: 0,
  asyncCalls: 0,
  errors: 0,
  lastError: "",
  msPerTick: 0,
  canReload: false,
  pending: null,
  pendingVersion: null,
  ...overrides,
});

/** 运行着时装上的三个插件各自的回调速度：每秒多少次、每次多少纳秒。 */
const RATES: Record<string, [calls: number, nanos: number]> = {
  greeter: [4, 3_800],
  economy: [26, 21_000],
  shops: [0, 0],
};

let calls = 0;

function plugins(directory: string, running: boolean, generation: number): PluginView[] {
  const live = (id: string, overrides: Partial<PluginView>): PluginView => {
    const [rate, nanos] = RATES[id] ?? [0, 0];
    return pluginOf(directory, id, {
      state: running ? "enabled" : "ready",
      abi: running ? "1.1" : "1",
      callbackCalls: running ? 3 + rate * calls : 0,
      callbackNanos: running ? (3 + rate * calls) * nanos : 0,
      msPerTick: running ? (rate * nanos) / 20 / 1e6 : 0,
      ...overrides,
    });
  };
  return [
    live("greeter", {
      name: "Greeter",
      version: generation > 0 ? `0.1.${generation}` : "0.1.0",
      description: "进服问好，/hello 打招呼，悄悄话不进公屏。",
      authors: ["Bamboo"],
      commands: ["hello"],
      permissions: ["greeter.hello"],
      datapack: "plugin/greeter",
    }),
    live("economy", {
      name: "Coins",
      version: "3.2.1",
      description: "金币余额、转账和排行榜，余额存在玩家的持久数据里。",
      authors: ["Zhuzi", "Bao_Zi"],
      source: { kind: "archive", path: `${directory}/economy.zip`, target: TARGET },
      commands: ["money", "pay", "baltop"],
      permissions: ["economy.pay", "economy.admin"],
      canReload: running,
      channels: ["coins:balance", "coins:sync"],
      datapack: "plugin/economy",
      errors: running ? 3 : 0,
      lastError: running ? "command `pay`: player \"Steve\" is not online (src/pay.rs:88)" : "",
      asyncCalls: running ? 1 + Math.floor(calls / 10) : 0,
      asyncNanos: running ? (1 + Math.floor(calls / 10)) * 1_800_000 : 0,
    }),
    live("shops", {
      name: "Chest Shops",
      version: "0.4.0",
      description: "箱子商店，依赖 economy 记账。",
      authors: ["Miner_Wu"],
      dependencies: [
        { id: "economy", requirement: "^3.0", optional: false },
        { id: "greeter", requirement: "^0.1", optional: true },
        { id: "mail", requirement: "*", optional: true },
      ],
      commands: ["shop"],
      permissions: ["shops.create"],
      ...(running
        ? { state: "disabled" as const, detail: "on_enable panicked", callbackCalls: 2, callbackNanos: 91_000 }
        : {}),
    }),
    pluginOf(directory, "quests", {
      name: "Quests",
      version: "2.0.0",
      description: "每日任务，奖励金币。",
      dependencies: [{ id: "economy", requirement: ">=4", optional: false }],
      state: "skipped",
      reason: "dependency",
      detail: "requires economy >=4",
      facts: { kind: "dependency", needs: [{ id: "economy", requirement: ">=4", installed: "3.2.1", off: false }] },
    }),
    pluginOf(directory, "chat-format", {
      name: "Chat Format",
      dependencies: [{ id: "teams", requirement: "^1", optional: false }],
      state: "skipped",
      reason: "cycle",
      detail: "cyclic plugin dependency",
      facts: { kind: "cycle", ids: ["chat-format", "teams"] },
    }),
    pluginOf(directory, "welcome", {
      name: "Welcome",
      version: "1.2.0",
      description: "进来先看一段话。",
      state: "skipped",
      reason: "turnedOff",
    }),
    pluginOf(directory, "legacy-ranks", {
      name: "Legacy Ranks",
      version: "5.1.0",
      abi: "2",
      state: "skipped",
      reason: "abi",
      detail: "requires ABI major 2, host provides 1",
      facts: { kind: "abi", needs: "2.0", host: "1.1" },
    }),
    pluginOf(directory, "teams", {
      name: "Teams",
      dependencies: [{ id: "chat-format", requirement: "^1", optional: false }],
      state: "skipped",
      reason: "cycle",
      detail: "cyclic plugin dependency",
      facts: { kind: "cycle", ids: ["chat-format", "teams"] },
    }),
    pluginOf(directory, "worldedit-lite", {
      name: "WorldEdit Lite",
      version: "0.9.3",
      source: { kind: "archive", path: `${directory}/worldedit-lite.zip`, target: null },
      state: "skipped",
      reason: "missingLibrary",
      detail: `missing library for ${TARGET}`,
      facts: { kind: "missingLibrary", wanted: TARGET, has: ["x86_64-pc-windows-msvc"] },
      targets: ["x86_64-pc-windows-msvc"],
    }),
    pluginOf(directory, "notes", {
      name: "",
      version: "",
      abi: "",
      state: "skipped",
      reason: "manifest",
      detail: "TOML parse error at line 3, column 8: expected `=`",
      facts: { kind: "manifest", line: 3, key: null },
    }),
  ];
}

/** 每秒调一次，运行着的插件回调次数和耗时往上长。 */
export function tickPlugins() {
  calls += 1;
}

export function pluginsView(
  directory: string,
  running: boolean,
  generation: number,
  count: number,
): PluginsView {
  const list = plugins(directory, running, generation);
  if (count >= 0) {
    const size = Math.min(500, Math.floor(count));
    list.splice(size);
    while (list.length < size) {
      list.push(pluginOf(directory, `plugin-${list.length + 1}`, { state: running ? "enabled" : "ready" }));
    }
  }
  return {
    running,
    devRestart: running && list.some((plugin) => plugin.state === "enabled"),
    directory,
    plugins: list,
    restartNeeded: false,
    trouble: list.filter(({ state, reason }) => state === "disabled" || (state === "skipped" && reason !== "turnedOff")).length,
    strays: count < 0 ? [
      { file: "EssentialsX-2.21.0.jar", why: "bukkit" },
      { file: "daily-gift.wasm", why: "component" },
    ] : [],
  };
}
