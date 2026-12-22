import type { LogLine, MetricsSample, ServerSnapshot } from "./bamboo";

// The development preview keeps its local mock. A packaged browser build talks only to its own host.
export const isPanel = import.meta.env.PROD && !("__TAURI_INTERNALS__" in window);

const FIRST_RETRY_MS = 1000;
const MAX_RETRY_MS = 10_000;
/** 连不上时别一直挂着；连上以后性能采样每秒一条，这么久没动静就是断了（休眠、隧道卡死）。 */
const OPEN_TIMEOUT_MS = 10_000;
const SILENCE_MS = 15_000;

let key = "";
let used = false;
let connected = true;
const events = new EventTarget();
const watchers = new Set<() => void>();
/** 提前结束重连之间的等待。 */
let wake = () => {};

window.addEventListener("online", () => wake());
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) wake();
});

/** 和面板的连接。断了会自己重连，界面、草稿和日志都留着。 / The page survives a lost stream. */
export const link = {
  subscribe(watcher: () => void) {
    watchers.add(watcher);
    return () => {
      watchers.delete(watcher);
    };
  },
  getSnapshot: () => connected,
  retry: () => wake(),
};

function report(value: boolean) {
  if (connected !== value) {
    connected = value;
    watchers.forEach((watcher) => watcher());
  }
}

/** Check a log message before export without handing the panel credential to the UI. */
export function containsPanelToken(message: string) {
  return key.length > 0 && message.includes(key);
}

function post(path: string, body?: string, signal?: AbortSignal) {
  return fetch(path, {
    method: "POST",
    mode: "same-origin",
    redirect: "error",
    cache: "no-store",
    headers: { Authorization: "Bearer " + key, "Content-Type": "application/json" },
    body,
    signal,
  });
}

export async function request<T>(method: string, args?: object): Promise<T> {
  const response = await post("/api", JSON.stringify({ method, args })).catch(() => {
    throw new Error("和面板的连接断了，没有收到结果。重新连上后请核对一下状态。");
  });
  if (response.status === 401) throw new Error("面板令牌无效，请检查后重试。");
  if (!response.ok) throw new Error((await response.text()) || "面板暂时不可用");
  return response.json();
}

export async function subscribe<T>(name: string, handler: (event: { payload: T }) => void) {
  const receive = (event: Event) => handler({ payload: (event as CustomEvent<T>).detail });
  events.addEventListener(name, receive);
  return () => events.removeEventListener(name, receive);
}

const dispatch = (name: string, detail: unknown) => events.dispatchEvent(new CustomEvent(name, { detail }));

class Rejected extends Error {}

interface Stream {
  body: ReadableStream<Uint8Array<ArrayBuffer>>;
  abort: AbortController;
}

async function open(): Promise<Stream> {
  const abort = new AbortController();
  const timer = window.setTimeout(() => abort.abort(), OPEN_TIMEOUT_MS);
  try {
    const response = await post("/events", undefined, abort.signal).catch(() => {
      throw new Error("无法连接面板，请检查面板进程和 SSH 隧道。");
    });
    if (response.status === 401) throw new Rejected("令牌无效，请重新输入。");
    if (!response.ok || !response.body) throw new Error("无法连接到面板。");
    return { body: response.body, abort };
  } finally {
    window.clearTimeout(timer);
  }
}

/** 一直读到流断开为止。 */
async function read({ body, abort }: Stream) {
  const reader = body.pipeThrough(new TextDecoderStream()).getReader();
  let sampledAt = 0;
  const watchdog = window.setInterval(() => {
    if (sampledAt && performance.now() - sampledAt > SILENCE_MS) abort.abort();
  }, 5000);
  try {
    let buffer = "";
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      const lines = (buffer + value).split("\n");
      buffer = lines.pop()!;
      for (const line of lines) {
        const [name, detail] = JSON.parse(line);
        if (name === "bamboo://metrics") sampledAt = performance.now();
        dispatch(name, detail);
      }
    }
  } finally {
    window.clearInterval(watchdog);
  }
}

export interface Resync {
  logs: LogLine[];
  metrics: MetricsSample[];
}

/** 断线期间错过的状态、日志和采样一次补上。 / Replace whatever was missed while offline. */
async function resync() {
  const [snapshot, logs, metrics] = await Promise.all([
    request<ServerSnapshot>("get_snapshot"),
    request<LogLine[]>("recent_logs"),
    request<MetricsSample[]>("recent_metrics"),
  ]);
  dispatch("bamboo://state", snapshot);
  dispatch("bamboo://resync", { logs, metrics } satisfies Resync);
}

const pause = (ms: number) =>
  new Promise<void>((resolve) => {
    const timer = window.setTimeout(resolve, ms);
    wake = () => {
      window.clearTimeout(timer);
      resolve();
    };
  });

async function follow(stream: Stream, expired: () => void) {
  for (;;) {
    await read(stream).catch(() => {});
    // 先马上试一次，隧道抖一下不会惊动界面。 / A blip reconnects before anyone notices.
    for (let delay = 0; ; delay = Math.min(MAX_RETRY_MS, delay * 2 || FIRST_RETRY_MS)) {
      if (delay) {
        report(false);
        await pause(delay);
      }
      let next: Stream | undefined;
      try {
        next = await open();
        // The stream is already buffering, so nothing falls between it and the snapshots.
        await resync();
        stream = next;
        break;
      } catch (reason) {
        next?.abort.abort();
        if (reason instanceof Rejected) {
          key = "";
          report(true);
          expired();
          return;
        }
      }
    }
    report(true);
  }
}

/** Open the subscription before fetching snapshots. One connection serves the whole page.
 * `expired` runs when the host no longer accepts the token. */
export async function connect(token: string, expired: () => void) {
  key = token;
  try {
    const stream = await open();
    if (used) await resync();
    used = true;
    void follow(stream, expired);
  } catch (reason) {
    key = "";
    throw reason;
  }
}
