import { useSyncExternalStore } from "react";

import { formatAgo, formatClock, formatDate, formatSpan, formatWhen, t } from "../i18n";

/**
 * 会自己走的时间共用一个钟，页面看不见时停下。
 *
 * Every self-updating time shares one clock, which stops while the page is hidden.
 */
const watchers = new Set<() => void>();
let now = Date.now();
let timer = 0;

function tick() {
  now = Date.now();
  watchers.forEach((watcher) => watcher());
  plan();
}

/** 每 10 秒走一下：写的是分钟，差几秒看不出来。 */
function plan() {
  window.clearTimeout(timer);
  timer = watchers.size > 0 && !document.hidden ? window.setTimeout(tick, 10_000 - (Date.now() % 10_000)) : 0;
}

document.addEventListener("visibilitychange", () => (document.hidden ? plan() : tick()));

function subscribe(watcher: () => void) {
  watchers.add(watcher);
  if (!timer) {
    now = Date.now();
    plan();
  }
  return () => {
    watchers.delete(watcher);
    if (watchers.size === 0) plan();
  };
}

/** 现在，10 秒走一下。 */
export const useNow = () => useSyncExternalStore(subscribe, () => now);

interface AtProps {
  /** 毫秒时刻。 */
  at: number;
  className?: string;
}

/** 几点：今天的只写 21:27，别的日子带上哪天。悬停看全。 */
export function When({ at, className }: AtProps) {
  return (
    <time dateTime={new Date(at).toISOString()} title={formatDate(at)} className={className}>
      {formatWhen(at, useNow())}
    </time>
  );
}

/** 只写几点几分，列表里日期已经写在上面时用。 */
export function Clock({ at, className }: AtProps) {
  return (
    <time dateTime={new Date(at).toISOString()} title={formatDate(at)} className={className}>
      {formatClock(at)}
    </time>
  );
}

/** 离现在多久：刚刚、3 分钟前。自己会走。 */
export function Ago({ at, className }: AtProps) {
  return (
    <time dateTime={new Date(at).toISOString()} title={formatDate(at)} className={className}>
      {formatAgo(at, useNow())}
    </time>
  );
}

/** 从那时到现在有多久：26 分钟。自己会走。 */
export function Since({ at, className }: AtProps) {
  const past = useNow() - at;
  return (
    <time dateTime={new Date(at).toISOString()} title={formatDate(at)} className={className}>
      {past < 60_000 ? t("不到 1 分钟", "under 1 min") : formatSpan(past)}
    </time>
  );
}
