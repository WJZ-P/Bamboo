import { useEffect } from "react";

import { type KnownPlayer, knownPlayers } from "../../api";
import { rosters } from "../../state/lists";
import { players } from "../../state/players";
import { createStore } from "../../state/store";

/**
 * 来过的人，滚到底再取下一页。放在组件外面：换到别的标签再回来，还是刚才那么长。
 *
 * Everyone who has been here, a page at a time. Kept outside React so that coming back finds the same list.
 */
interface KnownView {
  query: string;
  list: readonly KnownPlayer[];
  next: string | null;
  /** 还没取到时是 null。 */
  total: number | null;
  error: unknown;
}

const PAGE = 100;
/** 几个人接连进出时，隔这么久才重取一次。 */
const LULL_MS = 2000;

export const known = createStore<KnownView>({ query: "", list: [], next: null, total: null, error: null });
let turn = 0;
let reading = false;

/** 从头取，取到和手里一样多为止，正在往下翻的不会跳回去。 / From the top, as far as it had got. */
async function read(query: string, atLeast: number) {
  const mine = ++turn;
  reading = true;
  try {
    const list: KnownPlayer[] = [];
    let next: string | null = null;
    let total = 0;
    do {
      const page: Awaited<ReturnType<typeof knownPlayers>> = await knownPlayers(query, next, PAGE);
      if (mine !== turn) return;
      list.push(...page.players);
      next = page.next;
      if (list.length === page.players.length) total = page.total;
    } while (next && list.length < atLeast);
    known.set({ query, list, next, total, error: null });
  } catch (error) {
    if (mine === turn) known.set({ ...known.get(), query, error });
  } finally {
    if (mine === turn) reading = false;
  }
}

export const readKnown = () => read(known.get().query, known.get().list.length);

/** 往下翻。正在取的时候再叫没有用。 */
export async function olderKnown() {
  const { query, next, list } = known.get();
  if (!next || reading) return;
  const mine = ++turn;
  reading = true;
  try {
    const page = await knownPlayers(query, next, PAGE);
    if (mine !== turn) return;
    const seen = new Set(list.map(({ uuid }) => uuid));
    known.set({ ...known.get(), list: [...list, ...page.players.filter(({ uuid }) => !seen.has(uuid))], next: page.next, error: null });
  } catch (error) {
    if (mine === turn) known.set({ ...known.get(), error });
  } finally {
    if (mine === turn) reading = false;
  }
}

/** 名单开着时用：按名字找，有人进出、名单改了就再取。 */
export function useKnown(query: string) {
  const wanted = query.trim();
  useEffect(() => {
    const timer = window.setTimeout(() => void read(wanted, wanted === known.get().query ? known.get().list.length : 0), wanted ? 180 : 0);
    return () => window.clearTimeout(timer);
  }, [wanted]);
  useEffect(() => {
    let timer = 0;
    const later = () => {
      timer ||= window.setTimeout(() => {
        timer = 0;
        void readKnown();
      }, LULL_MS);
    };
    const seen = { rev: players.get().rev, lists: rosters.get().value };
    const stops = [
      players.subscribe(() => players.get().rev !== seen.rev && later()),
      rosters.subscribe(() => rosters.get().value !== seen.lists && later()),
    ];
    return () => {
      window.clearTimeout(timer);
      stops.forEach((stop) => stop());
    };
  }, []);
  return known.use((view) => view);
}
