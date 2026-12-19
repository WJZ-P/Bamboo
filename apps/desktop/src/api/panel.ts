// The development preview keeps its local mock. A packaged browser build talks only to its own host.
export const isPanel = import.meta.env.PROD && !("__TAURI_INTERNALS__" in window);

let key = "";
const events = new EventTarget();

/** Check a log message before export without handing the panel credential to the UI. */
export function containsPanelToken(message: string) {
  return key.length > 0 && message.includes(key);
}

function post(path: string, body?: string) {
  return fetch(path, {
    method: "POST",
    mode: "same-origin",
    redirect: "error",
    cache: "no-store",
    headers: { Authorization: "Bearer " + key, "Content-Type": "application/json" },
    body,
  });
}

export async function request<T>(method: string, args?: object): Promise<T> {
  const response = await post("/api", JSON.stringify({ method, args }));
  if (response.status === 401) throw new Error("面板令牌无效，请检查后重试。");
  if (!response.ok) throw new Error((await response.text()) || "面板暂时不可用");
  return response.json();
}

export async function subscribe<T>(name: string, handler: (event: { payload: T }) => void) {
  const receive = (event: Event) => handler({ payload: (event as CustomEvent<T>).detail });
  events.addEventListener(name, receive);
  return () => events.removeEventListener(name, receive);
}

// Open the subscription before fetching snapshots. One connection serves the whole page.
export async function connect(token: string, disconnected: () => void) {
  key = token;
  const response = await post("/events").catch(() => {
    key = "";
    throw new Error("无法连接面板，请检查面板进程和 SSH 隧道。");
  });
  if (!response.ok || !response.body) {
    key = "";
    throw new Error(response.status === 401 ? "令牌无效，请重新输入。" : "无法连接到面板。");
  }
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  void (async () => {
    let buffer = "";
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      const lines = (buffer + value).split("\n");
      buffer = lines.pop()!;
      for (const line of lines) {
        const [name, detail] = JSON.parse(line);
        events.dispatchEvent(new CustomEvent(name, { detail }));
      }
    }
  })()
    .catch(() => {})
    .finally(() => {
      key = "";
      disconnected();
    });
}
