import styled from "styled-components";

import { formatNumber, t } from "../../i18n";
import { islands, living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { world } from "../../state/world";
import { Dim, Head, Hearts, Icon, Ping, Unseen } from "../../ui";
import { usePicked } from "./crew";
import { islandState, OLD_MS, whereabouts } from "./words";

/**
 * 名单里每秒在变的几格。各自取自己要的那一点，所以谁变了只画谁，整张表不动。
 *
 * The cells that change every second. Each picks only what it shows, so a frame repaints the few that changed.
 */

/** 旧的数画淡。 / Old numbers fade. */
export const Fresh = styled.span`
  display: block;

  &[data-old] {
    opacity: 0.45;
  }
`;

/** 这个人的数是不是旧的：整台没有新数据，或者他那片还没算完。 */
export function useOld(island: number | undefined) {
  const quiet = useQuiet();
  const late = living.use((view) => island !== undefined && (view.stale.get(island) ?? 0) > OLD_MS);
  return quiet || late;
}

/** 名字，管理员带着王冠；底下一排心。 */
export function NameCell({ n, name, opLevel }: { n: number; name: string; opLevel: number }) {
  const now = living.use((view) => view.byN.get(n));
  const quiet = useQuiet();
  const old = useOld(now?.island);
  return (
    <>
      <Name>
        {name}
        {opLevel > 0 && <Icon name="crown" dots={0.5} />}
        {opLevel > 0 && <Unseen>{t("，管理员", ", operator")}</Unseen>}
      </Name>
      <Fresh data-old={old ? "" : undefined}>
        {now?.health != null ? (
          now.dead ? <Dim>{t("死了，还没重生", "Dead, not respawned")}</Dim> : <Hearts value={now.health} max={now.maxHealth ?? 20} />
        ) : (
          <Dim>{now ? t("那边没反应，看不到血量", "No answer there, health unknown") : quiet ? t("没有数据", "No data") : t("刚进来", "Just joined")}</Dim>
        )}
      </Fresh>
    </>
  );
}

const Name = styled.span`
  display: flex;
  align-items: center;
  gap: 8px;

  & > svg {
    flex: none;
  }
`;

const Place = styled(Fresh)`
  overflow: hidden;
  color: var(--dim);
  text-overflow: ellipsis;

  & > b {
    color: #ffd83d;
  }

  & > b[data-stuck] {
    color: var(--bad);
  }
`;

/** 在哪；那边卡着的话说一声。 */
export function WhereCell({ n }: { n: number }) {
  const now = living.use((view) => view.byN.get(n));
  const spawn = world.use((view) => view.info?.spawn);
  const state = islands.use((view) => (now ? view.byId.get(now.island)?.state : undefined)) ?? "ok";
  const old = useOld(now?.island);
  if (!now) return null;
  const trouble = islandState(state);
  return (
    <Place data-old={old ? "" : undefined}>
      {now.y === null && t("大概在", "around ")}
      {whereabouts(now, spawn)}
      {now.asleep && t("，在睡觉", ", asleep")}
      {trouble && <br />}
      {trouble && <b data-stuck={state === "stuck" ? "" : undefined}>{trouble}</b>}
    </Place>
  );
}

export function PingCell({ n }: { n: number }) {
  const ping = living.use((view) => view.byN.get(n)?.pingMs);
  return ping === undefined ? null : <Ping ms={ping} />;
}

/** 名字底下灰色的一句，放不下就省略。 */
export const Below = styled.span`
  display: block;
  overflow: hidden;
  color: var(--dim);
  text-overflow: ellipsis;
`;

const Mark = styled.i`
  display: grid;
  flex: none;
  place-items: center;
  width: 24px;
  height: 24px;
  border: 2px solid #000000;
  background: #2b2e39;
  box-shadow: inset 2px 2px 0 rgb(0 0 0 / 0.5), inset -2px -2px 0 rgb(255 255 255 / 0.2);

  &[data-on] {
    background: #4f9a10;
  }
`;

/** 头像。选人的时候前面多一个勾。 */
export function Face({ uuid, choosing }: { uuid: string; choosing: boolean }) {
  const online = players.use((view) => view.byUuid.has(uuid));
  return (
    <>
      {choosing && <Picked uuid={uuid} />}
      <Head id={uuid} away={!online} />
    </>
  );
}

function Picked({ uuid }: { uuid: string }) {
  const on = usePicked(uuid);
  return (
    <Mark data-on={on ? "" : undefined}>
      {on && <Icon name="check" dots={1} />}
      <Unseen>{on ? t("选上了", "Picked") : t("没选", "Not picked")}</Unseen>
    </Mark>
  );
}

export const people = (count: number) => t(`${formatNumber(count)} 个人`, `${formatNumber(count)} ${count === 1 ? "player" : "players"}`);
