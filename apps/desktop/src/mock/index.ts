/**
 * 假后端：在普通浏览器里看界面用的。开发时自动装上，`vite build --mode mock` 打的包里也有，正式的包里
 * 没有。`src/api/` 里的每个请求都有人答，数据会自己动。地址栏参数和现成的场面在 `scenes.ts`。
 *
 * A fake backend for looking at the UI in a plain browser: used in development and in a
 * `vite build --mode mock` bundle, never in the real one. It answers every request of `src/api/` and
 * its data moves. Parameters and ready-made scenes are in `scenes.ts`.
 */
// 先它再别的：它一路把几个互相用到的文件按次序带起来。 / First, so files that use each other load in order.
import { server } from "./server";

import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";

import type { Topic } from "../api";
import { setLanguage } from "../i18n";
import { backups, startScene } from "./backups";
import { chatter, flushLogs, log, logs, seedLogs } from "./logs";
import { inventory } from "./inventory";
import { map, tile } from "./map";
import { installPanel } from "./panel";
import { lagNow, performance as speed, recent, sample } from "./performance";
import { crowd, join, leave, listRev, peopleAt, players, rows, step } from "./players";
import { draftOf, plugins } from "./plugin-desk";
import { tickPlugins } from "./plugins";
import { running } from "./server";
import { settings } from "./settings";
import { DIMS, forgetShapes, islands, islandsFrame } from "./sites";
import { emit, MIB, number, params, quiet, SECOND, sleep } from "./stage";
import { remember, timeline } from "./timeline";
import { pushWorld, world } from "./world";

/** 谁在看什么，到什么时候。 */
const watching = new Map<string, { topics: Topic[]; until: number }>();
const watched = (topic: Topic) =>
  [...watching.values()].some(({ topics, until }) => until > Date.now() && topics.includes(topic));

function sendLive() {
  if (!running() || params.silent) return;
  if (watched("players")) {
    const stale: [number, number][] = params.lag === "stuck" ? [[2, 6000]] : [];
    emit("bamboo://live-players", { atMs: Date.now(), rev: listRev(), dims: [...DIMS], rows: rows(), stale });
  }
  if (watched("islands")) emit("bamboo://islands", islandsFrame(peopleAt));
}

const live = {
  watch({ client, topics }: { client: string; topics: Topic[] }) {
    const before = watching.get(client);
    watching.set(client, { topics, until: Date.now() + 15 * SECOND });
    if (before?.topics.join() === topics.join()) return null;
    forgetShapes();
    window.setTimeout(sendLive, 50);
    return null;
  },
};

/** 一个请求叫什么、谁答。少写一个，`test-mock.mjs` 会说。 */
const handlers: Record<string, (args: never) => unknown> = {
  ...server, ...live, ...players, ...inventory, ...islands, ...world, ...speed, ...timeline, ...backups, ...plugins, ...settings, ...logs, ...map,
};
export const methods = () => Object.keys(handlers);

export async function answer(method: string, args: object): Promise<unknown> {
  const handler = handlers[method];
  if (!handler) throw new Error(`假后端不会答 ${method}`);
  await sleep(number("slow", 40));
  return handler(args as never);
}

/** 桌面窗口自己的命令。没列出来的（最小化、拖动）在浏览器里没有意义。 / The window's own commands. */
async function command(name: string, payload: unknown): Promise<unknown> {
  const args = (payload ?? {}) as Record<string, never>;
  switch (name) {
    case "api": {
      const { method, args: given } = args.request as { method: string; args?: object };
      return answer(method, given ?? {});
    }
    case "map_tile":
      return tile(args.tile);
    case "pick_plugin":
    case "dropped_plugin":
      await sleep(300);
      return draftOf("shops-0.5.0.zip", 3.4 * MIB);
    case "change_plugins_dir":
      return true;
    case "close_window":
      console.info(`[假后端] 关窗：${String(args.how)}`);
      return null;
    default:
      return null;
  }
}

function installNative() {
  mockWindows("main");
  mockIPC(command, { shouldMockEvents: true });
  // 假的事件插件取消订阅时读 `id`，真的传的是 `eventId`。 / The mock expects `id` when unlistening.
  const { __TAURI_INTERNALS__: ipc } = window as typeof window & {
    __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
  };
  const { invoke } = ipc;
  ipc.invoke = (name, args) => invoke(name, name === "plugin:event|unlisten" ? { ...args, id: args?.eventId } : args);
}

export async function installMock() {
  // `isPanel` 在这之前就看过地址栏了，场面里带的 `host` 要写明再开一次。
  // `isPanel` has read the address bar already, so a `host` that comes with the scene is spelled out.
  const address = new URL(window.location.href);
  if (params.host === "panel" && !address.searchParams.has("host")) {
    address.searchParams.set("host", "panel");
    window.location.replace(address);
    // 这一页马上就没了，别往下跑。 / This page is about to go; run nothing more.
    await new Promise(() => {});
  }
  if (params.lang === "zh" || params.lang === "en") setLanguage(params.lang);
  if (params.host === "panel") installPanel();
  else installNative();

  seedLogs(crowd().map(({ name }) => name));
  startScene();
  for (let second = 60; second > 0; second -= 1) recent.push(sample(Date.now() - second * SECOND));

  let lagBefore = JSON.stringify(lagNow(0));
  let seconds = 0;
  window.setInterval(() => {
    seconds += 1;
    const next = sample(Date.now());
    recent.push(next);
    recent.shift();
    emit("bamboo://metrics", next);
    if (running()) tickPlugins();
    step();
    sendLive();
    const lag = JSON.stringify(lagNow(0));
    if (lag !== lagBefore) {
      lagBefore = lag;
      emit("bamboo://lag", lagNow());
    }
    if (seconds % 10 === 0) pushWorld();
  }, SECOND);

  const flood = number("flood", 0);
  window.setInterval(() => {
    if (running()) for (let line = 0; line < flood / 10; line += 1) chatter();
    flushLogs();
  }, 100);

  if (!quiet) {
    window.setInterval(() => {
      if (!running() || !crowd().length) return;
      const roll = Math.random();
      if (roll < 0.1) join();
      else if (roll < 0.17 && crowd().length > 4) leave();
      else if (roll < 0.6) chatter();
    }, 2 * SECOND);
  }

  // 在浏览器控制台里手动摆场面用。 / For setting up a scene by hand from the browser console.
  Object.assign(window, { bambooMock: { join, leave, log, chatter, remember, answer } });
}
