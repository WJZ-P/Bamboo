import type { GameModeName } from "./players";
import { invoke } from "./transport";
import type { DifficultyName } from "./world";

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
  /**
   * 朋友连接用的地址（域名或公网 IP，可以带端口），空的就用局域网地址。只给界面显示和复制，不影响监听。
   * 写进 bamboo.toml 的 public_address。
   */
  publicAddress: string;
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

export const loadSettings = () => invoke<ServerSettings>("load_settings");
/** 只读地看一眼配置文件现在的内容，不写回、不打启动日志。 */
export const currentSettings = () => invoke<ServerSettings>("current_settings");
/** 出厂设置：显示每一项的默认值，也用来恢复默认。 */
export const defaultSettings = () => invoke<ServerSettings>("default_settings");
/** 内容写坏、读不了的配置文件的名字；没坏时是空的。 */
export const damagedSettings = () => invoke<string[]>("damaged_settings");
/**
 * `server.properties` 里手写的注释，一行一条。界面保存时整份重写，注释会没掉，所以存之前给人看一眼。
 * The handwritten comments of `server.properties`. A save rewrites the file and drops them.
 */
export const settingsNotes = () => invoke<string[]>("settings_notes");
/** 把写坏的配置文件改名留底，写出默认的，返回留底的文件名。 */
export const resetSettings = () => invoke<string[]>("reset_settings");

export interface SettingsResult {
  /** 没存：别处改过同样的项，`settings` 是文件现在的内容。 */
  saved: boolean;
  settings: ServerSettings;
  /** 开着服时已经用上的，和要等重启的。 */
  applied: (keyof ServerSettings)[];
  waiting: (keyof ServerSettings)[];
}

/** `expected` 是改之前看到的内容，对不上就不存。 */
export const saveSettings = (settings: ServerSettings, expected: ServerSettings) =>
  invoke<SettingsResult>("save_settings", { settings, expected });
