import type { LagCause, LagPlace, LagSpot } from "./performance";
import { invoke, listen } from "./transport";

/** 谁做的。`app` 是桌面窗口，`panel` 是网页面板，`auto` 是服务器自己（自动备份、没人时重启）。 */
export type Who =
  | { kind: "app" }
  | { kind: "panel" }
  | { kind: "console" }
  | { kind: "auto" }
  | { kind: "player"; uuid: string; name: string };

/**
 * 发生过的一件大事，跨重启留着。只给数据，句子由界面按语言拼。
 *
 * Something worth remembering, kept across restarts. Data only; the UI words it.
 */
export type TimelineEvent = { id: number; atMs: number } & (
  | { kind: "started"; tookMs: number; by: Who }
  | { kind: "stopped"; by: Who; ranMs: number }
  /** 不正常地没了。下次开服时补记的只知道最后活着的时刻。 */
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
  | {
      kind: "refused";
      uuid: string | null;
      name: string | null;
      reason: "whitelist" | "banned" | "full" | "version" | "auth" | "duplicate" | "other";
      detail: string | null;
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
  | { kind: "backup"; ok: boolean; auto: boolean; name: string | null; bytes: number; error: string | null }
  | { kind: "restored"; name: string; keptAs: string | null; by: Who }
  /** `what` 是设置项、游戏规则或世界项的名字。 */
  | { kind: "changed"; by: Who; area: "settings" | "rule" | "world"; what: string; from: string; to: string }
  | { kind: "roster"; by: Who; list: "operators" | "whitelist" | "bans" | "ipBans"; add: boolean; name: string }
  | {
      kind: "plugin";
      by: Who;
      id: string;
      what: "installed" | "updated" | "removed" | "on" | "off" | "failed";
      detail: string | null;
    }
  | { kind: "said"; by: Who; text: string }
);

export type TimelineKind = TimelineEvent["kind"];

/** 新的在前。`before` 是上一页最后一条的 id。 */
export const getTimeline = (before: number | null = null, limit = 50, kinds: TimelineKind[] | null = null) =>
  invoke<{ events: TimelineEvent[]; more: boolean }>("timeline", { before, limit, kinds });
/** 同一个 id 再来一次就是改了，例如卡顿结束了。 */
export const onTimelineEvent = (handler: (event: TimelineEvent) => void) =>
  listen<TimelineEvent>("bamboo://event", handler);
