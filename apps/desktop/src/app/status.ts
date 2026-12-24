import { useSyncExternalStore } from "react";

import { link } from "../api/panel";
import { t } from "../i18n";
import { useQuiet } from "../state/live";
import { lag } from "../state/performance";
import { players } from "../state/players";
import { type Phase, phaseOf, server } from "../state/server";
import { hrefTo } from "./route";

/** 顶栏、标签页标题用的一句话：现在怎么样，不对劲的排在前面。 / One line on how things are, trouble first. */
export interface Status {
  text: string;
  tone: "good" | "wait" | "bad" | "off";
  /** 点它去看哪一页。 */
  href: string;
}

export const phaseName = (phase: Phase) => ({
  stopped: t("没开服", "Stopped"),
  starting: t("正在开服", "Starting"),
  running: t("运行中", "Running"),
  stopping: t("正在存盘停服", "Saving and stopping"),
  restarting: t("正在重启", "Restarting"),
})[phase];

const inPlay = (count: number) =>
  count ? t(`${count} 个人在玩`, `${count} playing`) : t("没人在玩", "nobody on");

export function useStatus(): Status {
  const phase = server.use(phaseOf);
  const error = server.use((view) => view.error);
  const problem = server.use((view) => view.snapshot?.problem);
  const planned = server.use((view) => view.snapshot?.restartPlanned);
  const count = players.use((view) => view.list.length);
  const slow = lag.use((report) => report?.now);
  const quiet = useQuiet();
  const connected = useSyncExternalStore(link.subscribe, link.getSnapshot);
  const home = hrefTo("home");
  if (!connected) return { text: t("和面板断开了", "Not connected"), tone: "bad", href: home };
  if (!phase) {
    return error
      ? { text: t("读不到服务器的状态", "Cannot read the server's state"), tone: "bad", href: home }
      : { text: t("正在看服务器怎么样", "Looking at the server"), tone: "wait", href: home };
  }
  if (phase === "stopped") {
    if (!problem) return { text: t("没开服，现在进不来", "Stopped, nobody can join"), tone: "off", href: home };
    const text = {
      failed: t("上次出错停了", "It stopped with an error"),
      unsaved: t("上次没存完就停了", "It stopped before saving everything"),
      killed: t("上次被强行关掉了", "It was killed last time"),
    }[problem.kind];
    return { text, tone: "bad", href: home };
  }
  if (phase !== "running") return { text: phaseName(phase), tone: "wait", href: home };
  if (quiet) return { text: t("好几秒没有新数据了", "No news for several seconds"), tone: "bad", href: hrefTo("perf") };
  if (slow) {
    const text = slow.place.kind === "area"
      ? t(`有一处卡，每秒只有 ${Math.round(slow.tps)} 刻`, `One area is slow, ${Math.round(slow.tps)} TPS`)
      : t(`整台都卡，每秒只有 ${Math.round(slow.tps)} 刻`, `All of it is slow, ${Math.round(slow.tps)} TPS`);
    return { text, tone: "bad", href: hrefTo("perf") };
  }
  if (planned) return { text: t(`等没人了就重启，${inPlay(count)}`, `Restarts once empty, ${inPlay(count)}`), tone: "wait", href: home };
  return { text: t(`一切正常，${inPlay(count)}`, `All is well, ${inPlay(count)}`), tone: "good", href: home };
}
