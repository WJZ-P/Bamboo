import type { LagCause, LagPlace, LagSpot } from "./performance";
import type { Text } from "./text";
import { invoke, listen } from "./transport";

/**
 * 谁做的。`app` 是桌面窗口，`panel` 是网页面板，`console` 是控制台（含远程控制台），`auto` 是
 * 服务器自己（自动备份、没人时重启），`system` 是系统信号（关机、服务管理器停的、终端里的 Ctrl+C）。
 */
export type Who =
  | { kind: "app" }
  | { kind: "panel" }
  | { kind: "console" }
  | { kind: "auto" }
  | { kind: "system" }
  | { kind: "player"; uuid: string; name: string };

/**
 * 发生过的一件大事，跨重启留着。只给数据，句子由界面按语言拼。
 *
 * Something worth remembering, kept across restarts. Data only; the UI words it.
 */
export type TimelineEvent = { id: number; atMs: number } & (
  | { kind: "started"; tookMs: number; by: Who }
  | { kind: "stopped"; by: Who; ranMs: number }
  /** 不正常地没了。下次打开时补记的只知道最后活着的时刻，`atMs` 也是那一刻。 */
  | {
      kind: "crashed";
      lastAliveMs: number;
      reason: "killed" | "error" | "watchdog" | "unsaved";
      report: string | null;
      online: string[];
    }
  | { kind: "joined"; uuid: string; name: string; first: boolean }
  | {
      kind: "left";
      uuid: string;
      name: string;
      stayedMs: number;
      reason: "quit" | "kicked" | "timeout" | "error" | "shutdown";
      detail: string | null;
    }
  /**
   * `detail` 看 `reason`：`banned` 是封禁的理由；`version` 是对方客户端的协议号；`auth` 是
   * `unverified_username`（验证服务器不认）、`authservers_down`（连不上验证服务器）或空（问他要正版
   * 登录时他断开了，多半没有正版账号）；`other` 是玩家看到的那句英文，空的是读条时自己断开的。
   * `name` 空的是版本不对（那时还没报名字），或者太多了没有逐个记的，只在 `times` 里数。
   */
  | {
      kind: "refused";
      uuid: string | null;
      name: string | null;
      reason: "whitelist" | "banned" | "full" | "version" | "auth" | "duplicate" | "other";
      detail: string | null;
      /** 接连试了几次；只有一次时没有。 / Attempts in a row, absent when there was one. */
      times?: number;
    }
  /** 一直在卡时 `endedAtMs` 是空的；结束了用同一个 id 再推一次。 */
  | {
      kind: "lag";
      endedAtMs: number | null;
      place: LagPlace;
      cause: LagCause;
      spot: LagSpot | null;
      worstMs: number;
    }
  | { kind: "hitch"; ms: number; place: LagPlace }
  | { kind: "islandDead"; dim: string; x: number; z: number; players: string[]; report: string | null }
  /** `error` 在早先写下的行里是一句中文。 / Older lines keep one Chinese sentence as `error`. */
  | { kind: "backup"; ok: boolean; auto: boolean; name: string | null; bytes: number; error: Text | string | null }
  | { kind: "restored"; name: string; keptAs: string | null; by: Who }
  /**
   * `what` 是设置项（`ServerSettings` 的字段名）、游戏规则（完整的 id）或世界项的名字，`from`、`to` 是
   * 值的原文。世界项有 `time`（0–23999）、`weather`、`difficulty`、`defaultMode`、`autosave`、
   * `spawn`（`维度 x y z`）和 `border`（`维度 边长 中心x 中心z`）。转发密钥只说改了，`from`、`to` 都空着。
   *
   * `what` names a setting (a field of `ServerSettings`), a game rule (its full id) or something
   * of the world, with `from` and `to` as plain values. Of the world there are `time` (0–23999),
   * `weather`, `difficulty`, `defaultMode`, `autosave`, `spawn` (`dimension x y z`) and `border`
   * (`dimension width centre-x centre-z`). For the forwarding secret `from` and `to` stay empty.
   */
  | { kind: "changed"; by: Who; area: "settings" | "rule" | "world"; what: string; from: string; to: string }
  | { kind: "roster"; by: Who; list: "operators" | "whitelist" | "bans" | "ipBans"; add: boolean; name: string }
  /**
   * `plugin` 是插件的 id。`detail`：装和删是版本，换是 `旧 → 新`，`failed` 是没装上或停用的原因（英文原文）。
   * `plugin` is its id. `detail` is the version, `old → new` for an update, or why it `failed`.
   */
  | {
      kind: "plugin";
      by: Who;
      plugin: string;
      what: "installed" | "updated" | "removed" | "on" | "off" | "failed";
      detail: string | null;
    }
  /** 对某几个人的悄悄话写成 `→ 名字, 名字: 话`。 / Private messages read `→ name, name: words`. */
  | { kind: "said"; by: Who; text: string }
);

export type TimelineKind = TimelineEvent["kind"];

/** 新的在前。`before` 是上一页最后一条的 id。 */
export const getTimeline = (before: number | null = null, limit = 50, kinds: TimelineKind[] | null = null) =>
  invoke<{ events: TimelineEvent[]; more: boolean }>("timeline", { before, limit, kinds });
/** 同一个 id 再来一次就是改了，例如卡顿结束了。 */
export const onTimelineEvent = (handler: (event: TimelineEvent) => void) =>
  listen<TimelineEvent>("bamboo://event", handler);
