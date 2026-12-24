import { getSnapshot, onServerChanged, onTimelineEvent } from "../api";
import { isPanel, subscribe } from "../api/panel";
import { backups } from "./backups";
import { onJobDone, readJobs, wasCancelled } from "./jobs";
import { startLive } from "./live";
import { readPlayers } from "./players";
import { refreshTimelines, startTimeline } from "./timeline";
import { toastStore } from "./toastStore";
import { readWorld, rules } from "./world";

const quietly = (work: Promise<unknown>) => void work.catch(() => {});

/**
 * 界面起来时调一次：接上名单、世界、大事记、任务这几份数据，再把谁变了要连带谁重取写在一处，页面不用管。
 *
 * Called once. Connects the stores and holds, in one place, what has to be read again when something
 * else changed.
 */
export function startStores() {
  quietly(readPlayers());
  quietly(readWorld());
  quietly(readJobs());
  quietly(startTimeline());
  startLive(getSnapshot().then(({ state }) => state === "running"));

  // 开服、停服时世界不推，要自己再取。 / Starting and stopping push no world.
  let before = "";
  quietly(onServerChanged(({ state }) => {
    if (state === before) return;
    before = state;
    if (state === "running" || state === "stopped") {
      quietly(readWorld());
      rules.touch();
      backups.touch();
    }
  }));
  onJobDone((job) => {
    const { kind, done } = job;
    const what = { backup: "备份", restore: "恢复", verify: null, plugin: null }[kind];
    if (what && done?.ok) {
      toastStore.push(kind === "backup"
        ? { kind: "success", title: "备份好了", icon: "chest" }
        : { kind: "success", title: "世界恢复好了", body: "看好了再开服。原来的世界改名留在服务器目录里。", icon: "chest", sticky: true });
    } else if (what && wasCancelled(job)) {
      toastStore.push({ kind: "info", title: `${what}取消了`, icon: "chest" });
    } else if (what) {
      toastStore.push({ kind: "error", title: `${what}没做成`, body: done?.error?.zh ?? "", icon: "warning" });
    }
    if (kind === "backup" || kind === "restore") backups.touch();
    if (kind === "restore") {
      quietly(readWorld());
      rules.touch();
    }
  });
  quietly(onTimelineEvent((event) => {
    if (event.kind === "backup" || event.kind === "restored") backups.touch();
    if (event.kind === "changed" && event.area === "rule") rules.touch();
  }));
  // 断线期间的名单和世界面板自己补，别的在这里补。 / The panel resends players and world by itself.
  if (isPanel) {
    quietly(subscribe("bamboo://resync", () => {
      quietly(readJobs());
      refreshTimelines();
      rules.touch();
      backups.touch();
    }));
  }
}
