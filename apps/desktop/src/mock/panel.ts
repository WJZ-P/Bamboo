import type { Device } from "../api/panel";
import { answer } from "./index";
import { tile } from "./map";
import { draftOf } from "./plugin-desk";
import { join } from "./players";
import { forgetShapes } from "./sites";
import { DAY_MS, HOUR, MIB, number, params, refuse, SECOND, sendTo, sleep } from "./stage";

/**
 * 扮成网页面板：把浏览器的 `fetch` 和上传换掉，`src/api/panel.ts` 里连接、重连、登录那一套照样走，
 * 断线和登录失效看到的就是真的样子。
 *
 * Plays the web panel by standing in for the browser's `fetch` and uploads, so the real connecting,
 * reconnecting and signing in of `src/api/panel.ts` run.
 */
let signedIn = !params.login;
let up = true;
let stream: ReadableStreamDefaultController<Uint8Array> | null = null;
const encoder = new TextEncoder();

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), { status });
const refused = (zh: string, en: string, status: number) => json(refuse(zh, en), status);

let devices: Device[] = [
  { id: "d1", current: true, browser: "Chrome", os: "macOS", remembered: true, createdAtMs: Date.now() - 3 * DAY_MS, seenAtMs: Date.now(), untilMs: Date.now() + 27 * DAY_MS },
  { id: "d2", current: false, browser: "Safari", os: "iPhone", remembered: true, createdAtMs: Date.now() - 9 * DAY_MS, seenAtMs: Date.now() - 5 * HOUR, untilMs: Date.now() + 21 * DAY_MS },
  { id: "d3", current: false, browser: "Firefox", os: "Windows", remembered: false, createdAtMs: Date.now() - 2 * HOUR, seenAtMs: Date.now() - HOUR, untilMs: Date.now() + 11 * HOUR },
];

async function respond(path: string, body: unknown): Promise<Response> {
  if (!up) throw new TypeError("Failed to fetch");
  if (path === "/login") {
    await sleep(400);
    if ((body as { token: string }).token === "wrong") {
      return refused("令牌不对，请重新输入。", "That token is wrong. Try again.", 401);
    }
    signedIn = true;
    return json({});
  }
  if (!signedIn) return refused("要先登录。", "Sign in first.", 401);
  switch (path) {
    case "/logout":
      signedIn = false;
      return json({});
    case "/events":
      forgetShapes();
      return new Response(new ReadableStream<Uint8Array>({
        start(controller) {
          stream = controller;
        },
        cancel() {
          stream = null;
        },
      }));
    case "/map": {
      const png = await tile(body as Parameters<typeof tile>[0]);
      return new Response(png);
    }
    case "/devices":
      return json(devices);
    case "/devices/forget": {
      const { id } = body as { id: string | null };
      devices = devices.filter((device) => (id ? device.id !== id : device.current));
      return json(devices);
    }
    default: {
      const { method, args } = body as { method: string; args?: Record<string, unknown> };
      try {
        const value = await answer(method, args ?? {});
        // 半路断了就收不到回答。 / A broken connection loses the answer.
        if (!up) throw new TypeError("Failed to fetch");
        return json(value ?? null);
      } catch (reason) {
        if (reason instanceof Error) throw reason;
        return json(reason, 400);
      }
    }
  }
}

/** 上传用的是 XMLHttpRequest（要报进度）。 / Uploads use this for their progress. */
class FakeUpload {
  upload: { onprogress?: (event: { loaded: number }) => void } = {};
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  status = 0;
  responseText = "";
  open() {}
  setRequestHeader() {}
  async send(file: File) {
    for (let sent = 0; sent < file.size; sent += 3 * MIB) {
      this.upload.onprogress?.({ loaded: sent });
      await sleep(120);
    }
    this.status = 200;
    this.responseText = JSON.stringify(draftOf(file.name, file.size));
    this.onload?.();
  }
}

export function installPanel() {
  const real = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const path = typeof input === "string" ? input : null;
    if (init?.method !== "POST" || !path?.startsWith("/")) return real(input, init);
    return respond(path, init.body ? JSON.parse(init.body as string) : null);
  };
  Object.assign(window, { XMLHttpRequest: FakeUpload });
  sendTo((event, payload) => {
    stream?.enqueue(encoder.encode(`${JSON.stringify([event, payload])}\n`));
  });

  if (params.offline === undefined) return;
  window.setTimeout(async () => {
    up = false;
    const broken = stream;
    stream = null;
    broken?.error(new TypeError("network error"));
    join();
    const seconds = number("offline", 0);
    if (!seconds) return;
    await sleep(seconds * SECOND);
    up = true;
  }, 2 * SECOND);
}
