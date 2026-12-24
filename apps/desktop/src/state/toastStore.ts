import { theme } from "../theme/theme";
import type { PageId } from "./nav";
import type { ItemName } from "../art/Pix";

/**
 * 右上角的提示条，放在 React 之外：哪里都能推一条，只有提示条组件订阅。
 *
 * - `info` / `success`：几秒后自己消失；
 * - `error`：一直留着，等用户点「知道了」。
 */
export type ToastKind = "info" | "success" | "error";

export interface Toast {
  id: number;
  kind: ToastKind;
  title: string;
  body?: string;
  /** 左边物品格里的图标；玩家进出时给 `avatar`（UUID）画头像。 */
  icon?: ItemName | "head" | "grass";
  avatar?: string;
  /** 玩家进出。控制台和玩家页自己就看得到，在那两页不弹。 */
  roster?: boolean;
  action?: { page: PageId; label: string };
  /** 不自己消失，等用户点「知道了」。错误本来就这样。 */
  sticky?: boolean;
  /** 正在退场，播完动画再真正移除。 */
  leaving?: boolean;
}

const VISIBLE = 4;
const LIFETIME_MS = 3200;


let toasts: Toast[] = [];
let nextId = 1;
const listeners = new Set<() => void>();

const publish = (next: Toast[]) => {
  toasts = next;
  listeners.forEach((listener) => listener());
};

function dismiss(id: number) {
  if (!toasts.some((toast) => toast.id === id && !toast.leaving)) {
    return;
  }
  publish(toasts.map((toast) => (toast.id === id ? { ...toast, leaving: true } : toast)));
  window.setTimeout(() => publish(toasts.filter((toast) => toast.id !== id)), theme.motion.quick);
}

function push(toast: Omit<Toast, "id" | "leaving">) {
  const id = nextId;
  nextId += 1;
  // 同样内容的错误不叠第二条。
  if (toast.kind === "error" && toasts.some((item) => item.kind === "error" && item.body === toast.body && item.title === toast.title)) {
    return;
  }
  let next = [...toasts, { ...toast, id }];
  // 太多时先挤掉最早的、会自己消失的那些。
  while (next.length > VISIBLE) {
    const victim = next.find((item) => item.kind !== "error" && !item.sticky) ?? next[0];
    next = next.filter((item) => item !== victim);
  }
  publish(next);
  if (toast.kind !== "error" && !toast.sticky) {
    window.setTimeout(() => dismiss(id), LIFETIME_MS);
  }
}

export const toastStore = {
  subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  },
  getSnapshot: () => toasts,
  push,
  dismiss,
  /** 清掉所有错误提示，重新启动、停止服务器时用。 */
  clearErrors() {
    toasts.filter((toast) => toast.kind === "error").forEach((toast) => dismiss(toast.id));
  },
};

/** Tauri 拒绝时多是字符串，Web 面板则抛 Error；两端显示相同的原因。 */
export const errorText = (error: unknown) =>
  error instanceof Error && error.message ? error.message : String(error);
