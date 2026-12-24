import { openServerDir } from "../api/bamboo";
import { errorText, toastStore } from "../state/toastStore";

/** 打开服务器目录，打不开时弹提示。只在桌面端用。 */
export async function openServerDirectory() {
  try {
    await openServerDir();
  } catch (reason) {
    toastStore.push({ kind: "error", title: "打不开服务器目录", body: errorText(reason), icon: "folder" });
  }
}
