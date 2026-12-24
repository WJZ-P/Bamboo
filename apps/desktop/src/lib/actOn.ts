import { type PlayerAction, playerAction } from "../api";
import type { ItemName } from "../art/Pix";
import { errorText, toastStore } from "../state/toastStore";

const WHY = {
  offline: "他刚刚下线了。",
  protected: "有个插件不让这么做。",
  noPlace: "要去的地方没有了：那个人刚下线。",
} as const;

/** 对一个在线的人做一件事，做没做成都弹一条说清楚。做成了返回 true。 */
export async function actOn(player: { uuid: string; name: string }, action: PlayerAction, said: { title: string; failed: string; icon: ItemName }) {
  try {
    const { done, failed } = await playerAction([player.uuid], action);
    if (done.includes(player.uuid)) {
      toastStore.push({ kind: "success", title: said.title, body: player.name, avatar: player.uuid });
      return true;
    }
    toastStore.push({ kind: "error", title: said.failed, body: `${player.name}：${WHY[failed[0]?.why ?? "offline"]}`, icon: "warning" });
  } catch (reason) {
    toastStore.push({ kind: "error", title: said.failed, body: errorText(reason), icon: "warning" });
  }
  return false;
}
