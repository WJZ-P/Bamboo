import { invoke as nativeInvoke } from "@tauri-apps/api/core";
import { listen as nativeListen, type UnlistenFn } from "@tauri-apps/api/event";

import { isPanel, request, subscribe } from "./panel";
import { ApiError, isText } from "./text";

/** 桌面窗口自己的命令。没做成时后端给的是 `Text`。 / A command of the desktop window. */
export async function native<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await nativeInvoke<T>(command, args);
  } catch (reason) {
    throw isText(reason) ? new ApiError(reason) : reason;
  }
}

/** 界面的请求。桌面窗口和网页面板都是 `src-tauri/src/api.rs` 那一份。 */
export const invoke: typeof request = isPanel
  ? request
  : (method, args) => native("api", { request: { method, args } });

/** 后端推来的事件，返回的函数用来停掉。 / Events from the backend. */
export async function listen<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  return isPanel
    ? subscribe<T>(event, ({ payload }) => handler(payload))
    : nativeListen<T>(event, ({ payload }) => handler(payload));
}
