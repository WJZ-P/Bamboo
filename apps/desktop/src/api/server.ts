import type { ServerSettings } from "./settings";
import { invoke, listen, native } from "./transport";

/** 服务器在哪一步。哪个窗口按的都一样，后端说了算。 / Decided by the host, not by the window that asked. */
export type ServerState = "stopped" | "starting" | "running" | "stopping";

export interface ServerSnapshot {
  state: ServerState;
  /** 监听地址，例如 `0.0.0.0:25565`。没在运行时是空的。 */
  address: string | null;
  /** 监听所有网卡时，这台机器的局域网地址（带端口）。 */
  lanAddress: string | null;
  startedAtMs: number | null;
  maxPlayers: number | null;
  /**
   * 上一次停得不正常：没存完、出错自己停了、进程被杀掉。下次启动时清掉，关掉界面再打开也还在。
   *
   * How the last run ended badly, kept across restarts of the app and cleared by the next start.
   */
  problem: { kind: "unsaved" | "failed" | "killed"; atMs: number } | null;
  /** 改过、要重启才用得上的设置项。 / Settings saved but not in use until a restart. */
  waiting: (keyof ServerSettings)[];
  /** 已经安排「没人时重启」。 / A restart is set for when nobody is online. */
  restartPlanned: boolean;
  /** 这个界面所在的宿主能做什么，页面看这个，不要自己判断是不是网页面板。 */
  host: HostInfo;
  /** Bamboo 自己的版本，和命令行 `--version` 一样。 */
  bambooVersion: string;
  gameVersion: string;
  protocolVersion: number;
}

export interface HostInfo {
  kind: "app" | "panel";
  os: "windows" | "macos" | "linux";
  /** 能用系统的文件管理器打开目录。 / Can show folders in the system file manager. */
  openFolders: boolean;
  /** 装插件时：能弹系统的选文件窗口，还是要从浏览器上传。 */
  pickFiles: boolean;
}

export const getSnapshot = () => invoke<ServerSnapshot>("get_snapshot");
export const startServer = (settings: ServerSettings) => invoke<ServerSnapshot>("start_server", { settings });
/**
 * 停服，存完盘才回来。正在停的时候再给 `force` 就不等存盘、直接退出，会丢掉没存的东西；
 * 别的窗口同时按了普通的停止不算强制。
 *
 * Stops and returns once the world is saved. `force` while stopping quits without the save and
 * loses what was not written; a plain stop from another window never forces.
 */
export const stopServer = (force = false) => invoke<ServerSnapshot>("stop_server", { force });
/**
 * 停服存盘再开服，全程在后端做完，页面中途关掉也会开回来。`whenEmpty` 是等没人了再重启，
 * 期间可以 {@link cancelRestart}。
 *
 * Save, stop and start again, all on the host. `whenEmpty` waits until nobody is online.
 */
export const restartServer = (settings: ServerSettings, whenEmpty = false) =>
  invoke<ServerSnapshot>("restart_server", { settings, whenEmpty });
export const cancelRestart = () => invoke<ServerSnapshot>("cancel_restart");
/**
 * 插件开发重启：存世界、插件存状态、关服、重新装插件、交回状态，玩家不掉线。
 * 和控制台的 `plugins dev-restart` 同一条路。
 */
export const devRestart = () => invoke<void>("dev_restart");

/** 开始、停下、名单以外的任何变化。 */
export const onServerChanged = (handler: (snapshot: ServerSnapshot) => void) =>
  listen<ServerSnapshot>("bamboo://state", handler);

/** 约每秒一次的实况，要先说在看什么才有。 / Live data that only flows while someone watches. */
export type Topic = "players" | "islands";

/**
 * 说一声正在看什么，每 10 秒说一次；15 秒没说就当走了，标签页崩了、手机切后台都不用善后。
 * `client` 是这个窗口随机的一串，全部窗口取并集。
 *
 * Renew what this window is looking at, every ten seconds. Fifteen seconds of silence ends it,
 * so a crashed tab or a phone in the background needs no cleanup.
 */
export const watch = (client: string, topics: Topic[]) => invoke<void>("watch", { client, topics });

// 下面几个只有桌面端有（`host.openFolders`）。 / Desktop only.

/** 用系统的文件管理器打开 `plugins/`，不存在就先建。 */
export const openPluginsDir = () => native<void>("open_plugins_dir");
/** 用系统的文件管理器打开服务器目录。 */
export const openServerDir = () => native<void>("open_server_dir");
/** 用系统浏览器打开「朋友连不上怎么办」。面板直接放链接。 */
export const openConnectHelp = () => native<void>("open_connect_help");
export const changePluginsDir = (reset: boolean) => native<boolean>("change_plugins_dir", { reset });
