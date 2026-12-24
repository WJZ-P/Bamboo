import { getCurrentWindow } from "@tauri-apps/api/window";
import { useSyncExternalStore } from "react";

import { isPanel } from "../api/panel";

/**
 * 有没有人在看这个窗口。管理端和服务端常在同一台机器上，没人看时就不该抢资源：
 *
 * - `visible`：窗口没有最小化、页面没有切到后台。看不见时日志和曲线只存不画；
 * - `attended`：看得见、有焦点，而且一分钟内动过鼠标或键盘。背景世界只在这时候动，
 *   专用机器上一直开着的窗口不会整天占着显卡。
 *
 * Whether someone is looking at this window. Stores keep collecting while it is not
 * `visible` but publish nothing, and the backdrop only moves while it is `attended`:
 * visible, focused, and used within the last minute.
 */
const IDLE_MS = 60_000;

let state = { visible: true, attended: true };
const listeners = new Set<() => void>();

let hidden = false;
let minimized = false;
let focused = true;
let lastInput = 0;
let idleTimer = 0;

function update() {
  const visible = !hidden && !minimized;
  const attended = visible && focused && performance.now() - lastInput < IDLE_MS;
  if (visible !== state.visible || attended !== state.attended) {
    state = { visible, attended };
    listeners.forEach((listener) => listener());
  }
}

function watchIdle() {
  idleTimer = 0;
  const left = lastInput + IDLE_MS - performance.now();
  // 计时器不跟着每次鼠标移动重设，到点了再看还差多久。 / Re-arm on expiry, not on every move.
  if (left > 0) {
    idleTimer = window.setTimeout(watchIdle, left + 50);
  }
  update();
}

function onInput() {
  lastInput = performance.now();
  if (!idleTimer) {
    watchIdle();
  }
}

/** 应用启动时调用一次。 */
export function watchAttention() {
  hidden = document.hidden;
  focused = document.hasFocus();
  onInput();

  // 有的窗口最小化时文档仍是 visible。 / Some minimized windows stay visible to the document.
  const appWindow = isPanel ? null : getCurrentWindow();
  let check = 0;
  const refresh = async () => {
    const current = ++check;
    hidden = document.hidden;
    update();
    const value = appWindow ? await appWindow.isMinimized().catch(() => false) : false;
    if (current === check) {
      minimized = Boolean(value);
      update();
    }
  };
  document.addEventListener("visibilitychange", () => void refresh());
  void appWindow?.onResized(() => void refresh()).catch(() => {});
  void appWindow?.onFocusChanged(() => void refresh()).catch(() => {});
  void refresh();

  window.addEventListener("focus", () => {
    focused = true;
    onInput();
    update();
  });
  window.addEventListener("blur", () => {
    focused = false;
    update();
  });
  for (const type of ["pointermove", "pointerdown", "keydown", "wheel"]) {
    window.addEventListener(type, onInput, { capture: true, passive: true });
  }
}

export const attention = {
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  getSnapshot: () => state,
};

export const useAttention = () => useSyncExternalStore(attention.subscribe, attention.getSnapshot);

/**
 * 高频数据的发布节流：闲着时来一条就立刻通知，连着来时每 `gap` 毫秒最多通知一次；
 * 窗口看不见时先攒着，回到前台补一次。
 *
 * Publish high-frequency data: immediately when quiet, at most once per `gap` during a
 * burst, and only once on return after the window was out of sight.
 */
export function throttled(publish: () => void, gap: number) {
  let last = -Infinity;
  let timer = 0;
  let pending = false;
  const flush = () => {
    timer = 0;
    pending = false;
    last = performance.now();
    publish();
  };
  attention.subscribe(() => {
    if (pending && state.visible) flush();
  });
  return () => {
    if (!state.visible) {
      pending = true;
    } else if (!timer) {
      const wait = last + gap - performance.now();
      if (wait <= 0) flush();
      else timer = window.setTimeout(flush, wait);
    }
  };
}
