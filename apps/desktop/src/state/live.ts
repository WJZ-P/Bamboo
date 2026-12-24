import { useEffect } from "react";

import { type IslandsFrame, type LivePlayersFrame, onIslands, onLivePlayers, onServerChanged, type Topic, watch } from "../api";
import { link } from "../api/panel";
import { attention } from "./attention";
import { type IslandNow, type Living, mergeIslands, mergeRows } from "./frames";
import { players } from "./players";
import { createStore } from "./store";

/**
 * 每秒一帧的实况：每个人在哪、血量、延迟，每个岛忙不忙。只有有人看时后端才采，所以用到它们的页面先说一声：
 *
 *     useWatch("players", "islands");
 *     const him = living.use((v) => v.byN.get(n));          // 只有他变了才重画
 *     const island = islands.use((v) => v.byId.get(id));
 *     const quiet = useQuiet();                             // 三秒多没有新的：写「没有新数据」
 *
 * What changes every second. The backend only samples it while someone watches, so a page that uses
 * it says so with `useWatch`.
 */
export interface LivingView {
  /** 后端的时刻；同一帧可能来两次，画曲线按它去重。 */
  atMs: number;
  byN: ReadonlyMap<number, Living>;
  /** 岛还在外面跑，上面的人停在多少毫秒以前。过了两三秒再画淡。 */
  stale: ReadonlyMap<number, number>;
}

export interface IslandsView {
  atMs: number;
  /** 一刻的上限毫秒。 */
  budgetMs: number;
  threads: number;
  byId: ReadonlyMap<number, IslandNow>;
}

const NOBODY: LivingView = { atMs: 0, byN: new Map(), stale: new Map() };
const NOWHERE: IslandsView = { atMs: 0, budgetMs: 50, threads: 0, byId: new Map() };

export const living = createStore(NOBODY);
export const islands = createStore(NOWHERE);

/** 有几处在看。 / How many places watch each topic. */
const watching: Record<Topic, number> = { players: 0, islands: 0 };
/** 认这个窗口的一串。不用 `randomUUID`：经 http 的反向代理打开时没有它。 */
const client = Array.from(crypto.getRandomValues(new Uint32Array(3)), (part) => part.toString(36)).join("");
const RENEW_MS = 10_000;
/** 每秒都该有一帧；这么久没有，就是整台都没有响应。 */
const QUIET_MS = 3_500;

const quiet = createStore(false);
let heardAt = 0;
let asking = false;
let renewing = 0;
let running = false;
let checking = 0;

/** 说一声现在在看什么，看不见时不说，后端 15 秒后自己停。 */
function renew() {
  window.clearTimeout(renewing);
  const topics = (Object.keys(watching) as Topic[]).filter((topic) => watching[topic]);
  const wanted = topics.length > 0 && attention.getSnapshot().visible;
  if (wanted !== asking) {
    asking = wanted;
    heardAt = performance.now();
    window.clearInterval(checking);
    if (wanted) checking = window.setInterval(check, 500);
    else quiet.set(false);
    if (!wanted && !topics.length) void watch(client, []).catch(() => {});
  }
  if (!wanted) return;
  void watch(client, topics).catch(() => {});
  renewing = window.setTimeout(renew, RENEW_MS);
}

function check() {
  // 没开着、断着线的时候没有是应该的。 / Nothing is expected while stopped or disconnected.
  if (!running || !link.getSnapshot()) heardAt = performance.now();
  quiet.set(performance.now() - heardAt > QUIET_MS);
}

function heard() {
  heardAt = performance.now();
  quiet.set(false);
}

/** 这个组件开着时要实况。 / Keeps the topics flowing while the component is on screen. */
export function useWatch(...topics: Topic[]) {
  const wanted = topics.join();
  useEffect(() => {
    const mine = wanted.split(",") as Topic[];
    mine.forEach((topic) => (watching[topic] += 1));
    // 切页时旧的先走、新的后来，合成一次说。 / A page change drops one and adds another: say it once.
    queueMicrotask(renew);
    return () => {
      mine.forEach((topic) => (watching[topic] -= 1));
      queueMicrotask(renew);
    };
  }, [wanted]);
}

/** 三秒多没有新的一帧：手里的都是旧的，画上「没有新数据」。 */
export const useQuiet = () => quiet.use((value) => value);

function acceptPlayers(frame: LivePlayersFrame) {
  heard();
  // 名单一定先到，对不上的是换名单那一下的旧帧。 / The list always comes first; a mismatch is an old frame.
  if (frame.rev !== players.get().rev) return;
  living.set({ atMs: frame.atMs, byN: mergeRows(living.get().byN, frame), stale: new Map(frame.stale) });
}

function acceptIslands(frame: IslandsFrame) {
  heard();
  const { atMs, budgetMs, threads } = frame;
  islands.set({ atMs, budgetMs, threads, byId: mergeIslands(islands.get().byId, frame) });
}

/** `on` 是界面打开时服务器开没开。 */
export function startLive(on: Promise<boolean>) {
  void on.then((value) => { running ||= value; }, () => {});
  void onLivePlayers(acceptPlayers);
  void onIslands(acceptIslands);
  attention.subscribe(renew);
  // 断线又连上：后端早当这个窗口走了。 / Back online: the host has long forgotten this window.
  link.subscribe(renew);
  void onServerChanged(({ state }) => {
    running = state === "running";
    if (running) return;
    living.set(NOBODY);
    islands.set(NOWHERE);
  });
  // 有人走了、下一帧还没到：别留着他。 / Someone left before the next frame.
  players.subscribe(() => {
    const { byN } = players.get();
    const now = living.get();
    if ([...now.byN.keys()].every((n) => byN.has(n))) return;
    living.set({ ...now, byN: new Map([...now.byN].filter(([n]) => byN.has(n))) });
  });
}
