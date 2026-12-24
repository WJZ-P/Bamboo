import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { logDays, type LogLevel, type LogLine, readLog } from "../../api";
import { createQuery } from "../../state/store";

/** 有哪几天的日志，新的在前。 */
export const days = createQuery(logDays);

const PAGE = 1000;
/** 手里最多留这么多行。往哪边翻就从另一边整页地丢，几百 MB 的一天也只占几万行。 / A window over the day. */
const HELD = 20_000;
/** 筛掉太多时接着往下要，凑够这么多行再给人看。 / Keep asking until this many lines survive the filter. */
const ENOUGH = 200;

/** 一页：后端留下的第 `from` 到 `to` 条，这边再按级别筛一遍。 */
interface Page {
  from: number;
  to: number;
  lines: readonly LogLine[];
}
interface Held {
  pages: readonly Page[];
  more: boolean;
}
const NOTHING: Held = { pages: [], more: true };
const count = (pages: readonly Page[]) => pages.reduce((sum, { lines }) => sum + lines.length, 0);

export type Seek = number | "last";

export interface DayView {
  lines: LogLine[];
  /** 后面还有没读的。 */
  more: boolean;
  loading: boolean;
  error: unknown;
  earlier: () => void;
  later: () => void;
  again: () => void;
  /** 找到了以后，要跳到哪一条。 */
  goTo: { id: number } | null;
  /** 跳到几点，或者这天的最后。在找词时不行。 */
  seek: (to: Seek) => void;
}

const two = (value: number) => String(value).padStart(2, "0");

/**
 * 后端一次只认一个词，按整行原文找，所以「仅错误」也能让它先挑一遍。「警告及以上」是两个词，只能这边筛。
 * The host matches one phrase against the raw line, so it can preselect a single level too.
 */
const phraseOf = (query: string, levels: LogLevel[] | null) =>
  query || (levels?.length === 1 ? ` ${levels[0].toLowerCase()} ` : "");

/** 从 `list` 里新的往旧的找，哪天头一个写着 `query`。 / The newest listed day that mentions it. */
export async function findDay(list: readonly { day: string }[], query: string) {
  for (const { day } of list) {
    if ((await readLog(day, 0, 1, query)).lines.length) return day;
  }
  return null;
}

/** 翻一天的日志。没在翻（`day` 是空的）时什么都不取。 / Pages through one day of the log. */
export function useDay(day: string, query: string, levels: LogLevel[] | null): DayView {
  const phrase = phraseOf(query, levels);
  const [held, setHeld] = useState(NOTHING);
  const [loading, setLoading] = useState(false);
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
    }
    if (mine()) {
      busy.current = false;
      setLoading(false);
    }
  }, []);

  /** 从 `from` 往后要，直到筛剩的够看，或者到头。 */
  const forward = useCallback(async (from: number, mine: () => boolean) => {
    const pages: Page[] = [];
    let more = true;
    let at = from;
    while (more && mine() && count(pages) < ENOUGH) {
      const page = await readLog(day, at, PAGE, phrase);
      const to = at + page.lines.length;
      pages.push({ from: at, to, lines: levels ? page.lines.filter(({ level }) => levels.includes(level)) : page.lines });
      at = to;
      more = page.more && page.lines.length > 0;
    }
    return { pages, more };
  }, [day, phrase, levels]);

  const start = useCallback(() => {
    setHeld(NOTHING);
    void run(async (mine) => {
      const next = await forward(0, mine);
      if (mine()) setHeld(next);
    });
  }, [forward, run]);

  useEffect(() => {
    setGoTo(null);
    setHeld(NOTHING);
    setError(null);
    if (day) start();
    return () => {
      turn.current += 1;
      busy.current = false;
    };
  }, [day, start]);

  const seek = useCallback((to: Seek) => void run(async (mine) => {
    /** `hour` 点头一条是这天的第几条；那一个钟头没有日志时是空的。 */
    const first = async (hour: number) => (await readLog(day, 0, 1, `${day} ${two(hour)}:`)).lines[0]?.id;
    let from: number | undefined;
    const hour = to === "last" ? 23 : to;
    for (let h = hour; to !== "last" && h < 24 && from === undefined && mine(); h += 1) from = await first(h);
    for (let h = hour; h >= 0 && from === undefined && mine(); h -= 1) from = await first(h);
    from ??= 0;
    if (to !== "last") {
      const next = await forward(Math.max(0, from - PAGE / 2), mine);
      if (!mine()) return;
      setHeld(next);
      return setGoTo({ id: from });
    }
    // 从最后那个钟头接着往后翻到头，只留最后几页。 / Walk that hour to its end, keeping the last pages.
    let kept: Page[] = [];
    for (let more = true; more && mine();) {
      const next = await forward(from, mine);
      kept = [...kept, ...next.pages].slice(-4);
      from = kept.at(-1)?.to ?? from;
      more = next.more;
    }
    if (!mine()) return;
    setHeld({ pages: kept, more: false });
    const last = kept.flatMap(({ lines }) => lines).at(-1);
    if (last) setGoTo({ id: last.id });
  }), [day, forward, run]);

  const later = useCallback(() => {
    if (busy.current || !held.more || !held.pages.length || error) return;
    void run(async (mine) => {
      const next = await forward(held.pages[held.pages.length - 1].to, mine);
      if (!mine()) return;
      const pages = [...held.pages, ...next.pages];
      while (pages.length > 1 && count(pages) - pages[0].lines.length >= HELD) pages.shift();
      setHeld({ pages, more: next.more });
    });
  }, [held, error, forward, run]);

  const earlier = useCallback(() => {
    const until = held.pages[0]?.from ?? 0;
    if (busy.current || !until || error) return;
    void run(async (mine) => {
      const found: Page[] = [];
      let to = until;
      while (to > 0 && mine() && count(found) < ENOUGH) {
        const from = Math.max(0, to - PAGE);
        // 行特别长时一页会短，接着要，不能缺中间一截。 / Long lines make short pages; leave no hole.
        const part: LogLine[] = [];
        while (part.length < to - from && mine()) {
          const { lines } = await readLog(day, from + part.length, to - from - part.length, phrase);
          if (!lines.length) break;
          part.push(...lines);
        }
        found.unshift({ from, to, lines: levels ? part.filter(({ level }) => levels.includes(level)) : part });
        to = from;
      }
      if (!mine()) return;
      const pages = [...found, ...held.pages];
      let { more } = held;
      while (pages.length > 1 && count(pages) - pages[pages.length - 1].lines.length >= HELD) {
        pages.pop();
        more = true;
      }
      setHeld({ pages, more });
    });
  }, [held, error, day, phrase, levels, run]);

  const lines = useMemo(() => held.pages.flatMap((page) => page.lines), [held]);
  const again = useCallback(() => (held.pages.length ? setError(null) : start()), [held, start]);
  return { lines, more: held.more, loading, error, earlier, later, again, goTo, seek };
}
