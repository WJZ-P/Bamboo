import { useEffect, useState, useSyncExternalStore } from "react";

import { changeWorld, gameRules, getWorld, onWorldChanged, type WorldChange, type WorldInfo } from "../api";
import { attention } from "./attention";
import { worldClock } from "./frames";
import { createQuery, createStore, follow } from "./store";

/**
 * 世界：名字、时间、天气、难度、边界、多大。停着时是从存档里读的，`info.source` 说得清。
 *
 *     const weather = world.use((v) => v.info?.weather);
 *     const { day, dayTime } = useWorldClock() ?? {};
 *     await alterWorld({ kind: "weather", to: "clear" });
 *     const { value: list } = rules.useAnswer();
 *
 * The world, live or read from the save while stopped.
 */
export interface WorldView {
  info: WorldInfo | null;
  /** 停着而存档读不出来（坏了、是旧版本的）时有，要给人看：这时别开服，先从备份恢复。 */
  error: unknown;
  /** 什么时候对的表，`performance.now()`。 */
  heardAt: number;
}

export const world = createStore<WorldView>({ info: null, error: null, heardAt: 0 });

const accept = (info: WorldInfo) => world.set({ info, error: null, heardAt: performance.now() });

export const readWorld = follow({
  listen: onWorldChanged,
  read: getWorld,
  accept,
  failed: (error) => world.set({ ...world.get(), info: null, error }),
});

/** 游戏规则。改一条用 {@link alterWorld}。 */
export const rules = createQuery(gameRules);

/** 改世界，马上生效。没做成会抛出原因。 */
export async function alterWorld(change: WorldChange) {
  accept(await changeWorld(change));
  if (change.kind === "rule") await rules.refresh();
}

/** 现在是第几天、几刻，时间在走时每秒跟着走。还不知道时是 null。 */
export function useWorldClock() {
  const view = world.use((value) => value);
  const { visible } = useSyncExternalStore(attention.subscribe, attention.getSnapshot);
  const [, turn] = useState(0);
  const running = view.info?.timeRunning ?? false;
  useEffect(() => {
    if (!running || !visible) return;
    const timer = window.setInterval(() => turn((count) => count + 1), 1000);
    return () => window.clearInterval(timer);
  }, [running, visible]);
  return view.info && worldClock(view.info, performance.now() - view.heardAt);
}
