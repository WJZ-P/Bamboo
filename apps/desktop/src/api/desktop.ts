/**
 * 只有桌面窗口才有的：关窗、托盘、放大缩小。对应 `src-tauri/src/tray.rs` 和 `window.rs`。
 * 网页面板里这些都交给浏览器，不要调。
 *
 * Only for the desktop window: closing, the tray and zooming. Matches `src-tauri/src/tray.rs` and
 * `window.rs`. In the web panel the browser takes care of all this.
 */
import { listen, native } from "./transport";

/** Mac 用系统自己的三个圆点，标题栏左边要给它们留出 {@link TRAFFIC_LIGHTS} 宽。 */
export const isMac = navigator.userAgent.includes("Mac OS X");
/** 放大以后圆点不跟着变大，所以要除以 `--window-zoom`。 / The buttons do not grow with the zoom. */
export const TRAFFIC_LIGHTS = "calc(80px / var(--window-zoom, 1))";

/**
 * 用户关窗口时后端问的，由界面弹对话框，用户选好了调 {@link closeWindow}；不关就什么都不用调。
 * 不用问的时候后端自己就办了，收不到这个。
 *
 * - `away`：头一次在开着服时关窗。说清楚窗口只是收起来、服务器接着开、从托盘找回来。以后不再问。
 * - `leave`：关了就会停服（这个桌面没有托盘），或者有没保存的设置。
 *
 * Asked when the user closes the window. The UI shows a dialog and calls {@link closeWindow} with
 * the choice, or nothing to stay open. When nothing needs asking the backend acts on its own.
 */
export type CloseQuestion = "away" | "leave";
export const onCloseAsked = (handler: (question: CloseQuestion) => void) =>
  listen<CloseQuestion>("bamboo://closing", handler);

/** `away` 收起来，服务器接着开；`leave` 停服存盘，退出整个程序，存完之前窗口还在。 */
export const closeWindow = (how: "away" | "leave") => native<void>("close_window", { how });

/** 浏览器里预览时后端是假的，不知道放大几倍。 / The preview's fake backend knows of no zoom. */
function zoomed(zoom: number | null) {
  document.documentElement.style.setProperty("--window-zoom", String(zoom ?? 1));
}

/**
 * 开始听 {@link onCloseAsked} 以后说一次，之后变了再说。没说过的话后端当网页还没准备好，关窗时不问。
 * `unsaved` 是有没保存的设置：收起窗口时就只是藏起来，不关掉网页，草稿还在。
 * 语言看 `<html lang>`，托盘菜单跟着它。
 *
 * Say this once after listening to {@link onCloseAsked}, and again on changes; until then the
 * backend takes the page for not ready and does not ask. With `unsaved` settings, putting the window
 * away only hides it, so the draft stays. The tray's menu follows `<html lang>`.
 */
export async function tellWindow(unsaved: boolean) {
  const english = !document.documentElement.lang.startsWith("zh");
  zoomed(await native<number | null>("page_state", { unsaved, english }));
}

/** `Ctrl/⌘` 加 `+`、`-`、`0`，和浏览器一样。后端记住放大了几倍。 / Remembered by the backend. */
export function watchZoomKeys() {
  window.addEventListener("keydown", (event) => {
    if (!(isMac ? event.metaKey : event.ctrlKey) || event.altKey) return;
    const step = { "+": 1, "=": 1, "-": -1, _: -1, "0": 0 }[event.key];
    if (step === undefined) return;
    event.preventDefault();
    void native<number | null>("zoom", { step }).then(zoomed, () => {});
  });
}
