import { useSyncExternalStore } from "react";

/**
 * 明暗、一个美术像素多大、窗口是宽是窄。明暗只写在 `<html data-theme>` 上，颜色都在 `base.css`。
 *
 * Colour mode, the size of one art pixel, and how wide the window is. The mode is one attribute on
 * `<html>`; every colour lives in `base.css`.
 */
export type ColorMode = "dark" | "light";
/** 设置里选的：跟随系统，或者定死一种。 */
export type ColorChoice = "system" | ColorMode;

const KEY = "bamboo.theme";
const root = document.documentElement;
const watchers = new Set<() => void>();
const daylight = matchMedia("(prefers-color-scheme: light)");

function stored(): ColorChoice {
  try {
    const value = localStorage.getItem(KEY);
    return value === "dark" || value === "light" ? value : "system";
  } catch {
    return "system";
  }
}

let choice = stored();

const resolve = (): ColorMode => (choice === "system" ? (daylight.matches ? "light" : "dark") : choice);
let mode = resolve();

function apply() {
  mode = resolve();
  root.dataset.theme = mode;
  // 手机浏览器的地址栏跟着顶栏的颜色走。 / Phone browsers tint their bar to match.
  const deep = getComputedStyle(root).getPropertyValue("--deep");
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", deep);
  watchers.forEach((watcher) => watcher());
}

/** 像素字和图标一格要正好落在整数个屏幕像素上，不然缩放成 110%、150% 时边会糊。 */
function measure() {
  const ratio = window.devicePixelRatio || 1;
  root.style.setProperty("--dot", `${Math.max(1, Math.round(2 * ratio)) / ratio}px`);
}

/** 打开页面时调一次，在画任何东西之前。 / Call once, before the first render. */
export function startTheme() {
  apply();
  measure();
  daylight.addEventListener("change", apply);
  window.addEventListener("resize", measure);
}

const subscribe = (watcher: () => void) => {
  watchers.add(watcher);
  return () => {
    watchers.delete(watcher);
  };
};

export const colorChoice = () => choice;
export const colorMode = () => mode;

export function setColorChoice(next: ColorChoice) {
  choice = next;
  try {
    if (next === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, next);
  } catch {
    // 存不了就只管这一次。
  }
  apply();
}

/** 设置页用：现在选的是哪一个。 */
export const useColorChoice = () => useSyncExternalStore(subscribe, colorChoice);
/** 自己往画布上画颜色的才需要；普通部件用变量，不用管现在是明是暗。 / For canvas painters only. */
export const useColorMode = () => useSyncExternalStore(subscribe, colorMode);

/** 取一个颜色变量现在的值，画布上用：`cssColor("--wave")`。 */
export const cssColor = (name: `--${string}`) => getComputedStyle(root).getPropertyValue(name).trim();

/** 窄到要换手机版面。 / Narrow enough for the phone layout. */
export const PHONE = "(max-width: 767px)";
/** 比手机宽，但放不下全部东西。 */
export const NARROW = "(max-width: 1099px)";

const queries = new Map<string, MediaQueryList>();

export function useMedia(query: string) {
  let list = queries.get(query);
  if (!list) queries.set(query, (list = matchMedia(query)));
  const found = list;
  return useSyncExternalStore(
    (watcher) => {
      found.addEventListener("change", watcher);
      return () => found.removeEventListener("change", watcher);
    },
    () => found.matches,
  );
}

export const usePhone = () => useMedia(PHONE);
