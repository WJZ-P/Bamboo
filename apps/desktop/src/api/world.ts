import type { GameModeName, Place } from "./players";
import { invoke, listen } from "./transport";

export type DifficultyName = "peaceful" | "easy" | "normal" | "hard";
export type Weather = "clear" | "rain" | "thunder";

export interface WorldInfo {
  /** `running` 是实时的；`saved` 是停着时从存档读的；`none` 是还没有世界。 */
  source: "running" | "saved" | "none";
  name: string;
  /** 64 位，JS 的数字装不下，所以是字符串。 */
  seed: string;
  hardcore: boolean;
  day: number;
  /** 0–23999，6000 是正午。 */
  dayTime: number;
  /**
   * 规则或者 `/tick freeze` 让时间停着，没人在线、服务器歇着时是 false。
   * False while a rule, `/tick freeze` or an empty, paused server holds time.
   */
  timeRunning: boolean;
  weather: Weather;
  /** 还有多少刻自己变天；不会自己变时是空的。 */
  weatherLeftTicks: number | null;
  difficulty: DifficultyName;
  difficultyLocked: boolean;
  /** 新来的人用的模式。 */
  defaultMode: GameModeName;
  spawn: Place;
  borders: { dim: string; x: number; z: number; size: number; targetSize: number; leftMs: number }[];
  autosave: boolean;
  lastSavedMs: number | null;
  packs: { id: string; on: boolean }[];
  /** 只有 `running` 时有数。 */
  dims: { id: string; players: number; chunks: number; entities: number; forced: number }[];
  /** 世界文件夹多大、磁盘还剩多少；后台隔一阵算一次。 */
  size: { bytes: number; atMs: number; diskFree: number } | null;
}

/**
 * 停着、存档又读不出来（level.dat 坏了，或者是旧版本的存档）时报错，不说成还没有世界。
 * Fails when a stopped save cannot be read, instead of calling it no world.
 */
export const getWorld = () => invoke<WorldInfo>("world_info");
/**
 * 开着服时变了就推整份；时间自己往前走，每 10 秒对一次表，岛上的区块和实体数也只在那时更新。
 * 开服、停服时不推，跟着 `bamboo://state` 再取一次。
 *
 * The whole thing is pushed when something changes while the server runs. The clock goes on by
 * itself and is set right every ten seconds, which is also when chunk and entity counts update.
 * Starting and stopping push nothing: fetch it again on `bamboo://state`.
 */
export const onWorldChanged = (handler: (world: WorldInfo) => void) => listen<WorldInfo>("bamboo://world", handler);

/**
 * 改世界。都是马上生效、跟着存档走；服务器停着时不能改。难度和默认模式每次开服都照设置来，所以
 * 改它们时一并写进 server.properties。
 *
 * Change the world, in effect at once and kept with the save; not while the server is stopped.
 * Difficulty and default mode come from the settings at every start, so changing them here writes
 * server.properties too.
 */
export type WorldChange =
  | { kind: "time"; to: "day" | "noon" | "night" | "midnight" | number }
  | { kind: "weather"; to: Weather }
  | { kind: "difficulty"; to: DifficultyName }
  | { kind: "defaultMode"; to: GameModeName }
  | { kind: "rule"; id: string; value: boolean | number }
  | { kind: "spawn"; at: Place }
  | { kind: "border"; dim: string; size: number; center: [x: number, z: number]; seconds: number }
  | { kind: "autosave"; on: boolean };

/** 返回改完以后的样子。 */
export const changeWorld = (change: WorldChange) => invoke<WorldInfo>("change_world", { change });

/** 一条游戏规则。类型、缺省、上下限从服务端来，名字和说明在界面的文案里。 */
export interface GameRule {
  /** 例如 `minecraft:keep_inventory`。 */
  id: string;
  /** 官方的七类。 */
  category: "player" | "mobs" | "spawning" | "drops" | "updates" | "chat" | "misc";
  value: boolean | number;
  default: boolean | number;
  min: number | null;
  max: number | null;
}

export const gameRules = () => invoke<GameRule[]>("game_rules");

/** 对大家说一句：聊天栏、屏幕中间的大字，或者物品栏上面那行。`to` 不给就是所有人。 */
export const say = (text: string, place: "chat" | "title" | "bar", to: string[] | null = null) =>
  invoke<{ reached: number }>("say", { text, place, to });

/** 等真正存完才回来。 */
export const saveWorld = () => invoke<{ tookMs: number }>("save_world");
