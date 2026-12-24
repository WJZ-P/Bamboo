import { type MouseEvent, useSyncExternalStore } from "react";

/**
 * 现在在哪一页，都写在地址里：`#/players/<uuid>`、`#/settings/backup`、`#/perf?at=1766000000000`。
 * 所以刷新、后退、收藏、把地址发给别人都能到位。
 *
 *     const { rest } = useRoute();                     // ["<uuid>"]
 *     go("players", uuid);  go("perf", { at: "…" });   // 走过去，能后退
 *     <a {...linkTo("world", "backups")}>              // 能中键开新标签页的链接
 *
 * The address says where the page is, so reloading, going back, bookmarks and shared links all work.
 */
export const PAGES = ["home", "players", "world", "perf", "console", "plugins", "settings"] as const;
export type PageId = (typeof PAGES)[number];

export interface Route {
  page: PageId;
  /** 页后面的几段，各页自己定意思。 */
  rest: readonly string[];
  query: Readonly<Record<string, string>>;
}

type Part = string | number | Readonly<Record<string, string>>;

export function parseRoute(hash: string): Route {
  const [path, search = ""] = hash.replace(/^#\/?/, "").split("?");
  const [page, ...rest] = path.split("/").filter(Boolean).map((part) => {
    try {
      return decodeURIComponent(part);
    } catch {
      return part;
    }
  });
  const known = PAGES.includes(page as PageId);
  return {
    page: known ? (page as PageId) : "home",
    rest: known ? rest : [],
    query: Object.fromEntries(new URLSearchParams(search)),
  };
}

export function hrefTo(page: PageId, ...parts: Part[]) {
  const path = parts.filter((part) => typeof part !== "object").map((part) => `/${encodeURIComponent(part)}`);
  const query = new URLSearchParams(Object.assign({}, ...parts.filter((part) => typeof part === "object")));
  return `#/${page}${path.join("")}${query.size ? `?${query}` : ""}`;
}

let hash = typeof window === "undefined" ? "" : window.location.hash;
let route = parseRoute(hash);
const watchers = new Set<() => void>();

function refresh() {
  if (window.location.hash === hash) return;
  hash = window.location.hash;
  route = parseRoute(hash);
  watchers.forEach((watcher) => watcher());
}
if (typeof window !== "undefined") window.addEventListener("hashchange", refresh);

export const currentRoute = () => route;

/** 走到另一处。`go` 能后退回来，{@link replace} 不留脚印（筛选、选中这类小变化）。 */
export function go(page: PageId, ...parts: Part[]) {
  const next = hrefTo(page, ...parts);
  if (next !== window.location.hash) window.location.hash = next;
  // `hashchange` 晚一拍才来，按一下马上就该换。 / `hashchange` comes a task later than the press.
  refresh();
}
export function replace(page: PageId, ...parts: Part[]) {
  window.history.replaceState(null, "", hrefTo(page, ...parts));
  refresh();
}

const subscribe = (watcher: () => void) => {
  watchers.add(watcher);
  return () => {
    watchers.delete(watcher);
  };
};
export const useRoute = () => useSyncExternalStore(subscribe, currentRoute);
/** 只关心在哪一页的用这个，页里面换地方不会惊动它。 */
export const usePage = () => useSyncExternalStore(subscribe, () => route.page);

/** `<a>` 的属性：平常点就在这里换，按着 Ctrl / ⌘ 或者中键照浏览器的来。 */
export const linkTo = (page: PageId, ...parts: Part[]) => ({
  href: hrefTo(page, ...parts),
  onClick(event: MouseEvent) {
    if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    go(page, ...parts);
  },
});
