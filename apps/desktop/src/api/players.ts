import type { TimelineEvent } from "./timeline";
import { invoke, listen } from "./transport";

export type GameModeName = "survival" | "creative" | "adventure" | "spectator";

/** 世界里的一个地方。 / A place in the world. */
export interface Place {
  dim: string;
  x: number;
  y: number;
  z: number;
}

/** 谁在线。有人进出、改模式、改权限时推，顺序固定。 / Who is online, pushed on change. */
export interface PlayersFrame {
  /**
   * 新的一份总比旧的大，停服、重启、连面板一起重启都是：取来的和推来的，哪份大用哪份。
   *
   * A newer list always has a larger one, even once the server or the whole panel has restarted:
   * of a fetched and a pushed list, take the larger.
   */
  rev: number;
  players: PlayerInfo[];
}

export interface PlayerInfo {
  /** 本次开服里的编号，实况里用它指人，省掉每秒重复发 UUID。 / Stands for the player in live rows. */
  n: number;
  uuid: string;
  name: string;
  mode: GameModeName;
  opLevel: number;
  /** 进到世界里的时刻。 */
  joinedAtMs: number;
}

/** 约每秒一次，只在有人看 `players` 时有。 / About once a second while `players` is watched. */
export interface LivePlayersFrame {
  /**
   * 又有窗口来看时，最近的一帧会原样再推一次，`atMs` 不变。
   * When another window starts watching, the latest frame is pushed again with the same `atMs`.
   *
   * 三秒多没有新的就是整台都没有响应，见 `IslandsFrame.atMs`。
   * More than three seconds without a new one: the whole server is not responding, see
   * `IslandsFrame.atMs`.
   */
  atMs: number;
  /** 对应哪一份名单。名单一定先到，对不上的帧不用。 / The list these rows go with. */
  rev: number;
  /** 行里的维度下标对应的维度名。 */
  dims: string[];
  /**
   * 名单上的人不一定都有：刚进来的等下一帧，正在看末地片尾的人哪儿都不在。
   *
   * Not everyone on the list has a row: whoever has just come in waits for the next frame, and
   * a player watching the end credits is nowhere.
   */
  rows: LivePlayerRow[];
  /** 正在外面跑的岛，数据停在多久以前。 / Islands still running, and how old their rows are. */
  stale: [island: number, ageMs: number][];
}

/**
 * 有窗口来看之前岛就卡住了时，上面的人只知道在哪个区块：`x`、`z` 是区块中间，`y` 和后面四个是
 * null，`flags` 是 0。五个 null 一起来，看 `y` 就够了。
 *
 * When an island got stuck before any window looked, only the chunk of whoever is on it is known:
 * `x` and `z` are its middle, `y` and the four after `z` are null and `flags` is 0. The five are
 * null together, so looking at `y` is enough.
 */
export type LivePlayerRow = [
  n: number,
  dim: number,
  x: number,
  y: number | null,
  z: number,
  health: number | null,
  maxHealth: number | null,
  food: number | null,
  level: number | null,
  pingMs: number,
  island: number,
  /** 1 在睡觉，2 死了等重生。 / 1 asleep, 2 dead. */
  flags: number,
];

export const getPlayers = () => invoke<PlayersFrame>("players");
export const onPlayersChanged = (handler: (frame: PlayersFrame) => void) =>
  listen<PlayersFrame>("bamboo://players", handler);
export const onLivePlayers = (handler: (frame: LivePlayersFrame) => void) =>
  listen<LivePlayersFrame>("bamboo://live-players", handler);

/** 来过的人（包括在线的）。 / Everyone who has been here, online or not. */
export interface KnownPlayer {
  uuid: string;
  name: string;
  online: boolean;
  /** 最后一次存档的时刻；在线的人是现在。 */
  lastSeenMs: number | null;
  /** 大事记里第一次出现的时刻；大事记之前就来过的是空的。 */
  firstSeenMs: number | null;
  opLevel: number;
  whitelisted: boolean;
  banned: boolean;
}

/** 按最后一次来排，最近的在前；`query` 是名字的一部分。 */
export const knownPlayers = (query: string, cursor: string | null, limit = 50) =>
  invoke<{ players: KnownPlayer[]; next: string | null; total: number }>("known_players", { query, cursor, limit });

export interface PlayerDetail extends KnownPlayer {
  playedMs: number;
  deaths: number;
  mobKills: number;
  playerKills: number;
  advancements: { done: number; total: number } | null;
  /** 下线时在哪。在线的人看实况。 */
  lastPlace: Place | null;
  /** 重生点（床、重生锚）。 */
  respawn: Place | null;
  ban: BanDetail | null;
  /** 和这个人有关的最近十件事。 */
  recent: TimelineEvent[];
}

export const playerDetail = (uuid: string) => invoke<PlayerDetail>("player_detail", { uuid });

/** 一格里的物品。 / What is in one slot. */
export interface InventoryItem {
  /** 注册名，如 `minecraft:diamond_sword`。 / The registry name. */
  id: string;
  count: number;
  /**
   * 游戏里鼠标指着时显示的名字，纯文字。没改过名的是官方英文名（药水带效果："Potion of Healing"），
   * 要中文的话照 `id` 自己换。
   *
   * The name shown when hovered in the game, as plain text. Unless renamed it is the official
   * English one, with the effect for potions ("Potion of Healing").
   */
  name: string;
  /** 名字是玩家或者命令起的。 / The name was given by a player or a command. */
  renamed: boolean;
  /** 附魔；附魔书上的也在这里。没有就是空的。 / Enchantments, those stored in a book included. */
  enchantments: { id: string; level: number }[];
  /** 还剩多少耐久。不会坏的东西是 null；没用过的 `left` 等于 `max`。 / `null` if it cannot wear out. */
  durability: { left: number; max: number } | null;
}

/** 空格子不列。 / Empty slots are left out. */
export interface InventorySlot extends InventoryItem {
  /** 背包：0–8 快捷栏，9–35 背包从左上到右下。末影箱：0–26。 / Hotbar 0–8, then 9–35; ender chest 0–26. */
  slot: number;
}

export interface PlayerInventory {
  uuid: string;
  /**
   * `live`：在线，就是现在的样子。`save`：最后一次存盘的样子；在线的人所在的岛卡住了、一时拿不到
   * 时也是它，看 `atMs` 是多久以前。
   *
   * `live` is right now. `save` is as last saved, which is also used for someone online whose
   * island is stuck; `atMs` says how old it is.
   */
  source: "live" | "save";
  /** 这份是什么时刻的；存档读不出来时是 null。 / When it looked like this; `null` if unreadable. */
  atMs: number | null;
  /** 手里拿的是快捷栏第几格，0–8。 / The selected hotbar slot. */
  selected: number;
  equipment: {
    head: InventoryItem | null;
    chest: InventoryItem | null;
    legs: InventoryItem | null;
    feet: InventoryItem | null;
    offhand: InventoryItem | null;
  };
  /** 按格子排好。 / In slot order. */
  items: InventorySlot[];
  enderChest: InventorySlot[];
  /** 有几件东西读不出来、没列在上面。 / How many items could not be read and are missing above. */
  unreadable: number;
  /**
   * 存档文件坏了。上面是再前一份存档的样子；那份也读不出来时 `atMs` 是 null，格子全空。
   *
   * The save file is damaged. The above comes from the save before it, or is empty with a null
   * `atMs` when that cannot be read either.
   */
  damaged: boolean;
}

/** 一个人身上和末影箱里有什么，只看不改。没来过的人报错。 / What a player carries. Read only. */
export const playerInventory = (uuid: string) => invoke<PlayerInventory>("player_inventory", { uuid });

export type PlayerAction =
  | { kind: "message"; text: string }
  | { kind: "kick"; reason: string }
  | { kind: "ban"; reason: string; untilMs: number | null; withIp: boolean }
  | { kind: "mode"; to: GameModeName }
  | { kind: "teleport"; to: { player: string } | { place: Place } | "spawn" };

/** 对在线的几个人做一件事。对不上在线的人进 `failed`，不整批失败。 */
export const playerAction = (uuids: string[], action: PlayerAction) =>
  invoke<{ done: string[]; failed: { uuid: string; why: "offline" | "protected" | "noPlace" }[] }>("player_action", {
    uuids,
    action,
  });

/** 四份管理名单。名单里的人不一定在线。 / The admin lists. */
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

/**
 * 改一处名单，不在线的人也能改。加人给 `id` 或 `name`；移除给 `id`，IP 封禁给 `ip`。
 * `enabled` 只对白名单：开关整份名单。
 */
export type RosterChange =
  | {
      list: "operators" | "whitelist" | "bans" | "ipBans";
      add: boolean;
      id?: string;
      name?: string;
      ip?: string;
      reason?: string;
      /** 封到什么时候，不给就是永久。 */
      untilMs?: number;
    }
  | { list: "whitelist"; enabled: boolean };

/** 看名单；给了 `change` 就先改这一条。服务器停着时只能看。 */
export const getRosters = (change?: RosterChange) => invoke<Rosters>("rosters", { change: change ?? null });
