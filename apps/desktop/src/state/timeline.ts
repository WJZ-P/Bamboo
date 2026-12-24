import { useEffect } from "react";

import { getTimeline, onTimelineEvent, type TimelineEvent, type TimelineKind } from "../api";
import { createStore, type Store } from "./store";

/**
 * 发生过的事，新的在前。
 *
 *     const events = timeline.use((v) => v.events);        // 全部，一直跟着
 *     const lags = timelineOf("lag", "hitch");              // 只要这几种，往前翻是单独翻的
 *     lags.useOpen();
 *     await lags.older();
 *
 * What has happened, newest first. `timelineOf` follows some kinds only, with paging of its own.
 */
export interface TimelineView {
  events: readonly TimelineEvent[];
  /** 还有更早的。 */
  more: boolean;
  loading: boolean;
  /** 头一页还没来，或者没取成。 */
  ready: boolean;
  error: unknown;
}

export interface Timeline extends Store<TimelineView> {
  /** 组件里用：打开时取头一页。 */
  useOpen(): void;
  older(): Promise<void>;
  refresh(): Promise<void>;
}

const PAGE = 50;
/** 一直开着的窗口不会越攒越多；翻过旧的就不丢。 */
const KEEP = 200;

/** 同一个编号再来就是改了（卡顿结束、又试了一次）。 / The same id again is an update. */
export function mergeEvents(
  before: readonly TimelineEvent[],
  fresh: readonly TimelineEvent[],
): readonly TimelineEvent[] {
  const all = new Map(before.map((event) => [event.id, event]));
  for (const event of fresh) all.set(event.id, event);
  return [...all.values()].sort((a, b) => b.id - a.id);
}

const open = new Set<{ kinds: TimelineKind[] | null; add: (event: TimelineEvent) => void; refresh: () => void }>();

function create(kinds: TimelineKind[] | null): Timeline {
  const store = createStore<TimelineView>({ events: [], more: false, loading: false, ready: false, error: null });
  const change = (part: Partial<TimelineView>) => store.set({ ...store.get(), ...part });
  let paged = false;
  let joined = false;
  const refresh = async () => {
    change({ loading: true });
    try {
      const { events, more } = await getTimeline(null, PAGE, kinds);
      const { events: before } = store.get();
      // 断开的时候发生得太多，和手里的接不上：旧的不要了。 / Too much was missed to join up.
      const apart = more && before.length > 0 && events[events.length - 1].id > before[0].id;
      change(
        apart || !before.length
          ? { events: mergeEvents([], events), more, ready: true, error: null }
          : { events: mergeEvents(before, events), ready: true, error: null },
      );
      if (apart) paged = false;
    } catch (error) {
      change({ error });
    } finally {
      change({ loading: false });
    }
  };
  const join = () => {
    if (joined) return;
    joined = true;
    open.add({
      kinds,
      refresh,
      add(event) {
        const events = mergeEvents(store.get().events, [event]);
        change(paged || events.length <= KEEP ? { events } : { events: events.slice(0, KEEP), more: true });
      },
    });
    void refresh();
  };
  return {
    ...store,
    refresh: async () => {
      if (joined) await refresh();
      else join();
    },
    useOpen: () => useEffect(join, []),
    async older() {
      const { events, more, loading } = store.get();
      if (!more || loading) return;
      paged = true;
      change({ loading: true });
      try {
        const page = await getTimeline(events.at(-1)?.id ?? null, PAGE, kinds);
        change({ events: mergeEvents(page.events, store.get().events), more: page.more, error: null });
      } catch (error) {
        change({ error });
      } finally {
        change({ loading: false });
      }
    },
  };
}

export const timeline = create(null);

const filtered = new Map<string, Timeline>();
export function timelineOf(...kinds: TimelineKind[]) {
  const key = kinds.join();
  let found = filtered.get(key);
  if (!found) filtered.set(key, (found = create(kinds)));
  return found;
}

const watchers = new Set<(event: TimelineEvent, again: boolean) => void>();
/** 刚发生了一件事。`again` 是同一件事的更新。 */
export function onEvent(handler: (event: TimelineEvent, again: boolean) => void) {
  watchers.add(handler);
  return () => {
    watchers.delete(handler);
  };
}

export async function startTimeline() {
  await onTimelineEvent((event) => {
    const again = timeline.get().events.some(({ id }) => id === event.id);
    open.forEach(({ kinds, add }) => {
      if (!kinds || kinds.includes(event.kind)) add(event);
    });
    watchers.forEach((watcher) => watcher(event, again));
  });
  await timeline.refresh();
}

export const refreshTimelines = () => open.forEach(({ refresh }) => refresh());
