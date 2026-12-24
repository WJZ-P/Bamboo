import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { logDays, type LogLine, readLog } from "../../api";
import { createQuery } from "../../state/store";
import { CHAT, type Sieve, sieve } from "./sift";

/** 有哪几天的日志，新的在前。 */
export const days = createQuery(logDays);

const PAGE = 1000;
/** 手里最多留这么多页。往哪边翻就从另一边丢，几百 MB 的一天也只占几万行。 / A window over the day. */
const PAGES = 20;

/**
 * 后端一次只认一个词，按整行原文找，所以能用它挑来源和级别。剩下的条件在这边再筛一遍。
 *
 * The host matches one phrase against the raw line, so it can pick a source or a level too. Whatever
 * is left is filtered here.
 */
function phrase({ tab, query, source }: Sieve) {
  if (query) return query;
  if (source) return ` ${source}: `;
  if (tab === "chat") return ` ${CHAT}: `;
  // 出错和警告是两个词，后端一次只能找一个；旧日志里的「报错」只列出错。
  return tab === "bad" ? " error " : "";
}

interface Window {
  lines: readonly LogLine[];
  /** 手里这一段是第几条到第几条（只数后端留下的）。 */
  from: number;
  to: number;
  more: boolean;
}
const NOTHING: Window = { lines: [], from: 0, to: 0, more: true };

export interface DayView {
  lines: readonly LogLine[];
  loading: boolean;
  error: unknown;
  /** 正在找几点那一段。 */
  seeking: boolean;
  earlier: () => void;
  later: () => void;
  again: () => void;
  /** 找到了以后，要跳到哪一条。 */
  goTo: { id: number } | null;
  /** 跳到几点；`last` 是这天的最后。 */
  seek: (to: { hour: number } | { at: number } | "last") => void;
}

const two = (value: number) => String(value).padStart(2, "0");

/** 翻一天的日志。没在翻（`day` 是空的）时什么都不取。 / Pages through one day of the log. */
export function useDay(day: string, by: Sieve, at: number | null): DayView {
  const { tab, query, source } = by;
  const words = phrase(by);
  const [held, setHeld] = useState(NOTHING);
  const [loading, setLoading] = useState(false);
  const [seeking, setSeeking] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [goTo, setGoTo] = useState<DayView["goTo"]>(null);
  /** 换了一天、换了词，正在路上的回答就不要了。 / Answers to an older question are dropped. */
  const turn = useRef(0);
  const busy = useRef(false);

  const run = useCallback(async (work: (mine: () => boolean) => Promise<void>) => {
    const own = ++turn.current;
    const mine = () => own === turn.current;
    busy.current = true;
    setLoading(true);
    setError(null);
    try {
      await work(mine);
    } catch (reason) {
      if (mine()) setError(reason);
    } finally {
      if (mine()) {
        busy.current = false;
        setLoading(false);
        setSeeking(false);
      }
    }
  }, []);

  const start = useCallback(() => {
    setHeld(NOTHING);
    void run(async (mine) => {
      const { lines, more } = await readLog(day, 0, PAGE, words);
      if (mine()) setHeld({ lines, from: 0, to: lines.length, more });
    });
  }, [day, words, run]);

  const seek = useCallback<DayView["seek"]>((to) => {
    setSeeking(true);
    void run(async (mine) => {
      const first = async (stamp: string) => (await readLog(day, 0, 1, `${day} ${stamp}`)).lines[0];
      /** 从 `hour` 点起往后找，头一个有日志的钟头从哪条开始。 */
      const after = async (hour: number) => {
        for (let h = hour; h < 24 && mine(); h += 1) {
          const line = await first(`${two(h)}:`);
          if (line) return line.id;
        }
        return null;
      };
      const before = async (hour: number) => {
        for (let h = hour; h >= 0 && mine(); h -= 1) {
          const line = await first(`${two(h)}:`);
          if (line) return line.id;
        }
        return 0;
      };
      let from: number;
      let target: number | null = null;
      if (to === "last") {
        from = await before(23);
        // 从最后那个钟头接着往后翻到头，只留最后两页。 / Walk that hour to its end, keeping two pages.
        let kept: LogLine[] = [];
        for (let more = true; more && mine();) {
          const page = await readLog(day, from, PAGE);
          kept = [...kept.slice(-PAGE), ...page.lines];
          from += page.lines.length;
          more = page.more && page.lines.length > 0;
        }
        if (!mine()) return;
        setHeld({ lines: kept, from: from - kept.length, to: from, more: false });
        if (kept.length) setGoTo({ id: kept[kept.length - 1].id });
        return;
      }
      if ("hour" in to) {
        from = (await after(to.hour)) ?? (await before(to.hour));
        target = from;
      } else {
        const when = new Date(to.at);
        const minute = await first(`${two(when.getHours())}:${two(when.getMinutes())}:`);
        from = minute ? minute.id : await before(when.getHours());
      }
      const start = Math.max(0, from - PAGE / 2);
      const { lines, more } = await readLog(day, start, PAGE);
      if (!mine()) return;
      setHeld({ lines, from: start, to: start + lines.length, more });
      target ??= ("at" in to ? lines.find((line) => line.timestampMs >= to.at)?.id : undefined) ?? from;
      setGoTo({ id: target });
    });
  }, [day, run]);

  const first = useRef(at);
  useEffect(() => {
    setGoTo(null);
    if (!day) {
      turn.current += 1;
      setHeld(NOTHING);
      return;
    }
    // 地址里带着时刻，头一次直接翻到那里。 / The address may name a moment.
    if (first.current !== null && !words) seek({ at: first.current });
    else start();
    first.current = null;
    return () => {
      turn.current += 1;
    };
  }, [day, words, start, seek]);

  const later = useCallback(() => {
    if (busy.current || !held.more || !day || error) return;
    void run(async (mine) => {
      const page = await readLog(day, held.to, PAGE, words);
      if (!mine()) return;
      const lines = [...held.lines, ...page.lines];
      const drop = Math.max(0, lines.length - PAGE * PAGES);
      setHeld({ lines: drop ? lines.slice(drop) : lines, from: held.from + drop, to: held.to + page.lines.length, more: page.more && page.lines.length > 0 });
    });
  }, [held, day, words, error, run]);

  const earlier = useCallback(() => {
    if (busy.current || !held.from || !day || error) return;
    void run(async (mine) => {
      const from = Math.max(0, held.from - PAGE);
      const page: LogLine[] = [];
      // 行特别长时一页会短，接着要，不能缺中间一截。 / Long lines make short pages; leave no hole.
      while (page.length < held.from - from) {
        const { lines } = await readLog(day, from + page.length, held.from - from - page.length, words);
        if (!mine()) return;
        if (!lines.length) break;
        page.push(...lines);
      }
      const lines = [...page, ...held.lines];
      const drop = Math.max(0, lines.length - PAGE * PAGES);
      setHeld({ lines: drop ? lines.slice(0, -drop) : lines, from, to: held.to - drop, more: held.more || drop > 0 });
    });
  }, [held, day, words, error, run]);

  const lines = useMemo(() => {
    const keep = sieve({ tab, query, source });
    return keep ? held.lines.filter(keep) : held.lines;
  }, [held.lines, tab, query, source]);

  const again = useCallback(() => (held.lines.length ? setError(null) : start()), [held.lines.length, start]);
  return { lines, loading, error, seeking, earlier, later, again, goTo, seek };
}

/** 那天当地的零点。 / Local midnight of `2026-12-23`. */
export const dayStart = (day: string) => new Date(`${day}T00:00:00`).getTime();
export const dayOf = (at: number) => {
  const date = new Date(at);
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
};
