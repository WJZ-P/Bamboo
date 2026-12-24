import type { ReactNode } from "react";
import styled from "styled-components";

import type { LagCause, LagDetail } from "../../api";
import { linkTo } from "../../app/route";
import { formatClock, formatMs, formatSpan, formatTenth, formatWhen, t } from "../../i18n";
import { useQuiet } from "../../state/live";
import { lag } from "../../state/performance";
import { Button, Dim, Facts, Icon, Line, Link, useNow, Window } from "../../ui";
import { type Here, mapLink, visit } from "./address";
import type { Isle } from "./isles";
import { explain, isWork, placeName, sideNotes, spotAt, spotSays } from "./words";

const Verdict = styled.p`
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 10px;

  &[data-bad] { color: var(--bad); }
  & > span { min-width: 0; overflow-wrap: anywhere; }
`;

const More = styled.div`
  display: grid;
  gap: 8px;
  margin-top: 12px;
  overflow-wrap: anywhere;
`;

/** 这条建议说到的设置、插件在哪改。 / Where the advice can be carried out. */
function Remedy({ cause }: { cause: LagCause }) {
  const cost = cause.kind === "work" ? cause.cost : null;
  if (cause.kind === "plugin" || cost === "plugins") return <Link tone="stone" size="small" icon="plugin" {...linkTo("plugins")}>{t("去看插件", "Open plugins")}</Link>;
  if (cause.kind === "generating" || cost === "chunks" || cost === "sending") return <Link tone="stone" size="small" icon="gear" {...linkTo("settings", "basic", "viewDistance")}>{t("去调视距", "Change the view distance")}</Link>;
  if (cost === "growth") return <Link tone="stone" size="small" icon="gear" {...linkTo("settings", "play", "simulationDistance")}>{t("去调模拟距离", "Change the simulation distance")}</Link>;
  if (cost === "other") return <Link tone="stone" size="small" icon="gear" {...linkTo("settings", "logging", "logLevel")}>{t("去调日志级别", "Change the log level")}</Link>;
  return null;
}

/** 一次卡顿：哪里、为什么、怎么办。 */
function Detail({ detail, isles, here }: { detail: LagDetail; isles: readonly Isle[]; here: Here }) {
  const isle = isles.find(({ id }) => id === detail.island);
  // 是机器的事时，指着哪一处都是冤枉。 / When the machine is at fault no spot is to blame.
  const spot = isWork(detail) ? detail.spots[0] : undefined;
  const on = spot ? { dim: spot.dimension, x: spot.x, z: spot.z } : isWork(detail) && isle?.at && { dim: isle.dim, ...isle.at };
  const [first, ...rest] = detail.causes.map((cause) => ({ cause, ...explain(cause) }));
  return (
    <>
      <Facts
        items={[
          [t("哪里", "Where"), <>{placeName(detail.place, isle?.name)}{spot && t(`。最费时间的在 ${spotAt(spot)} 一带`, `. The costliest spot is around ${spotAt(spot)}`)}</>],
          [t("为什么", "Why"), <>{first.why}{spot && first.cause.kind === "work" && spotSays(spot) && <><br /><Dim>{spotSays(spot)}</Dim></>}</>],
          [t("怎么办", "What to do"), first.todo],
          ...rest.map(({ why, todo }): [ReactNode, ReactNode] => [t("还有", "Also"), <>{why}<br /><Dim>{todo}</Dim></>]),
        ]}
      />
      <Line style={{ marginTop: 12 }}>
        {on && <Link tone="stone" size="small" icon="map" {...linkTo(...mapLink(on.dim, on.x, on.z))}>{t("在世界地图上看", "Show on the map")}</Link>}
        <Remedy cause={first.cause} />
        <Button size="small" icon="clock" onClick={() => visit(here, detail.sinceMs)}>{t("看那段曲线", "See it in the history")}</Button>
      </Line>
    </>
  );
}

/** 卡不卡，为什么。没事时只有一句话。 / Whether it lags and why, in one line when all is well. */
export function Report({ isles, budget, here, still }: { isles: readonly Isle[]; budget: number; here: Here; still: string | null }) {
  const report = lag.use((value) => value);
  const quiet = useQuiet();
  const now = useNow();
  const stuck = isles.filter(({ state }) => state === "stuck");
  const busiest = isles.reduce<Isle | null>((most, isle) => (most && most.busyMs >= isle.busyMs ? most : isle), null);
  const times = busiest && busiest.busyMs > 0 ? budget / busiest.busyMs : 0;
  const notes = report ? sideNotes(report) : [];
  const current = report?.now;
  const stopped = stuck.length > 0 && (
    <Verdict data-bad="" role="status">
      <Icon name="warning" />
      <span>
        {t(`${stuck[0].name}的一刻跑了 ${formatSpan(stuck[0].ageMs)}还没完，别的岛照常。`, `${stuck[0].name}: one tick has been running for ${formatSpan(stuck[0].ageMs)}. Other islands go on. `)}
        {!current && t("原因要等它跑完才知道", "The cause is known once it ends")}
      </span>
    </Verdict>
  );
  const last = report?.last;
  return (
    <Window title={t("卡不卡", "Is it lagging?")}>
      {current ? (
        <>
          {stopped}
          <Verdict data-bad="" role="status">
            <Icon name="warning" />
            <span>{t(
              `正在卡，${formatClock(current.sinceMs)} 开始的，已经 ${formatSpan(Math.max(0, now - current.sinceMs))}。一刻要 ${formatMs(current.tickMs)}，只有 ${formatTenth(current.tps)} TPS`,
              `Lagging since ${formatClock(current.sinceMs)}, ${formatSpan(Math.max(0, now - current.sinceMs))} so far. A tick takes ${formatMs(current.tickMs)}, only ${formatTenth(current.tps)} TPS`,
            )}</span>
          </Verdict>
          <Detail detail={current} isles={isles} here={here} />
        </>
      ) : stuck.length ? stopped : (
        <Verdict role="status">
          <Icon name={quiet ? "warning" : still ? "night" : report ? "check" : "clock"} />
          <span>
            {quiet ? t("说不准，没有新数据", "No telling without news") : still ?? (!report
              ? t("刚开服，看上半分钟才说得准", "Just started. It takes half a minute to tell")
              : t("不卡。", "No lag. ") + (busiest && times >= 1.2
                ? t(`最忙的是${busiest.name}，一刻 ${formatMs(busiest.busyMs)}，再忙 ${formatTenth(times)} 倍才会卡`, `Busiest: ${busiest.name}, ${formatMs(busiest.busyMs)} per tick, with room for ${formatTenth(times)} times that`)
                : busiest ? t(`不过${busiest.name}快满了，一刻 ${formatMs(busiest.busyMs)}`, `Nearly full, though: ${busiest.name}, ${formatMs(busiest.busyMs)} per tick`) : ""))}
          </span>
        </Verdict>
      )}
      {(notes.length > 0 || report?.hitch || (!current && last)) && (
        <More>
          {!current && last && (
            <section aria-label={t("上一次卡", "The last lag")}>
              <p style={{ marginBottom: 6 }}><Dim>{t(
                `上一次卡是 ${formatWhen(last.sinceMs)}${last.untilMs ? `，卡了 ${formatSpan(last.untilMs - last.sinceMs)}` : ""}`,
                `It last lagged at ${formatWhen(last.sinceMs)}${last.untilMs ? ` for ${formatSpan(last.untilMs - last.sinceMs)}` : ""}`,
              )}</Dim></p>
              <Detail detail={last} isles={isles} here={here} />
            </section>
          )}
          {report?.hitch && (
            <p>
              {t(`${formatWhen(report.hitch.atMs)} 顿了一下，${formatMs(report.hitch.ms, true)}，${placeName(report.hitch.place)}。`, `A hitch of ${formatMs(report.hitch.ms, true)} at ${formatWhen(report.hitch.atMs)}: ${placeName(report.hitch.place).toLowerCase()}. `)}
              <Button tone="link" onClick={() => visit(here, report.hitch!.atMs)}>{t("看那时的曲线", "See it in the history")}</Button>
            </p>
          )}
          {notes.map((note) => <p key={note}>{note}</p>)}
        </More>
      )}
    </Window>
  );
}
