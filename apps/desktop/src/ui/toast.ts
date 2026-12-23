import { errorText } from "../i18n";

/**
 * 做完一件事说一声。放在 React 外面，哪里都能叫；画它们的 `<Toasts />` 整个界面只放一个。
 *
 * - 平常的几秒后自己走，新的顶掉旧的；能反悔的带上「撤销」。
 * - 没做成的留着，等人点掉。
 *
 * Says what just happened, from anywhere. Ordinary ones leave after a few seconds and replace each
 * other; failures stay until dismissed.
 */
export interface Toast {
  id: number;
  text: string;
  bad: boolean;
  action?: ToastAction;
}

export interface ToastAction {
  label: string;
  run: () => void;
}

const LASTS_MS = 5200;
const MOST = 3;

let shown: readonly Toast[] = [];
let count = 0;
let timer = 0;
let held = false;
const watchers = new Set<() => void>();

function put(next: readonly Toast[]) {
  shown = next;
  watchers.forEach((watcher) => watcher());
}

const leave = () => put(shown.filter((item) => item.bad));

function wait() {
  window.clearTimeout(timer);
  if (!held && shown.some((item) => !item.bad)) timer = window.setTimeout(leave, LASTS_MS);
}

/** 说一声：`toast("坐标复制好了")`；能反悔的给第二个参数。 */
export function toast(text: string, action?: ToastAction) {
  put([...shown.filter((item) => item.bad), { id: ++count, text, action, bad: false }]);
  wait();
}

/** 没做成。同一句话不叠第二条。 / A failure, which stays until dismissed. */
toast.bad = (reason: unknown, action?: ToastAction) => {
  const text = typeof reason === "string" ? reason : errorText(reason);
  const others = shown.filter((item) => item.text !== text);
  put([...others, { id: ++count, text, action, bad: true }].slice(-MOST));
};

toast.dismiss = (id: number) => put(shown.filter((item) => item.id !== id));

/** 鼠标停在上面、焦点在里面时先不走。 */
toast.hold = (on: boolean) => {
  held = on;
  wait();
};

toast.subscribe = (watcher: () => void) => {
  watchers.add(watcher);
  return () => {
    watchers.delete(watcher);
  };
};
toast.current = () => shown;
