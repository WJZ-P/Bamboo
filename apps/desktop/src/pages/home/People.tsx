import { memo } from "react";
import styled from "styled-components";

import type { PlayerInfo } from "../../api";
import { hrefTo } from "../../app/route";
import { n, t } from "../../i18n";
import { living, useWatch } from "../../state/live";
import { players } from "../../state/players";
import { server, usePhase } from "../../state/server";
import { timeline } from "../../state/timeline";
import { Count, cut, Dim, Empty, Head, Hearts, Line, Link, media, nudge, Ping, Skeleton, Stack, tip, Window } from "../../ui";
import { InviteButton, useAddresses } from "./address";
import { dimName } from "./words";

const SHOWN = 5;

const Folk = styled.li`
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 10px;
  border: 2px solid transparent;
  background: rgb(0 0 0 / 0.34);

  & + & {
    margin-top: 4px;
  }

  & > div {
    flex: 1;
    min-width: 0;
  }

  & > div > div {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 2px;
  }

  & b {
    flex: 0 1 auto;
    ${cut}
  }

  ${media.mouse} {
    &:hover {
      border-color: #ffffff;
      background: rgb(255 255 255 / 0.12);
      & > img {
        animation: ${nudge} 300ms var(--back);
      }
    }
  }
`;

/** 一个人：头、名字、信号、血量。只有他变了才重画。 */
const One = memo(function One({ player }: { player: PlayerInfo }) {
  const now = living.use((view) => view.byN.get(player.n));
  return (
    <Folk>
      <Head id={player.uuid} />
      <div {...tip(now && { title: player.name, lore: `${dimName(now.dim)} ${now.x}, ${now.z}` })}>
        <div>
          <b>{player.name}</b>
          {now && <Ping ms={now.pingMs} />}
        </div>
        {now?.health != null && <Hearts value={now.health} max={now.maxHealth ?? 20} label={t(`${player.name} 的血量`, `${player.name}'s health`)} />}
      </div>
      <Link tone="stone" size="small" href={hrefTo("players", player.uuid)} aria-label={t(`管理 ${player.name}`, `Manage ${player.name}`)}>{t("管理", "Manage")}</Link>
    </Folk>
  );
});

/** 上次开着时来过谁，按最近来的排。 */
function LastTime() {
  const events = timeline.use((view) => view.events);
  const since = events.find((event) => event.kind === "started")?.id ?? Infinity;
  const came = new Map(events.flatMap((event) => (event.kind === "joined" && event.id > since ? [[event.uuid, event.name] as const] : [])));
  if (!came.size) return null;
  return (
    <Stack $gap={8}>
      <Dim>{t(`上次开着时来过 ${came.size} 个人`, `${n(came.size, "player")} came last time`)}</Dim>
      <Line $gap={8}>
        {[...came].slice(0, 12).map(([uuid, name]) => (
          <a key={uuid} href={hrefTo("players", uuid)} {...tip(name)}><Head id={uuid} name={name} size={32} away /></a>
        ))}
      </Line>
    </Stack>
  );
}

/** 右边：在玩的人。没人时说怎么把人叫来。 */
export function People() {
  useWatch("players");
  const phase = usePhase();
  const list = players.use((view) => view.list);
  const most = server.use((view) => view.snapshot?.maxPlayers);
  const give = useAddresses()?.give;
  if (!phase) return <Window title={t("在玩的人", "Playing now")}><Skeleton rows={4} /></Window>;
  if (phase !== "running") {
    return (
      <Window title={t("在玩的人", "Playing now")}>
        <Stack>
          <Dim>{t("开服以后，进来的人会站在这里。", "Once the server runs, whoever joins stands here.")}</Dim>
          <LastTime />
        </Stack>
      </Window>
    );
  }
  return (
    <Window title={t("在玩的人", "Playing now")} aside={<span><Count value={list.length} /> / {most}</span>}>
      {list.length === 0 ? (
        <Empty
          icon="head"
          title={t("还没人来", "Nobody is here yet")}
          note={give ? t("把邀请发给朋友，照着填就能进来。", "Send friends the invitation; it says what to enter.") : t("看看朋友该填什么地址。", "See which address friends need.")}
        >
          {give && <InviteButton address={give} size="small" />}
        </Empty>
      ) : (
        <Stack $gap={10}>
          <ul>{list.slice(0, SHOWN).map((player) => <One key={player.n} player={player} />)}</ul>
          {list.length > SHOWN && <Link tone="stone" size="small" wide href={hrefTo("players")}>{t(`还有 ${list.length - SHOWN} 个人`, `${list.length - SHOWN} more`)}</Link>}
        </Stack>
      )}
    </Window>
  );
}
