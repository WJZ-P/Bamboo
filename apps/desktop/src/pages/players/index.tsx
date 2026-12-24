import { linkTo, useRoute } from "../../app/route";
import { t } from "../../i18n";
import { living, useWatch } from "../../state/live";
import { players } from "../../state/players";

/**
 * 玩家。地址：`#/players/<uuid>` 是打开着的那个人。
 *
 * 从哪取数：
 * - 名单：`state/players` 的 `players`
 * - 每个人现在：`useWatch("players")` 以后 `living.use((v) => v.byN.get(n))`，只有他变了那一行才重画。
 *   `y` 是 null 时只知道在哪个区块（岛卡住了），血量那几个也是 null；`living` 的 `stale` 是多久以前的数；
 *   `useQuiet()` 是三秒多没有新的，写「没有新数据」
 * - 来过的人：`api` 的 `knownPlayers(查什么, 从哪接着, 几个)`，一页一页翻；一个人的详情 `playerDetail(uuid)`
 * - 四份名单：`state/lists` 的 `rosters.useAnswer()`，改用 `changeRoster(…)`，停服时只能看
 * - 对人做事：`api` 的 `playerAction(uuids, …)`，没做成的在回来的 `failed` 里
 *
 * Players. `#/players/<uuid>` is the one opened.
 */
function Row({ n, uuid, name }: { n: number; uuid: string; name: string }) {
  const now = living.use((view) => view.byN.get(n));
  return (
    <li>
      <a {...linkTo("players", uuid)}>{name}</a> {now && `${now.dim} ${now.x} ${now.y ?? "?"} ${now.z} ${now.health ?? "?"}`}
    </li>
  );
}

export default function PlayersPage() {
  useWatch("players");
  const { rest: [open] } = useRoute();
  const people = players.use((view) => view.list);
  return (
    <>
      <h1>{t("玩家", "Players")}</h1>
      {open && <p>{open}</p>}
      <ul>{people.map(({ n, uuid, name }) => <Row key={n} n={n} uuid={uuid} name={name} />)}</ul>
    </>
  );
}
