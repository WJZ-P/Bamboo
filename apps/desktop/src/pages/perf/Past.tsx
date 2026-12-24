import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import type { History, HistoryRange, TimelineEvent } from "../../api";
import { linkTo } from "../../app/route";
import { errorText, formatBytes, formatList, formatMs, formatNumber, formatPercent, formatSpan, formatWhen, n, t } from "../../i18n";
import { historyOf } from "../../state/performance";
import { timelineOf } from "../../state/timeline";
import { usePhone } from "../../theme";
import { Button, Chart, type ChartLane, type ChartSpan, Choices, Dim, Empty, Facts, Fold, Line, Link, Skeleton, Unseen, Window } from "../../ui";
import { type Here, mapLink, move, showPast } from "./address";
import { dimensionName, explain, placeName, spotAt, spotSays } from "./words";

const SPAN: Readonly<Record<HistoryRange, number>> = { "10m": 600_000, "1h": 3_600_000, "24h": 86_400_000, "7d": 604_800_000 };
const RANGES = Object.keys(SPAN) as HistoryRange[];
const events = timelineOf("lag", "hitch", "islandDead", "crashed");
type Event = Extract<TimelineEvent, { kind: "lag" | "hitch" | "islandDead" | "crashed" }>;

const Holder = styled.div`
  position: relative;

  & > hr {
    position: absolute;
    top: 30px;
    bottom: 0;
    width: 2px;
    margin: 0;
    border: 0;
    background: #ffffff;
    box-shadow: 2px 0 0 rgb(0 0 0 / 0.6);
    pointer-events: none;
  }
`;

const Moment = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 14px;
  margin-top: 12px;
  padding: 8px 12px;
  border: 2px solid #ffffff;
  background: rgb(0 0 0 / 0.5);

  & > p { flex: 1 1 260px; min-width: 0; overflow-wrap: anywhere; }
`;

const both = (a: readonly (number | null)[], b: readonly (number | null)[]) =>
  a.map((value, index) => { const other = b[index]; return value === null ? other : other === null ? value : Math.max(value, other); });

function lanesOf(history: History): ChartLane[] {
  const people = (value: number) => t(`${formatNumber(value)} 人`, n(value, "player"));
  const percent = (value: number) => formatPercent(value / 100);
  return [
    {
      id: "ms", name: t("每刻耗时", "Tick time"), values: history.mspt, peaks: both(history.msptPeak, history.islandPeak), format: (value) => formatMs(value),
      limit: { value: 50, label: t("50 毫秒，过了就卡", "50 ms. Over that it lags") },
    },
    { id: "people", name: t("在线", "Online"), values: history.players, format: people },
    { id: "memory", name: t("内存", "Memory"), values: history.memory, format: formatBytes, tick: (value) => (value ? formatBytes(value) : "0") },
    { id: "cpu", name: t("整机 CPU", "Machine CPU"), values: history.systemCpu, format: percent, tick: percent, max: 100 },
  ];
}

/** 一件事写成一句。 */
function headline(event: Event): string {
  switch (event.kind) {
    case "lag":
      return t(`${explain(event.cause).why}（${placeName(event.place)}）`, `${explain(event.cause).why} (${placeName(event.place)})`);
    case "hitch":
      return t(`顿了一下，${formatMs(event.ms, true)}（${placeName(event.place)}）`, `A hitch of ${formatMs(event.ms, true)} (${placeName(event.place)})`);
    case "islandDead":
      return t(`${dimensionName(event.dim)} ${event.x} ${event.z} 的岛卡死，被放弃了`, `The island at ${event.x} ${event.z} in the ${dimensionName(event.dim)} hung and was given up`);
    case "crashed":
      return {
        killed: t("服务器突然没了：进程被杀掉或者断电", "The server vanished: killed, or the power went out"),
        error: t("服务器出错，自己停了", "The server stopped on an error"),
        watchdog: t("服务器太久没有响应，被强行停掉", "The server did not respond for too long and was stopped"),
        unsaved: t("停服时没有存完", "The server stopped before everything was saved"),
      }[event.reason];
  }
}
const lasted = (event: Event) =>
  event.kind === "lag" ? (event.endedAtMs === null ? t("还在卡", "still lagging") : formatSpan(event.endedAtMs - event.atMs))
  : event.kind === "hitch" ? formatMs(event.ms, true)
  : "";

const spanOf = (event: Event): ChartSpan => {
  const why = headline(event);
  const long = lasted(event);
  return {
    id: String(event.id),
    fromMs: event.atMs,
    toMs: event.kind === "lag" ? event.endedAtMs : event.kind === "hitch" ? event.atMs + event.ms : event.atMs,
    label: [formatWhen(event.atMs), long, why].filter(Boolean).join(t("，", ", ")),
    flag: event.kind === "lag" ? (event.endedAtMs === null ? long : t(`卡了 ${long}`, `Lagged ${long}`))
      : event.kind === "hitch" ? t(`顿了 ${long}`, `Hitch, ${long}`)
      : event.kind === "crashed" ? t("崩溃", "Crash") : t("岛卡死", "Island hung"),
    reason: why,
  };
};

/** 那一刻是哪天，按本地的日子，日志页认它。 */
function logDay(at: number) {
  const date = new Date(at);
  return [date.getFullYear(), date.getMonth() + 1, date.getDate()].map((part) => String(part).padStart(2, "0")).join("-");
}
const LogLink = ({ at }: { at: number }) => <Link tone="stone" size="small" icon="scroll" {...linkTo("console", logDay(at), { at: String(Math.round(at)) })}>{t("看那时的日志", "Log from then")}</Link>;

function Happened({ event, here, open, chart }: { event: Event; here: Here; open: boolean; chart: () => void }) {
  const cause = event.kind === "lag" ? explain(event.cause) : null;
  const spot = event.kind === "lag" ? event.spot : null;
  const at: [string, number, number] | null = spot ? [spot.dimension, spot.x, spot.z] : event.kind === "islandDead" ? [event.dim, event.x, event.z] : null;
  const report = event.kind === "crashed" || event.kind === "islandDead" ? event.report : null;
  const who = event.kind === "crashed" ? event.online : event.kind === "islandDead" ? event.players : [];
  const facts: ([ReactNode, ReactNode] | false)[] = [
    event.kind === "lag" && [t("卡了多久", "How long"), lasted(event)],
    event.kind === "lag" && [t("最慢的一刻", "Slowest tick"), formatMs(event.worstMs)],
    spot !== null && [t("最费时间", "Costliest spot"), t(`${spotAt(spot)} 一带。${spotSays(spot)}`, `Around ${spotAt(spot)}. ${spotSays(spot)}`)],
    cause !== null && [t("怎么办", "What to do"), cause.todo],
    who.length > 0 && [t("当时在的人", "Who was there"), formatList(who)],
    event.kind === "crashed" && event.lastAliveMs !== event.atMs && [t("最后活着", "Last alive"), formatWhen(event.lastAliveMs)],
  ];
  return (
    <Fold
      icon={event.kind === "hitch" ? "clock" : "warning"}
      title={headline(event)}
      end={formatWhen(event.atMs)}
      open={open}
      tone={event.kind === "crashed" || event.kind === "islandDead" ? "bad" : undefined}
      onToggle={() => move(here, { at: open ? null : event.atMs })}
    >
      {facts.some(Boolean) && <Facts items={facts} />}
      <Line>
        <Button size="small" icon="clock" onClick={chart}>{t("看那时的曲线", "See the chart then")}</Button>
        <LogLink at={event.atMs} />
        {at && <Link tone="stone" size="small" icon="map" {...linkTo(...mapLink(...at))}>{t("在世界地图上看", "Show on the map")}</Link>}
        {report && <Button size="small" icon="scroll" onClick={() => move(here, { report })}>{t("看报告", "Read the report")}</Button>}
      </Line>
    </Fold>
  );
}

/** 一段时间的曲线。换一段就是换一个，靠外面给的 `key`：`useAnswer` 只在打开时取。 */
function Curves({ range, here, list, chosen }: { range: HistoryRange; here: Here; list: readonly Event[]; chosen: Event | undefined }) {
  const phone = usePhone();
  const { at } = here;
  const holder = useRef<HTMLDivElement>(null);
  const [plot, setPlot] = useState({ left: 0, width: 0 });
  const { value: history, error, loading } = historyOf(range).useAnswer();
  const lanes = useMemo(() => (history ? lanesOf(history) : []), [history]);
  const spans = useMemo(() => list.map(spanOf), [list]);
  const end = history ? history.fromMs + history.stepMs * history.mspt.length : 0;
  const inside = at !== null && history !== null && at >= history.fromMs && at < end;
  const part = inside ? (at - history.fromMs) / (end - history.fromMs) : 0;
  const empty = history !== null && [history.mspt, history.systemCpu, history.players].every((lane) => lane.every((value) => value === null));

  useLayoutEffect(() => {
    const box = holder.current;
    if (!box) return;
    // 图左边留着写刻度的地方，从图上量，不猜。 / The plot's place is measured, not assumed.
    const read = () => { const own = box.querySelector<HTMLElement>("[role=slider]"); if (own) setPlot({ left: own.offsetLeft, width: own.offsetWidth }); };
    read();
    const watch = new ResizeObserver(read);
    watch.observe(box);
    return () => watch.disconnect();
  }, [history !== null, phone]);

  const index = inside ? Math.floor((at - history.fromMs) / history.stepMs) : -1;
  const then = lanes.flatMap((lane) => { const value = index < 0 ? null : lane.values[index]; return value == null ? [] : [`${lane.name} ${lane.format(value)}`]; });
  return (
    <>
      <Holder ref={holder}>
        {history && !empty ? (
          <>
            <Chart
              label={t("过去的每刻耗时、在线、内存和 CPU", "Tick time, players, memory and CPU over time")}
              from={history.fromMs}
              step={history.stepMs}
              lanes={lanes}
              spans={spans}
              selected={chosen ? String(chosen.id) : null}
              onSelect={(id) => move(here, { at: list.find((event) => String(event.id) === id)?.atMs ?? null })}
              gap={t("没在跑", "Not running")}
              height={phone ? 130 : 170}
            />
            {inside && !chosen && <hr aria-hidden style={{ left: plot.left + Math.round(part * plot.width) }} />}
          </>
        ) : error ? (
          <Empty bad title={t("过去的数没读出来", "Could not read the history")} note={errorText(error)}><Button busy={loading} onClick={() => void historyOf(range).refresh()}>{t("再读一次", "Try again")}</Button></Empty>
        ) : empty ? (
          <Empty icon="clock" title={t("这段时间没开过服", "The server did not run in this time")} note={t("开服以后每秒都会记", "Every second is recorded once it runs")} />
        ) : (
          // 和图一样高，图来了底下的不跳。 / As tall as the chart, so nothing below jumps.
          <div style={{ height: phone ? 496 : 464 }}><Skeleton rows={6} rowHeight={phone ? 82 : 76} /></div>
        )}
      </Holder>
      {at !== null && !chosen && (history || error !== null) && (
        <Moment role="status">
          <p>
            {formatWhen(at)}{t("：", ": ")}
            {then.length ? then.join(t("，", ", "))
              : inside ? t("那会儿没开服", "the server was not running")
              : Date.now() - at > SPAN["7d"] ? t("太久了，曲线只留七天", "too long ago, curves are kept for seven days")
              : t("不在这段里，换长一点的看", "outside this range, pick a longer one")}
          </p>
          <Line>
            <LogLink at={at} />
            <Button size="small" icon="cross" onClick={() => move(here, { at: null })}>{t("回到现在", "Back to now")}</Button>
          </Line>
        </Moment>
      )}
    </>
  );
}

const FIRST = 6;

/** 过去：曲线，底下是卡过、崩过的每一次。 / The past: curves, and every lag and crash under them. */
export function Past({ here }: { here: Here }) {
  const [range, setRange] = useState<HistoryRange>("24h");
  const { at } = here;
  const [many, setMany] = useState(FIRST);
  useEffect(() => {
    // 换到装得下那一刻的最短一段；现在这段看得清就不换。 / The shortest range that holds the moment.
    if (at === null) return;
    const past = Date.now() - at;
    setRange((now) => (past < SPAN[now] * 0.98 && past > SPAN[now] / 30 ? now : RANGES.find((each) => past < SPAN[each] * 0.95) ?? "7d"));
  }, [at]);
  events.useOpen();
  const seen = events.use((view) => view);
  const list = seen.events as readonly Event[];

  // 这段时间里的事没取全就接着往前取。 / Page back until the range is covered.
  const since = Math.min(Date.now() - SPAN[range], at ?? Infinity);
  const short = seen.more && !seen.loading && !seen.error && list.length < 600 && (list.at(-1)?.atMs ?? 0) > since;
  useEffect(() => { if (short) void events.older(); }, [short, list.length]);

  // 选中的那件事总要列出来。 / The chosen one is always listed.
  const chosen = at === null ? undefined : list.find((event) => Math.abs(event.atMs - at) < 1000);
  const shown = list.slice(0, Math.max(many, chosen ? list.indexOf(chosen) + 1 : 0));
  // 别的页的「看那一刻」进来，直接落在这一块。 / A link to a moment lands here, not on top.
  useLayoutEffect(() => { if (at !== null) showPast(false); }, []);

  return (
    <Window
      title={<span id="perf-past" style={{ scrollMarginTop: 40 }}>{t("过去", "The past")}</span>}
      aside={
        <Choices
          label={t("看多久", "How far back")}
          value={range}
          onChange={setRange}
          options={[
            { value: "10m", label: t("10 分钟", "10 min") }, { value: "1h", label: t("1 小时", "1 h") },
            { value: "24h", label: t("24 小时", "24 h") }, { value: "7d", label: t("7 天", "7 days") },
          ]}
        />
      }
    >
      <Curves key={range} range={range} here={here} list={list} chosen={chosen} />
      <section aria-labelledby="perf-happened" style={{ marginTop: 18 }}>
        <h3 id="perf-happened" style={{ marginBottom: 8 }}>{t("卡过、崩过的几次", "Lags and crashes")}</h3>
        {seen.error && !list.length ? (
          <Empty bad title={t("没读出来", "Could not read them")} note={errorText(seen.error)}><Button onClick={() => void events.refresh()}>{t("再读一次", "Try again")}</Button></Empty>
        ) : !seen.ready ? <Skeleton rows={3} rowHeight={52} />
          : !list.length ? <Dim>{t("一次都没有", "None so far")}</Dim>
          : shown.map((event) => <Happened key={event.id} event={event} here={here} open={event === chosen} chart={() => showPast()} />)}
        {(shown.length < list.length || seen.more) && list.length > 0 && (
          <Line style={{ marginTop: 10 }}>
            <Button size="small" busy={seen.loading} onClick={() => { if (shown.length + 20 > list.length) void events.older(); setMany(shown.length + 20); }}>{t("更早的", "Older")}</Button>
          </Line>
        )}
        <Unseen role="status">{chosen ? spanOf(chosen).label : ""}</Unseen>
      </section>
    </Window>
  );
}
