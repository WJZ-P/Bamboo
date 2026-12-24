import { useState } from "react";
import styled from "styled-components";

import { linkTo } from "../../app/route";
import { errorText, formatMs, formatNumber, formatSpan, formatTenth, n, t } from "../../i18n";
import { islands, useQuiet } from "../../state/live";
import { Button, clickSound, cut, Dim, Empty, Facts, Head, Icon, Line, Link, media, Notice, Skeleton, Tag, Window, XpBar } from "../../ui";
import { mapLink } from "./address";
import type { Isle } from "./isles";
import { useSurvey } from "./survey";
import { dimensionName, spotAt, spotSays, thingName } from "./words";

const Row = styled.li`
  border: 2px solid transparent;
  background: rgb(0 0 0 / 0.34);

  & + & { margin-top: 4px; }
  &[data-open] { border-color: rgb(255 255 255 / 0.3); }
  ${media.mouse} { &:hover { border-color: var(--edge); background: rgb(255 255 255 / 0.1); } }

  & > button {
    display: grid;
    grid-template-columns: 84px minmax(0, 1fr) 92px;
    align-items: center;
    gap: 14px;
    width: 100%;
    min-height: 62px;
    padding: 6px 10px;
    text-align: start;
  }

  & > button:active { transform: translateY(2px); }
  & > button > b { text-align: end; white-space: nowrap; }
  &[data-state="slow"] > button > b, &[data-state="stuck"] > button > b { color: var(--bad); }

  & > div { display: grid; gap: 12px; padding: 6px 10px 14px; }

  ${media.phone} { & > button { grid-template-columns: 40px minmax(0, 1fr) auto; gap: 10px; } }
`;

const Faces = styled.span`
  display: flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  overflow: hidden;

  ${media.phone} { & > :nth-child(n + 2) { display: none; } }
`;

const Middle = styled.span`
  display: grid;
  gap: 5px;
  min-width: 0;

  & > span { display: flex; align-items: center; gap: 8px; min-width: 0; }
  & > span > span:first-child { ${cut} }
`;

const People = styled.div`
  display: flex;
  flex-wrap: wrap;
  gap: 4px 14px;
`;

const MANY = 24;

/** 点开以后：谁在、有多少东西、最费时间的在哪。 */
function Inside({ isle, budget }: { isle: Isle; budget: number }) {
  const { value: survey, error, busy, again } = useSurvey(isle.id, isle.state !== "stuck");
  const [all, setAll] = useState(false);
  const shown = all ? isle.people : isle.people.slice(0, MANY);
  const spot = survey?.spots[0];
  const place = spot ?? isle.at;
  return (
    <div>
      {isle.state === "stuck" && (
        <Notice tone="bad">
          {t(`这个岛有 ${formatSpan(isle.ageMs)}没跑完一刻了，下面是它卡住以前的样子。别的岛照常。`, `This island has been on one tick for ${formatSpan(isle.ageMs)}. The figures are from before. Other islands go on.`)}
        </Notice>
      )}
      <Facts
        items={[
          [t("有谁", "Who"), shown.length ? (
            <People>
              {shown.map(({ uuid, name }) => <Link key={uuid} {...linkTo("players", uuid)}>{name}</Link>)}
              {isle.people.length > MANY && <Button tone="link" onClick={() => setAll(!all)}>{all ? t("收起来", "Fewer") : t(`还有 ${isle.people.length - MANY} 人`, `${isle.people.length - MANY} more`)}</Button>}
            </People>
          ) : t("没有人", "Nobody")],
          [t("跑得多快", "Speed"), t(`${formatTenth(isle.tps)} TPS，最慢的一刻 ${formatMs(isle.peakMs)}`, `${formatTenth(isle.tps)} TPS, slowest tick ${formatMs(isle.peakMs)}`)],
          isle.queueMs > budget * 0.05 && [t("排队", "Waiting"), t(`每刻等 CPU ${formatMs(isle.queueMs)}`, `${formatMs(isle.queueMs)} per tick for a CPU core`)],
          isle.debt > 0 && isle.state !== "stuck" && [t("落后", "Behind"), t(`${formatNumber(isle.debt)} 刻，慢慢会追上`, `${n(isle.debt, "tick")}, catching up`)],
          [t("实体", "Entities"), isle.entities === null ? t("卡着，等它回来才数得到", "Stuck. It can be counted once it is back") : formatNumber(isle.entities)],
          [t("区块", "Chunks"), t(`${formatNumber(isle.chunks)} 个，在${dimensionName(isle.dim)}`, `${formatNumber(isle.chunks)} in the ${dimensionName(isle.dim)}`)],
          survey && survey.kinds.length > 0 && [t("最多的", "Most common"), survey.kinds.slice(0, 5).map(({ id, count }) => `${thingName(id)} ${formatNumber(count)}`).join(t("、", ", "))],
          spot && [t("最费时间", "Costliest spot"), t(`${spotAt(spot)} 一带，一刻 ${formatMs(spot.ms)}。${spotSays(spot)}`, `Around ${spotAt(spot)}, ${formatMs(spot.ms)} per tick. ${spotSays(spot)}`)],
        ]}
      />
      {error !== null && !busy && <Dim>{t(`里面有什么没数成：${errorText(error)}`, `Could not count what is inside: ${errorText(error)}`)}</Dim>}
      <Line>
        {place && <Link tone="stone" size="small" icon="map" {...linkTo(...mapLink(isle.dim, place.x, place.z))}>{t("在世界地图上看", "Show on the map")}</Link>}
        <Button size="small" busy={busy} onClick={again}>{survey ? t("再数一次", "Count again") : t("数数里面有什么", "Count what is inside")}</Button>
      </Line>
    </div>
  );
}

const SHOWN = 8;

/** 每个岛一条经验条，满了就卡。 / One experience bar per island; a full one lags. */
export function Islands({ isles, opened, onOpen, still }: { isles: readonly Isle[]; opened: number | null; onOpen: (id: number | null) => void; still: string | null }) {
  const { budgetMs, atMs } = islands.use((view) => view);
  const quiet = useQuiet();
  const [all, setAll] = useState(false);
  const shown = all ? isles : isles.filter(({ id, state }, index) => index < SHOWN || id === opened || state !== "ok");
  const gone = atMs > 0 && opened !== null && !isles.some(({ id }) => id === opened);
  return (
    <Window title={t("每个岛各算各的，条满了才卡", "Islands run on their own. A full bar lags")}>
      {gone && (
        <Notice style={{ marginBottom: 10 }} action={<Button size="small" onClick={() => onOpen(null)}>{t("知道了", "OK")}</Button>}>
          {t("刚才看的那个岛不在了：人走了，或者并进了别的岛", "That island is gone. Its players left, or it merged into another")}
        </Notice>
      )}
      {!isles.length ? (
        quiet && !atMs ? <Empty bad title={t("一直没有数据来", "No figures have come in")} />
          : atMs || still
          ? <Empty icon="night" title={t("现在没有岛", "There are no islands now")} note={t("有人进来，他周围就是一个岛", "When someone joins, the land around them becomes an island")} />
          : <Skeleton rows={4} rowHeight={66} />
      ) : (
        <ul>
          {shown.map((isle) => {
            const open = isle.id === opened;
            const part = isle.busyMs / budgetMs;
            const late = isle.ageMs > 3_000;
            return (
              <Row key={isle.id} data-state={isle.state} data-open={open ? "" : undefined}>
                <button type="button" aria-expanded={open} onClick={() => { clickSound(open ? 0.8 : 1.1); onOpen(open ? null : isle.id); }}>
                  <Faces>
                    {isle.people.slice(0, 2).map(({ uuid }) => <Head key={uuid} id={uuid} size={32} />)}
                    {!isle.people.length && <Icon name="grass" />}
                  </Faces>
                  <Middle>
                    <span>
                      <span>{isle.name}</span>
                      {isle.people.length > 2 && <Dim style={{ whiteSpace: "nowrap" }}>{t(`${isle.people.length} 人`, n(isle.people.length, "player"))}</Dim>}
                      {isle.state !== "ok" && <Tag tone="bad">{isle.state === "stuck" ? t("卡住了", "Stuck") : t("慢", "Slow")}</Tag>}
                      {late && isle.state !== "stuck" && <Tag tone="wait">{t(`${formatSpan(isle.ageMs)}前的`, `${formatSpan(isle.ageMs)} old`)}</Tag>}
                    </span>
                    <XpBar value={isle.state === "stuck" ? 1 : part} label="" tone={isle.state === "stuck" || part > 1 ? "bad" : part > 0.8 ? "gold" : "xp"} />
                  </Middle>
                  <b>{isle.state === "stuck" ? t(`${formatSpan(isle.ageMs)}没动`, `${formatSpan(isle.ageMs)}`) : formatMs(isle.busyMs)}</b>
                </button>
                {open && <Inside isle={isle} budget={budgetMs} />}
              </Row>
            );
          })}
        </ul>
      )}
      {(all || shown.length < isles.length) && isles.length > SHOWN && (
        <Line style={{ marginTop: 10 }}>
          <Button size="small" onClick={() => setAll(!all)}>{all ? t("只看前几个", "Show fewer") : t(`还有 ${isles.length - shown.length} 个岛，都好好的`, `${n(isles.length - shown.length, "more island", "more islands")}, all fine`)}</Button>
        </Line>
      )}
    </Window>
  );
}
