import {
  cancelRestart,
  getSnapshot,
  onServerChanged,
  restartServer,
  type ServerSnapshot,
  type ServerState,
  startServer,
  stopServer,
} from "../api";
import { settings } from "./settings";
import { createStore, follow } from "./store";

/**
 * 服务器开没开、在哪、能不能重启。开、停、重启都从这里走。
 *
 *     const state = server.use((v) => v.snapshot?.state);
 *     await start();      // 没做成会抛出来，原因用 errorText 显示
 *
 * Whether the server runs, where, and everything that starts or stops it.
 */
export interface ServerView {
  /** 还没读到时是 null。 */
  snapshot: ServerSnapshot | null;
  /** 读不到状态的原因。 */
  error: unknown;
  /** 这个窗口按了重启、还没开回来：中间会经过「没开」，那时别画成停了。 */
  restarting: boolean;
}

export const server = createStore<ServerView>({ snapshot: null, error: null, restarting: false });

const accept = (snapshot: ServerSnapshot) => server.set({ ...server.get(), snapshot, error: null });

export const readServer = follow({
  listen: onServerChanged,
  read: getSnapshot,
  accept,
  failed: (error) => server.set({ ...server.get(), error }),
});

export type Phase = ServerState | "restarting";
/** 现在该画成哪一步；还没读到时是 null。 */
export const phaseOf = ({ snapshot, restarting }: ServerView): Phase | null =>
  snapshot && restarting ? "restarting" : (snapshot?.state ?? null);
export const usePhase = () => server.use(phaseOf);
export const useRunning = () => server.use((view) => view.snapshot?.state === "running");

/** 用存着的设置开服。返回时已经开好了。 */
export async function start() {
  accept(await startServer(await settings.saved()));
}

/** 停服，存完盘才回来。 */
export async function stop() {
  accept(await stopServer());
}

/** 正在停的时候不再等存盘，直接退出：没存的会丢。 / Quits without the save; unsaved work is lost. */
export async function forceStop() {
  accept(await stopServer(true));
}

/** 停服存盘再开。`whenEmpty` 是等没人了再做，只是安排下来，马上返回。 */
export async function restart(whenEmpty = false) {
  const saved = await settings.saved();
  if (whenEmpty) {
    accept(await restartServer(saved, true));
    return;
  }
  server.set({ ...server.get(), restarting: true });
  try {
    accept(await restartServer(saved));
  } finally {
    server.set({ ...server.get(), restarting: false });
  }
}

export async function cancelPlannedRestart() {
  accept(await cancelRestart());
}

/** 换了一步就叫一声（开好了、停稳了）。 / Runs whenever the server moves to another state. */
export function onServerState(handler: (state: ServerState, before: ServerState | null) => void) {
  let last = server.get().snapshot?.state ?? null;
  return server.subscribe(() => {
    const state = server.get().snapshot?.state ?? null;
    if (state && state !== last) {
      const before = last;
      last = state;
      handler(state, before);
    }
  });
}
