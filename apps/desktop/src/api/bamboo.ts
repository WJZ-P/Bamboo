import type { UnlistenFn } from "@tauri-apps/api/event";

import {
  type LagReport,
  type MetricsSample as Sample,
  type PlayerInfo,
  type PlayersFrame,
  getLag,
  getPlayers,
  onLag,
  onMetrics as onSample,
  onPlayersChanged as onFrame,
  onServerChanged,
  recentMetrics as recentSamples,
  runCommand,
  type ServerSettings,
  type ServerSnapshot as Snapshot,
} from "./index";
import * as server from "./server";

/**
 * 总览、控制台、设置这几页用的样子：在线的人跟着状态一起给，卡顿报告跟着采样一起给。请求本身都在这个
 * 文件夹的别的文件里，和后端一一对应，这里只把它们拼到一起。
 *
 * What the older pages work with: players come along with the state and the lag report along with the
 * samples. The requests themselves are in the other files of this folder; this only joins them.
 */
export {
  changePluginsDir,
  type Counted,
  currentSettings,
  damagedSettings,
  defaultSettings,
  type DifficultyName,
  devRestart,
  type Forwarding,
  type GameModeName,
  getRosters,
  type LagCause,
  type LagCost,
  type LagDetail,
  type LagPlace,
  type LagReport,
  type LagSpot,
  listPlugins,
  loadSettings,
  type LogLevel,
  type LogLevelName,
  type LogLine,
  onLogBatch,
  openConnectHelp,
  openPluginsDir,
  openServerDir,
  type BanDetail,
  type PluginSourceView,
  type PluginStateName,
  type PluginsView,
  type PluginView,
  recentLogs,
  resetSettings,
  type RosterChange,
  type Rosters,
  saveSettings,
  type ServerSettings,
  type SettingsResult,
  type SkipReasonName,
  type TickMetrics,
  type WorldType,
} from "./index";

export type PlayerView = Pick<PlayerInfo, "name" | "uuid">;

export interface ServerSnapshot extends Omit<Snapshot, "problem"> {
  /** 世界还开着：正在停、还没存完时也算。 / Still true while it is stopping. */
  running: boolean;
  players: PlayerView[];
  /** 上一次停得不正常：没存完、出错自己停了、进程被杀掉。下次启动时清掉。 */
  problem: "unsaved" | "failed" | "killed" | null;
}

/** 名单和状态分两路来，编号大的才是新的。 / The list travels apart from the state; the larger `rev` is newer. */
let list: PlayersFrame = { rev: 0, players: [] };
const take = (frame: PlayersFrame) => {
  if (frame.rev >= list.rev) list = frame;
  return list.players;
};

function join(snapshot: Snapshot): ServerSnapshot {
  const running = snapshot.state === "running" || snapshot.state === "stopping";
  return { ...snapshot, running, players: running ? list.players : [], problem: snapshot.problem?.kind ?? null };
}

export const getSnapshot = async () => {
  const [snapshot, frame] = await Promise.all([server.getSnapshot(), getPlayers()]);
  take(frame);
  return join(snapshot);
};
export const startServer = async (settings: ServerSettings) => join(await server.startServer(settings));
/** 停服存盘再开服，全程在后端做完，页面中途关掉也会开回来。 */
export const restartServer = async (settings: ServerSettings) => join(await server.restartServer(settings));
/** `force` 只在正在停的时候有用：不等存盘，直接退出。 */
export const stopServer = async (force = false) => join(await server.stopServer(force));
/**
 * 把一行命令交给服务器控制台执行，权限和命令行版的终端一样（4 级）。开头的 `/` 可有可无。
 * 命令的输出走日志；服务器没在运行时报错。
 */
export const sendCommand = async (command: string) => void (await runCommand(command));

export const onStateChanged = (handler: (snapshot: ServerSnapshot) => void): Promise<UnlistenFn> =>
  onServerChanged((snapshot) => handler(join(snapshot)));
export const onPlayersChanged = (handler: (players: PlayerView[]) => void): Promise<UnlistenFn> =>
  onFrame((frame) => handler(take(frame)));

/** 一次性能采样，每秒一次。CPU 都按整机算，0 到 100；内存是字节。 */
export interface MetricsSample extends Sample {
  /** 只有最新的一条带着；开服约半分钟后才有。 */
  lag?: LagReport | null;
}

/** 卡顿报告变了才推，贴到之后的每一条采样上。 / Pushed on change only, so it is kept for the next samples. */
let lag: LagReport | null = null;
let followed: Promise<unknown> | null = null;
const followLag = () => (followed ??= (async () => {
  let pushed = false;
  await onLag((report) => {
    pushed = true;
    lag = report;
  });
  const report = await getLag().catch(() => null);
  if (!pushed) lag = report;
})());

export const recentMetrics = async (): Promise<MetricsSample[]> => {
  const [samples] = await Promise.all([recentSamples(), followLag()]);
  return samples.map((sample, index) => (index === samples.length - 1 ? { ...sample, lag } : sample));
};
export const onMetrics = (handler: (sample: MetricsSample) => void): Promise<UnlistenFn> => {
  void followLag();
  return onSample((sample) => handler({ ...sample, lag }));
};
