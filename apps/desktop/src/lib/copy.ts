import { type Toast, toastStore } from "../state/toastStore";

/** 把文字写进剪贴板，成功与否都告诉调用方。 */
export async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** 复制一小段文字并弹提示。写不了剪贴板时把原文放进提示里，能选中了自己复制。 */
export async function copyValue(what: string, value: string, look: Pick<Toast, "icon" | "avatar" | "body">) {
  toastStore.push(
    (await copyText(value))
      ? { kind: "success", title: `${what}已复制`, body: value, ...look }
      : { kind: "error", title: "复制失败", body: `系统不让写剪贴板，请选中后手动复制：${value}`, icon: "warning" },
  );
}
