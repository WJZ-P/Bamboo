import { useSyncExternalStore } from "react";

/**
 * 一个美术像素多大，窗口是宽是窄。颜色只有一套，都在 `base.css`。
 *
 * The size of one art pixel, and how wide the window is. There is one set of colours, in `base.css`.
 */
const root = document.documentElement;

/** 图标一格要正好落在整数个屏幕像素上，不然缩放成 110%、150% 时边会糊。 */
function measure() {
  const ratio = window.devicePixelRatio || 1;
  root.style.setProperty("--dot", `${Math.max(1, Math.round(2 * ratio)) / ratio}px`);
}

/** 打开页面时调一次，在画任何东西之前。 / Call once, before the first render. */
export function startTheme() {
  measure();
  window.addEventListener("resize", measure);
}

/** 窄到要换手机版面。 / Narrow enough for the phone layout. */
export const PHONE = "(max-width: 767px)";
/** 放不下左右两栏。 / Too narrow for two columns. */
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
