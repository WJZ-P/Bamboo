import { errorText, toastStore } from "../state/toastStore";

/** 做一件事，没做成就弹一条说为什么。回答做没做成。 / Runs something and says why when it fails. */
export async function told(work: Promise<unknown>, title: string) {
  try {
    await work;
    return true;
  } catch (reason) {
    toastStore.push({ kind: "error", title, body: errorText(reason), icon: "warning" });
    return false;
  }
}
