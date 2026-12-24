import { type ComponentType, useEffect, useState } from "react";

import { type PageId, PAGES } from "./route";

/**
 * 各页的代码分开取：头一屏只要外壳和打开的那一页，别的等它画好、闲下来再取完，所以换页时已经在手里，
 * 直接画，不闪一下空白。
 *
 * Each page is its own file. The first screen needs the shell and one page; the others follow once it
 * is up, so by the time anyone changes the page it is at hand and draws at once.
 */
const FILES: Record<PageId, () => Promise<{ default: ComponentType }>> = {
  home: () => import("../pages/home"),
  players: () => import("../pages/players"),
  world: () => import("../pages/world"),
  perf: () => import("../pages/perf"),
  console: () => import("../pages/console"),
  plugins: () => import("../pages/plugins"),
  settings: () => import("../pages/settings"),
};

const ready = new Map<PageId, ComponentType>();

export async function loadPage(page: PageId) {
  if (!ready.has(page)) ready.set(page, (await FILES[page]()).default);
}

async function loadRest() {
  // 一个个来，不和正在用的抢。取不到的等真要用时再取。 / One at a time; failures are retried on use.
  for (const page of PAGES) await loadPage(page).catch(() => {});
}

/** 这一页的组件，还没取到时是 null。取不到会抛出来，由外面接住。 / Null while it is being fetched. */
export function usePageView(page: PageId): ComponentType | null {
  const [, again] = useState(0);
  const [failed, setFailed] = useState<{ page: PageId; error: unknown } | null>(null);
  useEffect(() => {
    let gone = false;
    let timer = 0;
    loadPage(page).then(
      () => {
        if (gone) return;
        setFailed(null);
        again((count) => count + 1);
        timer = window.setTimeout(() => void loadRest(), 400);
      },
      (error: unknown) => !gone && setFailed({ page, error }),
    );
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [page]);
  if (failed?.page === page) throw failed.error;
  return ready.get(page) ?? null;
}
