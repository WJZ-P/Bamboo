import { errorText, t } from "../../i18n";
import { islands, useWatch } from "../../state/live";
import { useWorldClock, world } from "../../state/world";

/**
 * 世界和备份。地址：`#/world`、`#/world/rules`、`#/world/backups`。
 *
 * 从哪取数：
 * - 世界：`state/world` 的 `world`；停着时从存档读，读不出来原因在 `world` 的 `error` 里，要给人看
 *   （那时别开服，先从备份恢复）；还没有世界时 `info.source` 是 `none`
 * - 几点了：`useWorldClock()`，自己会往前走
 * - 规则：`rules.useAnswer()`；改世界、改规则都用 `alterWorld(…)`，回来就是改完的样子
 * - 地图：`api` 的 `mapIndex(维度)` 隔几秒问一次（`pending` 不是 0 时一两秒，平时 5–10 秒；它平时常是 2、3，
 *   不是错）、`mapTile(…)` 给 `ImageBitmap | null`，null 过一会儿再问；`world` 变了手上的瓦片全扔掉
 * - 玩家和岛标在地图上：`useWatch("players", "islands")` 以后看 `living`、`islands`，岛的 `cells` 是方块坐标的格子
 * - 备份：`state/lists` 的 `backups.useAnswer()` → `{ list, status }`；开始用 `state/jobs` 的
 *   `begin(createBackup(name))`，进度外壳会画，自己要看用 `jobs`；下载 `revealBackup(name)` 有 `url` 就 `location.href = url`
 *
 * The world and its backups.
 */
export default function WorldPage() {
  useWatch("players", "islands");
  const { info, error } = world.use((view) => view);
  const clock = useWorldClock();
  const count = islands.use((view) => view.byId.size);
  return (
    <>
      <h1>{t("世界", "World")}</h1>
      {error != null && <p>{errorText(error)}</p>}
      {info && clock && <p>{info.name} {info.seed} {clock.day} {clock.dayTime} {info.weather} {info.difficulty} {count}</p>}
    </>
  );
}
