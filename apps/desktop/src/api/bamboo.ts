import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** 这些类型和 Rust 侧 `src-tauri` 里序列化的结构一一对应。 */
export interface PlayerView {
  name: string;
  uuid: string;
}

export interface ServerSnapshot {
  running: boolean;
  address: string | null;
  startedAtMs: number | null;
  maxPlayers: number | null;
  players: PlayerView[];
  gameVersion: string;
  protocolVersion: number;
}

/** 从代理接收玩家信息的方式。 */
export type Forwarding = "off" | "legacy" | "modern";

/** 新建世界用的世界预设，和官方 `level-type` 的四个注册名一一对应。 */
export type WorldType = "normal" | "flat" | "largeBiomes" | "amplified";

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
}

export const getSnapshot = () => invoke<ServerSnapshot>("get_snapshot");
export const startServer = (settings: ServerSettings) =>
  invoke<ServerSnapshot>("start_server", { settings });
export const stopServer = () => invoke<ServerSnapshot>("stop_server");
/**
 * 把一行命令交给服务器控制台执行，权限和命令行版的终端一样（4 级）。开头的 `/` 可有可无。
 * 命令的输出走日志；服务器没在运行时报错。
 *
 * Run one line as a server console command, with the same permission (level 4) as the
 * CLI terminal. A leading `/` is optional. Output arrives through the log.
 */
export const sendCommand = (command: string) => invoke<void>("send_command", { command });
export const loadSettings = () => invoke<ServerSettings>("load_settings");
export const saveSettings = (settings: ServerSettings) =>
  invoke<void>("save_settings", { settings });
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
