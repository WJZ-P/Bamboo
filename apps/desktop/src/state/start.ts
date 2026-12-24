import { onGap } from "../api/panel";
import { onJobDone, readJobs } from "./jobs";
import { backups, plugins, rosters } from "./lists";
import { startLive } from "./live";
import { readLag, readMetrics, touchHistories } from "./performance";
import { players, readPlayers } from "./players";
import { onServerState, readServer } from "./server";
import { settings } from "./settings";
import { onEvent, refreshTimelines, startTimeline } from "./timeline";
import { readWorld, rules, world } from "./world";

const quietly = (work: Promise<unknown>) => void work.catch(() => {});

/** 全部「变了才推」的再取一次。 / Fetches everything that is only pushed on change. */
function readAll() {
  quietly(readServer());
  quietly(readPlayers());
  quietly(readWorld());
  quietly(readLag());
  quietly(readMetrics());
  quietly(readJobs());
}

/**
 * 界面起来时调一次：接上各个 store，再把谁变了要连带谁重取写在一处。页面不用管这些。
 *
 * Called once. Connects the stores and holds, in one place, what has to be read again when something
 * else changed, so pages need not care.
 */
let started = false;
export function startStores() {
  if (started) return;
  started = true;
  readAll();
  quietly(settings.load());
  quietly(startTimeline());
  startLive();

  onGap(() => {
    readAll();
    refreshTimelines();
    quietly(settings.look());
    [rosters, backups, plugins, rules].forEach((query) => query.touch());
  });
  onServerState((state) => {
    // 开服、停服时世界不推，要自己再取。 / Starting and stopping push no world.
    if (state === "running" || state === "stopped") quietly(readWorld());
    [rosters, backups, plugins, rules].forEach((query) => query.touch());
  });
  onJobDone((job) => {
    if (job.kind !== "verify") backups.touch();
    if (job.kind === "restore") {
      quietly(readWorld());
      rules.touch();
    }
  });
  onEvent((event) => {
    if (event.kind === "roster") rosters.touch();
    else if (event.kind === "backup" || event.kind === "restored") backups.touch();
    else if (event.kind === "plugin") plugins.touch();
    else if (event.kind === "changed" && event.area === "rule") rules.touch();
    // 命令也会改设置文件（/whitelist on、/difficulty）。 / Commands change the files too.
    else if (event.kind === "changed" && event.area === "settings") quietly(settings.look());
  });
  window.setInterval(touchHistories, 60_000);
}

// 在浏览器控制台里看各个 store 现在的样子。 / For looking at the stores from the browser console.
if (import.meta.env.DEV) Object.assign(window, { bambooStores: { players, settings, world } });
