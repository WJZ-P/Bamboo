import { ApiError, isText } from "./text";

const inWindow = "__TAURI_INTERNALS__" in window;
/**
 * 后端是假的（`src/mock/`）：开发时在普通浏览器里打开，或者用 `vite build --mode mock` 打的包。
 * The backend is the fake one: a plain browser during development, or a `--mode mock` build.
 */
export const isPreview = !inWindow && (import.meta.env.DEV || import.meta.env.MODE === "mock");
/**
 * 这一页是网页面板发的。只有 `api/` 和登录看它；页面要知道能做什么，看 `ServerSnapshot.host`。
 * 假后端用 `?host=panel` 扮成面板，走的也是下面这一套连接。
 *
 * The web panel serves this page. Only `api/` and signing in ask; pages look at `ServerSnapshot.host`.
 * With `?host=panel` the fake backend plays the panel over this very connection.
 */
export const isPanel =
  !inWindow && (!isPreview || new URLSearchParams(window.location.search).get("host") === "panel");

const FIRST_RETRY_MS = 1000;
const MAX_RETRY_MS = 10_000;
/** 连不上时别一直挂着；连上以后性能采样每秒一条，这么久没动静就是断了（休眠、隧道卡死）。 */
const OPEN_TIMEOUT_MS = 10_000;
const SILENCE_MS = 15_000;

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

/**
 * 离开的页面浏览器会整个留着，好让「后退」马上回来，推送那条连接也跟着留着：对一个地址最多开六条，来回几次
 * 就占满，新打开的一直卡在加载。所以走的时候断开，回来再接。
 *
 * A page kept for the back button also keeps its stream, and browsers allow six connections per
 * address: a few round trips and the next page never loads. So let go when leaving.
 */
let streaming: AbortController | null = null;
let away: Promise<void> | null = null;
window.addEventListener("pagehide", ({ persisted }) => {
  if (!persisted) return;
  away = new Promise((resolve) => {
    window.addEventListener("pageshow", () => {
      away = null;
      resolve();
    }, { once: true });
  });
  streaming?.abort();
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

/** 没登录，或者登录失效了。 / Not signed in, or no longer. */
export class SignedOut extends ApiError {}

const LOST = new ApiError({
  zh: "和面板的连接断了，没有收到结果。重新连上后请核对一下状态。",
  en: "The connection to the panel was lost before the result came back. Check the state once it reconnects.",
});
/** 没做成的回答：正文是 `Text` 就照它说，不是就只说面板没响应。 */
function failure(status: number, body: string) {
  try {
    const text: unknown = JSON.parse(body);
    if (isText(text)) return status === 401 ? new SignedOut(text) : new ApiError(text);
  } catch {
    // 不是我们的正文，多半是中间的代理答的。 / Not ours, most likely a proxy in between.
  }
  return new ApiError({
    zh: `面板暂时不可用（${status}）`,
    en: `The panel is unavailable right now (${status})`,
  });
}

function post(path: string, body?: string, signal?: AbortSignal) {
  return fetch(path, {
    method: "POST",
    mode: "same-origin",
    redirect: "error",
    cache: "no-store",
    // 反向代理常给网页加 `Referrer-Policy: no-referrer`，那样浏览器连 Origin 也不写，面板会当成别的网页。
    // Reverse proxies often add `Referrer-Policy: no-referrer`, which blanks Origin as well, and the
    // panel would take the request for another page's.
    referrerPolicy: "same-origin",
    headers: { "Content-Type": "application/json" },
    body,
    signal,
  });
}

async function send(path: string, body: unknown) {
  const response = await post(path, JSON.stringify(body)).catch(() => {
    throw LOST;
  });
  if (!response.ok) throw failure(response.status, await response.text());
  return response;
}

export async function request<T>(method: string, args?: object): Promise<T> {
  return (await send("/api", { method, args })).json();
}

/** 一块地图瓦片，还没画好时是空的。 / A map tile, empty while it is still being drawn. */
export async function fetchTile(tile: object) {
  return (await send("/map", tile)).arrayBuffer();
}

/** 上传一个文件，边传边报传了多少字节。 / Upload a file and report the bytes sent so far. */
export function upload<T>(path: string, file: File, progress: (sent: number) => void) {
  return new Promise<T>((resolve, reject) => {
    const call = new XMLHttpRequest();
    call.open("POST", path);
    call.setRequestHeader("X-File-Name", encodeURIComponent(file.name));
    call.upload.onprogress = (event) => progress(event.loaded);
    call.onerror = () => reject(LOST);
    call.onload = () =>
      call.status === 200 ? resolve(JSON.parse(call.responseText)) : reject(failure(call.status, call.responseText));
    call.send(file);
  });
}

export async function subscribe<T>(name: string, handler: (event: { payload: T }) => void) {
  const receive = (event: Event) => handler({ payload: (event as CustomEvent<T>).detail });
  events.addEventListener(name, receive);
  return () => events.removeEventListener(name, receive);
}

const dispatch = (name: string, detail: unknown) => events.dispatchEvent(new CustomEvent(name, { detail }));

interface Stream {
  body: ReadableStream<Uint8Array<ArrayBuffer>>;
  abort: AbortController;
}

async function open(): Promise<Stream> {
  const abort = new AbortController();
  const timer = window.setTimeout(() => abort.abort(), OPEN_TIMEOUT_MS);
  try {
    const response = await post("/events", undefined, abort.signal).catch(() => {
      throw new ApiError({
        zh: "无法连接面板，请检查面板进程和 SSH 隧道。",
        en: "Cannot reach the panel. Check that it is running and that the SSH tunnel is up.",
      });
    });
    if (!response.ok || !response.body) {
      throw failure(response.status, await response.text());
    }
    return { body: response.body, abort };
  } finally {
    window.clearTimeout(timer);
  }
}

/** 一直读到流断开为止。 */
async function read({ body, abort }: Stream) {
  streaming = abort;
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
        if (name === "bamboo://catchup") tellMissed("behind");
      }
    }
  } finally {
    window.clearInterval(watchdog);
  }
}

/**
 * 漏掉了一段：`lost` 是断线以后又连上，`behind` 是这一页收得太慢、面板跳过了一些（状态、日志、名单它
 * 已经重发过）。变了才推的东西都要重新取一次，各个 store 自己取。
 *
 * Something was missed. `lost`: the stream broke and is back. `behind`: this page was too slow and
 * the panel skipped ahead, having sent state, logs and players again. Every store whose data is only
 * pushed on change fetches it anew by itself.
 */
export type Gap = "lost" | "behind";
const missed = new Set<(gap: Gap) => void>();
export function onGap(handler: (gap: Gap) => void) {
  missed.add(handler);
  return () => {
    missed.delete(handler);
  };
}
const tellMissed = (gap: Gap) => missed.forEach((handler) => handler(gap));

const pause = (ms: number) =>
  new Promise<void>((resolve) => {
    const timer = window.setTimeout(resolve, ms);
    wake = () => {
      window.clearTimeout(timer);
      resolve();
    };
  });

async function follow(stream: Stream, expired: (reason: SignedOut) => void) {
  for (;;) {
    await read(stream).catch(() => {});
    await away;
    // 先马上试一次，隧道抖一下不会惊动界面。 / A blip reconnects before anyone notices.
    for (let delay = 0; ; delay = Math.min(MAX_RETRY_MS, delay * 2 || FIRST_RETRY_MS)) {
      if (delay) {
        report(false);
        await pause(delay);
      }
      try {
        const next = await open();
        stream = next;
        break;
      } catch (reason) {
        if (reason instanceof SignedOut) {
          report(true);
          expired(reason);
          return;
        }
      }
    }
    report(true);
    // 流已经在攒着了，这之后取的和推来的之间不会有漏。 / The stream is buffering, so nothing falls between.
    tellMissed("lost");
  }
}

/** Open the subscription before fetching snapshots. One connection serves the whole page.
 * Rejects with {@link SignedOut} when this browser has to {@link login} first; `expired` runs when
 * that happens later on. */
export async function connect(expired: (reason: SignedOut) => void) {
  const stream = await open();
  if (used) tellMissed("lost");
  used = true;
  void follow(stream, expired);
}

/**
 * 用令牌登录。之后靠浏览器自己带的 cookie，网页手里不留令牌，刷新也不用重输；`remember` 是 30 天，
 * 不勾的关掉浏览器或者 12 小时没用就要重新登录。接着调 {@link connect}。
 *
 * Trade the token for a cookie that the browser sends by itself: the page keeps no token, and a
 * reload stays signed in. `remember` lasts 30 days; without it the session ends with the browser or
 * after twelve hours unused. Call {@link connect} next.
 */
export const login = async (token: string, remember: boolean) => {
  await send("/login", { token, remember });
};

/** 退出这个浏览器，同一个浏览器的别的标签页也一起。 / Signs this browser out, all its tabs. */
export const logout = async () => {
  await send("/logout", {}).catch((reason) => {
    if (!(reason instanceof SignedOut)) throw reason;
  });
};

/** 一台登录着的设备。脚本用的令牌不算。 / A signed-in device. Scripts with the token are not listed. */
export interface Device {
  id: string;
  /** 就是正在用的这个浏览器，排在最前。 / This very browser, listed first. */
  current: boolean;
  /** 浏览器和系统的名字，不用翻译：`Chrome`、`Windows`、`iPhone`。认不出的是空的。 */
  browser: string;
  os: string;
  /** 登录时勾了「记住这台设备」。 */
  remembered: boolean;
  createdAtMs: number;
  /** 最后一次用面板。页面开着就一直在往前走。 / Last use; an open page keeps it current. */
  seenAtMs: number;
  /** 到时候要重新登录。没勾「记住」的，用着就会往后推。 / Moves on with use unless remembered. */
  untilMs: number;
}

export const listDevices = async (): Promise<Device[]> => (await send("/devices", {})).json();

/** 让一台设备马上退出，`null` 是除了自己都退出，返回剩下的。 / `null` signs all others out. */
export const forgetDevice = async (id: string | null): Promise<Device[]> =>
  (await send("/devices/forget", { id })).json();
