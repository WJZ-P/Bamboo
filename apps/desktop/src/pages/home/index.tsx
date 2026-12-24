import { useWatch } from "../../state/live";
import { players } from "../../state/players";
import { server } from "../../state/server";
import { timeline } from "../../state/timeline";
import { formatWhen, t } from "../../i18n";

/**
 * 总览。这个文件夹归这一页，外壳只要 `index.tsx` 缺省导出一个不带参数的组件。
 *
 * 从哪取数：
 * - 开没开、地址、上次停得不正常：`state/server` 的 `server`、`usePhase()`；开停重启也在那里
 * - 朋友连接的地址：`settings.useValue("publicAddress")`，没填就用 `snapshot.lanAddress`；`lib/address`
 * - 在玩的人：`state/players` 的 `players`；血量、在哪、延迟：`useWatch("players")` 以后看 `living`
 * - 哪里卡：`state/performance` 的 `lag`；TPS：`metrics`
 * - 大事记：`state/timeline` 的 `timeline`，往前翻 `timeline.older()`
 * - 现在备份：`state/jobs` 的 `begin(createBackup(world))`；上次备份：`state/lists` 的 `backups`
 * - 第一次开服：`state/world` 的 `world`，`info.source === "none"`
 *
 * The overview. This folder belongs to the page; the shell only needs the default export.
 */
export default function HomePage() {
  useWatch("players");
  const state = server.use((view) => view.snapshot?.state);
  const people = players.use((view) => view.list);
  const events = timeline.use((view) => view.events);
  return (
    <>
      <h1>{t("总览", "Overview")}</h1>
      <p>{state}</p>
      <ul>{people.map((player) => <li key={player.n}>{player.name}</li>)}</ul>
      <ul>{events.slice(0, 6).map((event) => <li key={event.id}>{formatWhen(event.atMs)} {event.kind}</li>)}</ul>
    </>
  );
}
