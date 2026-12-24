import { formatTenth, t } from "../../i18n";
import { islands, useWatch } from "../../state/live";
import { lag, metrics } from "../../state/performance";

/**
 * 性能。地址：`#/perf`、`#/perf/<岛的编号>`、`#/perf?at=<毫秒>` 是回到那一刻。
 *
 * 从哪取数：
 * - 最近一分钟，每秒一条：`state/performance` 的 `metrics`；没人在线时服务器歇着，`tick.window` 是空的
 * - 正在卡、刚卡过：同一个文件的 `lag`，把原因写成人话的在 `lib/lag`
 * - 24 小时、7 天的曲线：`historyOf("24h").useAnswer()`，null 就断开画，那会儿没开服
 * - 每个岛：`useWatch("islands")` 以后看 `islands`；`entities` 可能是 null（岛卡住了）；数一数里面有什么
 *   `api` 的 `surveyIsland(id)`；`useQuiet()` 是没有新数据
 * - 卡过哪几次：`state/timeline` 的 `timelineOf("lag", "hitch", "islandDead")`，先 `.useOpen()`
 * - 插件占多少：`state/lists` 的 `plugins.useAnswer()`，每个有 `msPerTick`
 * - 崩溃报告：`api` 的 `crashReports()`、`readReport(name)`
 *
 * Performance. `?at=` goes back to a moment.
 */
export default function PerfPage() {
  useWatch("islands");
  const tick = metrics.use((samples) => samples.at(-1)?.tick);
  const now = lag.use((report) => report?.now);
  const all = islands.use((view) => view.byId);
  return (
    <>
      <h1>{t("性能", "Performance")}</h1>
      <p>{tick?.window ? `${formatTenth(tick.window.tps)} TPS` : tick?.phase} {now?.causes[0].kind}</p>
      <ul>{[...all.values()].map((island) => <li key={island.id}>{island.id} {island.dim} {formatTenth(island.busyMs)} {island.state}</li>)}</ul>
    </>
  );
}
