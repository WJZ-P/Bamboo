import { invoke as nativeInvoke } from "@tauri-apps/api/core";
import { listen as nativeListen, type UnlistenFn } from "@tauri-apps/api/event";

import { isPanel, request, subscribe } from "./panel";

/** 界面的请求，桌面窗口和网页面板都是 `src-tauri/src/api.rs` 那一份。 */
const invoke: typeof request = isPanel ? request : (method, args) => nativeInvoke("api", { request: { method, args } });
const listen = isPanel ? subscribe : nativeListen;

/** 这些类型和 Rust 侧 `src-tauri` 里序列化的结构一一对应。 */
export interface PlayerView {
  name: string;
  uuid: string;
}

export interface ServerSnapshot {
  running: boolean;
  address: string | null;
  /** 监听所有网卡时，这台机器的局域网地址（带端口）。 */
  lanAddress: string | null;
  startedAtMs: number | null;
  maxPlayers: number | null;
  players: PlayerView[];
  /** 上一次停得不正常：没存完，或者出错自己停了。下次启动时清掉。 */
  problem: "unsaved" | "failed" | null;
  /** Bamboo 自己的版本，和命令行 `--version` 一样。 */
  bambooVersion: string;
  gameVersion: string;
  protocolVersion: number;
}

/** 从代理接收玩家信息的方式。 */
export type Forwarding = "off" | "legacy" | "modern";

/** 新建世界用的世界预设，和官方 `level-type` 的四个注册名一一对应。 */
export type WorldType = "normal" | "flat" | "largeBiomes" | "amplified";

/** 官方 `gamemode` / `difficulty` 的名字。 */
export type GameModeName = "survival" | "creative" | "adventure" | "spectator";
export type DifficultyName = "peaceful" | "easy" | "normal" | "hard";

/**
 * 日志级别，和 `bamboo.toml` 的 `log_level` 一一对应。
 *
 * A log level, matching `log_level` in `bamboo.toml`.
 */
export type LogLevelName = "error" | "warn" | "info" | "debug" | "trace";

/** 服务端的全部可调选项。字段和 `src-tauri` 的 `ServerSettings` 一一对应。 */
export interface ServerSettings {
  /** 服务器目录，只读展示；APP 和命令行版共用这里的两个配置文件。 */
  serverDirectory: string;
  host: string;
  port: number;
  levelName: string;
  motd: string;
  maxPlayers: number;
  viewDistance: number;
  /** 每次开服都盖过存档里的默认模式；来过的玩家仍用自己存档里的模式。 */
  gameMode: GameModeName;
  /** 玩家每次进服都换回默认游戏模式。 */
  forceGameMode: boolean;
  /** 每次开服都盖过存档和 /difficulty 设的难度。 */
  difficulty: DifficultyName;
  /** 只对新建的世界生效。 */
  hardcore: boolean;
  /** 开服时开不开白名单。开服期间 /whitelist on|off 也会改写文件里的这一项。 */
  whiteList: boolean;
  /** 出生点保护半径（格），0 = 不保护。 */
  spawnProtection: number;
  allowFlight: boolean;
  /** 模拟距离（区块）。 */
  simulationDistance: number;
  /** 挂机多少分钟踢出，0 = 不踢。/setidletimeout 也会改写这一项。 */
  playerIdleTimeout: number;
  prePlayTimeoutSeconds: number;
  maxPrePlayConnections: number;
  keepAliveSeconds: number;
  compressionThreshold: number;
  onlineMode: boolean;
  preventProxyConnections: boolean;
  enforceSecureProfile: boolean;
  forwarding: Forwarding;
  forwardingSecret: string;
  /** 世界生成种子，空串表示新建世界时随机取一个。只对新建的世界生效。 */
  levelSeed: string;
  /** 新建世界的世界类型。已有存档按存档里的类型继续生成。 */
  levelType: WorldType;
  /** 新建世界要不要生成结构。 */
  generateStructures: boolean;
  /** 超平坦预设的 JSON 原文，只在 levelType 是 flat 时生效。 */
  generatorSettings: string;
  /** 实体并行线程数：0 = 自动（按 CPU 核数），1 = 不并行，2 以上 = 线程数。 */
  entityThreads: number;
  /** 每只生物每刻最多被推挤几次，0 = 不限（和官方一样）。 */
  maxEntityCollisions: number;
  /** 生物降频距离（格），0 = 不降频。 */
  mobThrottleDistance: number;
  /** 生物休眠距离（格），0 = 不休眠。 */
  mobSleepDistance: number;
  /** 区块生成线程数，0 = 自动。 */
  chunkWorkerThreads: number;
  /** 自然刷怪按玩家算上限。 */
  spawnPerPlayerCap: boolean;
  /** 自动备份间隔（小时），0 = 不自动备份。 */
  backupIntervalHours: number;
  /** 最多留几份自动备份。 */
  backupKeep: number;
  /**
   * 控制台（终端和这个界面）和 logs/latest.log 的日志级别，写进 bamboo.toml 的 log_level；
   * RUST_LOG 环境变量优先。
   *
   * The console (terminal and this UI) and logs/latest.log level, written to
   * log_level in bamboo.toml; the RUST_LOG environment variable takes priority.
   */
  logLevel: LogLevelName;
}

export type LogLevel = "ERROR" | "WARN" | "INFO" | "DEBUG" | "TRACE";

export interface LogLine {
  id: number;
  timestampMs: number;
  level: LogLevel;
  target: string;
  message: string;
}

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
  /** 只有最新的一条带着；开服约半分钟后才有。 */
  lag?: LagReport | null;
}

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

interface Counted {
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

/** 插件状态：已启用、因回调出错被禁用、被跳过，或者没运行时扫描到的「启动时会装」。 */
export type PluginStateName = "enabled" | "disabled" | "skipped" | "ready";

/** 跳过的原因分类，和 Rust 侧 `SkipReason` 一一对应。 */
export type SkipReasonName =
  | "manifest"
  | "duplicateId"
  | "abi"
  | "missingLibrary"
  | "dependency"
  | "cycle"
  | "loadFailed";

export interface PluginSourceView {
  kind: "directory" | "archive";
  path: string;
  /** zip 包里选中的目标三元组；散装目录没有。 */
  target: string | null;
}

/** 一个插件。字段和 `src-tauri` 的 `PluginView` 一一对应。 */
export interface PluginView {
  id: string;
  name: string;
  version: string;
  description: string;
  authors: string[];
  /** 清单声明的版本范围，不代表当前已装版本匹配。 */
  dependencies: { id: string; requirement: string; optional: boolean }[];
  /** 装上的插件是「主.小」，否则是清单写的主版本；读不出来时为空。 */
  abi: string;
  source: PluginSourceView;
  state: PluginStateName;
  /** 只有被跳过的插件有。 */
  reason: SkipReasonName | null;
  /** 被跳过或被禁用的具体说明（英文原文）。 */
  detail: string | null;
  commands: string[];
  permissions: string[];
  /** 登记的插件消息通道。 */
  channels: string[];
  /** 随插件的数据包 id（`plugin/<id>`）；没有时是 null。 */
  datapack: string | null;
  /** 回调累计耗时的估算（纳秒，不含嵌套进别的插件的时间，不含 run_async 任务）：每种回调每 32 次抽一次计时，乘 32。 */
  callbackNanos: number;
  /** 回调次数（不含 run_async 任务），精确值。 */
  callbackCalls: number;
  /** run_async 任务的耗时估算，抽样同上。 */
  asyncNanos: number;
  /** run_async 任务的次数，精确值。 */
  asyncCalls: number;
}

export interface PluginsView {
  /** 服务器在运行：列表是装载结果；否则是只读扫描，不装载。 */
  running: boolean;
  /** 这次运行能做开发重启（装上了至少一个插件）。 */
  devRestart: boolean;
  /** `plugins/` 目录。 */
  directory: string;
  plugins: PluginView[];
}

/** 四份管理名单。名单里的人不一定在线。 */
export interface Rosters {
  whitelistOn: boolean;
  operators: { id: string; name: string; level: number }[];
  whitelist: { id: string; name: string }[];
  bans: ({ id: string; name: string } & BanDetail)[];
  ipBans: ({ ip: string } & BanDetail)[];
}

export interface BanDetail {
  reason: string | null;
  /** 空的是永久封禁。 */
  expiresAtMs: number | null;
  source: string;
}

/** 加人给 `id`（在线的）或 `name`；移除给 `id`，IP 封禁给 `ip`。 */
export interface RosterChange {
  list: "operators" | "whitelist" | "bans" | "ipBans";
  add: boolean;
  id?: string;
  name?: string;
  ip?: string;
  reason?: string;
}

/** 看名单；给了 `change` 就先改这一条。服务器停着时只能看。 */
export const getRosters = (change?: RosterChange) => invoke<Rosters>("rosters", { change: change ?? null });

export const getSnapshot = () => invoke<ServerSnapshot>("get_snapshot");
export const startServer = (settings: ServerSettings) =>
  invoke<ServerSnapshot>("start_server", { settings });
/** 停服存盘再开服，全程在后端做完，页面中途关掉也会开回来。 */
export const restartServer = (settings: ServerSettings) =>
  invoke<ServerSnapshot>("restart_server", { settings });
export const stopServer = () => invoke<ServerSnapshot>("stop_server");
/**
 * 把一行命令交给服务器控制台执行，权限和命令行版的终端一样（4 级）。开头的 `/` 可有可无。
 * 命令的输出走日志；服务器没在运行时报错。
 *
 * Run one line as a server console command, with the same permission (level 4) as the
 * CLI terminal. A leading `/` is optional. Output arrives through the log.
 */
export const sendCommand = (command: string) => invoke<void>("send_command", { command });
/** 插件列表：运行时是装载结果，没运行时只读扫描 `plugins/`。 */
export const listPlugins = () => invoke<PluginsView>("list_plugins");
export interface BackupInfo {
  name: string;
  world: string;
  size: number;
  createdAtMs: number;
}

/** The host selects the world from saved settings. The browser supplies no file paths. */
export const listBackups = () => invoke<BackupInfo[]>("list_backups");
export const createBackup = (world: string) => invoke<BackupInfo>("create_backup", { world });
export interface BackupCheck {
  files: number;
  uncompressedBytes: number;
}
export const verifyBackup = (name: string) => invoke<BackupCheck>("verify_backup", { name });
export interface RestoreInfo {
  /** 换上备份的世界，就是设置里的世界名字。 */
  world: string;
  /** 备份时的世界名字。 */
  source: string;
  /** 原来的世界改成了这个文件夹名；原来没有世界时为空。 */
  kept: string | null;
  files: number;
  uncompressedBytes: number;
}
/** 用备份换掉现在的世界，旧世界改名留着。`world` 是确认时看到的世界名字，对不上就不动。 */
export const restoreBackup = (name: string, world: string) =>
  invoke<RestoreInfo>("restore_backup", { name, world });
/**
 * 插件开发重启：存世界、插件存状态、关服、重新装插件、交回状态，和控制台的
 * `plugins dev-restart` 同一条路。只限开发用。
 */
export const devRestart = () => invoke<void>("dev_restart");
/** 用系统的文件管理器打开 `plugins/`，不存在就先建。 */
export const openPluginsDir = () => nativeInvoke<void>("open_plugins_dir");
/** 用系统的文件管理器打开服务器目录。只有桌面端有，面板的服务器不在浏览器这台电脑上。 */
export const openServerDir = () => nativeInvoke<void>("open_server_dir");
/** 用系统浏览器打开「朋友连不上怎么办」。只有桌面端用，面板直接放链接。 */
export const openConnectHelp = () => nativeInvoke<void>("open_connect_help");
export const changePluginsDir = (reset: boolean) => nativeInvoke<boolean>("change_plugins_dir", { reset });
export const loadSettings = () => invoke<ServerSettings>("load_settings");
/** 内容写坏、读不了的配置文件的名字；没坏时是空的。 */
export const damagedSettings = () => invoke<string[]>("damaged_settings");
/** 把写坏的配置文件改名留底，写出默认的，返回留底的文件名。 */
export const resetSettings = () => invoke<string[]>("reset_settings");
/** 只读地看一眼配置文件现在的内容，不写回、不打启动日志。 */
export const currentSettings = () => invoke<ServerSettings>("current_settings");
export interface SettingsResult {
  saved: boolean;
  settings: ServerSettings;
}

export const saveSettings = (settings: ServerSettings, expected: ServerSettings) =>
  invoke<SettingsResult>("save_settings", { settings, expected });
export const defaultSettings = () => invoke<ServerSettings>("default_settings");
export const recentLogs = () => invoke<LogLine[]>("recent_logs");
export const recentMetrics = () => invoke<MetricsSample[]>("recent_metrics");

export const onStateChanged = (handler: (snapshot: ServerSnapshot) => void): Promise<UnlistenFn> =>
  listen<ServerSnapshot>("bamboo://state", (event) => handler(event.payload));

export const onPlayersChanged = (handler: (players: PlayerView[]) => void): Promise<UnlistenFn> =>
  listen<PlayerView[]>("bamboo://players", (event) => handler(event.payload));

export const onLogBatch = (handler: (lines: LogLine[]) => void): Promise<UnlistenFn> =>
  listen<LogLine[]>("bamboo://log", (event) => handler(event.payload));

export const onMetrics = (handler: (sample: MetricsSample) => void): Promise<UnlistenFn> =>
  listen<MetricsSample>("bamboo://metrics", (event) => handler(event.payload));
