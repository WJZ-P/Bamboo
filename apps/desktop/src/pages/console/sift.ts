import type { LogLevel, LogLine } from "../../api";
import { firstFrom } from "./wrap.ts";

/** 哪几种行。 / Which lines a tab shows. */
export type Tab = "all" | "chat" | "door" | "bad";

/**
 * 是什么行只看是哪段代码写的，不看写了什么：那些话会变，插件也能改。
 *
 * What a line is comes from the code that wrote it, never from its words, which change and which
 * plugins may rewrite.
 */
export const CHAT = "mc_bamboo_game::chat";
const COMMAND = /^mc_bamboo_(?:game::)?command\b/;
const CONSOLE = /^(?:mc_)?bamboo_desktop::(?:console|controller)$/;
export const isChat = (line: LogLine) => line.target === CHAT;
/** 界面里发出去的命令，记日志时前面有个 `> `。 */
export const isSent = (line: LogLine) => CONSOLE.test(line.target) && line.message.startsWith("> ");
export const isReply = (line: LogLine) => COMMAND.test(line.target);

const BAD: readonly LogLevel[] = ["WARN", "ERROR"];

export interface Sieve {
  tab: Tab;
  /** 已经转成小写。 */
  query: string;
  /** 只看哪段代码写的。 */
  source: string;
}
/** 要不要这一行；全要时是 null，省得一行行问。 */
export function sieve({ tab, query, source }: Sieve): ((line: LogLine) => boolean) | null {
  if (tab === "all" && !query && !source) return null;
  return (line) =>
    (tab !== "chat" || isChat(line)) && (tab !== "bad" || BAD.includes(line.level)) &&
    (!source || line.target === source) && (!query || line.message.toLowerCase().includes(query));
}

export interface Sifted {
  /** 现在画的。 */
  shown: readonly LogLine[];
  /** 没筛过的那一份，往上翻时留着它。 */
  held: readonly LogLine[];
  /** 往上翻着的时候又来了几条。 */
  fresh: number;
}

/**
 * 从实时日志里筛。每来一批只看新的那几行；`paused` 是往上翻时手里那份，日志自己滚掉旧的也不动它。
 * 返回的函数在没变化时给回同一个对象，可以直接交给 `useSyncExternalStore`。
 *
 * Filters the live log, looking only at new lines. `paused` holds what is being read even after the
 * live buffer drops it.
 */
export function sifter(read: () => readonly LogLine[], keep: ((line: LogLine) => boolean) | null, paused: readonly LogLine[] | null) {
  let seen: readonly LogLine[] | null = null;
  let now: Sifted = { shown: [], held: [], fresh: 0 };
  const sift = (lines: readonly LogLine[]) => (keep ? lines.filter(keep) : lines);
  return (): Sifted => {
    const live = read();
    if (live === seen) return now;
    const last = seen?.at(-1)?.id ?? paused?.at(-1)?.id;
    const added = last === undefined ? live : live.slice(firstFrom(live, last + 1));
    if (paused) {
      const fresh = now.fresh + sift(added).length;
      if (!seen) now = { shown: sift(paused), held: paused, fresh };
      else if (fresh !== now.fresh) now = { ...now, fresh };
    } else if (!keep || !seen || !live.length) {
      now = { shown: sift(live), held: live, fresh: 0 };
    } else {
      const more = added.filter(keep);
      const gone = firstFrom(now.shown, live[0].id);
      now = { shown: gone || more.length ? [...now.shown.slice(gone), ...more] : now.shown, held: live, fresh: 0 };
    }
    seen = live;
    return now;
  };
}
