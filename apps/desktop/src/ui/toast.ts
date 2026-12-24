import { errorText } from "../i18n";
import type { IconName } from "./Icon";

/**
 * 做完一件事说一声。放在 React 外面，哪里都能叫；画它们的在 `<Overlays />` 里。
 *
 * - 平常的几秒后自己滑走；能反悔的带上「撤销」。
 * - 没做成的留着，等人点掉。
 *
 * Says what just happened, from anywhere. Ordinary ones leave after a few
 * seconds; failures stay until dismissed.
 */
export interface Toast {
  id: number;
  /** 黄字标题。 */
  title: string;
  /** 底下一行白字。 */
  text?: string;
  icon: IconName;
  bad: boolean;
  /** 到什么时候自己走。 */
  until: number;
  action?: ToastAction;
}

/** 只有一句就给字符串；要标题、说明、图标就给一份。 */
export type ToastWords = string | { title: string; text?: string; icon?: IconName };

export interface ToastAction {
  label: string;
  run: () => void;
}

const LASTS_MS = 4600;
const MOST = 4;

let shown: readonly Toast[] = [];
let count = 0;
let timer = 0;
let held = false;
const watchers = new Set<() => void>();

function put(next: readonly Toast[]) {
  shown = next;
  watchers.forEach((watcher) => watcher());
}

/** 到点的走掉，再等下一个到点的。 */
function wait() {
  window.clearTimeout(timer);
  if (held) return;
  const now = Date.now();
  if (shown.some((item) => !item.bad && item.until <= now)) put(shown.filter((item) => item.bad || item.until > now));
  const next = Math.min(...shown.filter((item) => !item.bad).map((item) => item.until));
  if (Number.isFinite(next)) timer = window.setTimeout(wait, next - now + 10);
}

const words = (said: ToastWords) => (typeof said === "string" ? { title: said } : said);

/** 说一声：`toast({ title: "备份好了！", text: "1.2 GB，用了 8 秒", icon: "chest" })`；能反悔的给第二个参数。 */
export function toast(said: ToastWords, action?: ToastAction) {
  const fresh = { icon: "sign" as const, ...words(said), id: ++count, action, bad: false, until: Date.now() + LASTS_MS };
  put([...shown, fresh].slice(-MOST));
  wait();
}

/**
 * 没做成。第一个参数是原因（后端的错误直接放进来），要写标题就给一份。同一句话不叠第二条。
 *
 * A failure, which stays until dismissed.
 */
toast.bad = (reason: unknown, action?: ToastAction) => {
  const ready = typeof reason === "object" && reason !== null && "title" in reason;
  const said = ready ? (reason as Exclude<ToastWords, string>) : { title: errorText(reason) };
  const others = shown.filter((item) => item.title !== said.title || item.text !== said.text);
  put([...others, { icon: "warning" as const, ...said, id: ++count, action, bad: true, until: Infinity }].slice(-MOST));
};

toast.dismiss = (id: number) => put(shown.filter((item) => item.id !== id));

/** 鼠标停在上面、焦点在里面时先不走。 */
toast.hold = (on: boolean) => {
  if (held === on) return;
  held = on;
  // 松开以后每条再多留一会儿，来得及点「撤销」。 / Everyone gets a little longer after a hover.
  if (!on) shown = shown.map((item) => ({ ...item, until: Math.max(item.until, Date.now() + LASTS_MS / 2) }));
  wait();
};

toast.subscribe = (watcher: () => void) => {
  watchers.add(watcher);
  return () => {
    watchers.delete(watcher);
  };
};
toast.current = () => shown;
