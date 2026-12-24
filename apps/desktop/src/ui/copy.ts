import { t } from "../i18n";
import { toast } from "./toast";

/** 写进剪贴板。网页面板走 HTTP 时没有剪贴板接口，退回到选中再复制。 / Falls back without HTTPS. */
export async function writeClipboard(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.cssText = "position:fixed;opacity:0";
    const before = document.activeElement as HTMLElement | null;
    document.body.append(area);
    area.select();
    const done = document.execCommand("copy");
    area.remove();
    before?.focus({ preventScroll: true });
    return done;
  }
}

/** 复制，然后说一声：`copyText(address, t("地址复制好了", "Address copied"))`。 */
export async function copyText(text: string, said: string) {
  if (await writeClipboard(text)) toast({ title: said, icon: "sign" });
  else toast.bad({ title: t("这里不让复制，请自己选中", "Copying is blocked here. Select it yourself"), text });
}
