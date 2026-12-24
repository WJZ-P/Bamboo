import { createBackup } from "../api";
import { errorText, formatPeople, t } from "../i18n";
import { begin } from "../state/jobs";
import { players } from "../state/players";
import { cancelPlannedRestart, forceStop, restart, server, start, stop } from "../state/server";
import { world } from "../state/world";
import { ask, toast } from "../ui";

/**
 * 开、停、重启、备份，按了就做，没做成弹一条说为什么。顶栏、全局搜索、总览都叫这一份。
 * 做成了的那一声由 `announce.ts` 说，别处按的也听得到，所以这里不说。
 *
 * Start, stop, restart and back up, saying why when it fails. `announce.ts` tells the good news,
 * which then also covers what other windows do.
 */
const told = async (work: Promise<unknown>, title: string) => {
  try {
    await work;
    return true;
  } catch (error) {
    toast.bad({ title, text: errorText(error) });
    return false;
  }
};

export const startNow = () => told(start(), t("没开起来", "It did not start"));
export const stopNow = () => told(stop(), t("没停下来", "It did not stop"));
export const restartNow = () => told(restart(), t("没重启成", "The restart failed"));
export const restartLater = () => told(restart(true), t("没安排上", "Could not plan the restart"));
export const cancelRestart = () => told(cancelPlannedRestart(), t("没取消掉", "Could not cancel"));
export const backUpNow = () => {
  const name = world.get().info?.name;
  return name ? told(begin(createBackup(name)), t("没备份成", "The backup failed")) : Promise.resolve(false);
};

/** 谁会被断开，写给确认的人看。 / Who gets disconnected. */
export function whoLeaves() {
  const names = players.get().list.map(({ name }) => name);
  return names.length
    ? t(`在玩的 ${formatPeople(names)} 会断开。`, `${formatPeople(names)} will be disconnected.`)
    : t("现在没人在玩。", "Nobody is playing.");
}

/** 从菜单、搜索里停：弹一个要按住的确认。直接放按钮的地方用 `HoldButton` 加 {@link stopNow}。 */
export const askStop = () => ask({
  title: t("停止服务器？", "Stop the server?"),
  note: t(`先把世界存好再停。${whoLeaves()}`, `The world is saved first. ${whoLeaves()}`),
  confirm: t("按住停止", "Hold to stop"),
  danger: true,
  run: stop,
});
export const askRestart = () => ask({
  title: t("现在重启？", "Restart now?"),
  note: t(`世界会先存好，一会儿就开回来。${whoLeaves()}`, `The world is saved first and the server comes right back. ${whoLeaves()}`),
  confirm: t("重启", "Restart"),
  // 不等它开回来，进度顶栏上看得到。 / The top bar shows how it goes.
  run: () => void restartNow(),
});
export const askForce = () => ask({
  title: t("不等存盘了？", "Quit without saving?"),
  note: t("还没写进硬盘的改动会丢掉，可能是最近几分钟的。真的卡住了才用。", "Changes not written yet are lost, perhaps several minutes of them. Only for a save that hangs."),
  confirm: t("按住直接停", "Hold to quit now"),
  danger: true,
  run: forceStop,
});
export const canBackUp = () => server.get().snapshot?.state === "running" || world.get().info?.source === "saved";
