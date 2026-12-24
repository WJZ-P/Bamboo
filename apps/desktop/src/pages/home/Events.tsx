import { memo, useState } from "react";
import styled from "styled-components";

import type { TimelineEvent, TimelineKind } from "../../api";
import { hrefTo, replace, useRoute } from "../../app/route";
import { formatClock, formatDate, formatDay, t } from "../../i18n";
import { changeRoster, rosters } from "../../state/lists";
import { useRunning } from "../../state/server";
import { timeline, timelineOf, type Timeline } from "../../state/timeline";
import { Button, Choices, Dim, Empty, Icon, Link, media, Skeleton, Stack, toast, useNow, When, Window } from "../../ui";
import { ReportButton } from "./Report";
import { tell } from "./words";

const Row = styled.li`
  display: flex;
  align-items: center;
  gap: 4px 12px;
  min-height: 40px;
  padding: 4px 10px;
  background: rgb(0 0 0 / 0.34);

  & + & {
    margin-top: 2px;
  }

  /* 图标大小不一，都站在同样宽的格子里，字才对得齐。 */
  & > span:first-child {
    flex: none;
    display: grid;
    place-items: center;
    width: 32px;
  }

  & > p {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  & > time {
    flex: none;
    color: var(--dim);
  }

  &[data-tone="bad"] > p { color: var(--bad); }
  &[data-tone="good"] > p { color: #c8ff8f; }
  &[data-tone="wait"] > p { color: #ffe98a; }

  & a {
    text-decoration: none;
  }

  ${media.mouse} {
    & a:hover {
      text-decoration: underline;
      text-decoration-thickness: 2px;
      text-underline-offset: 4px;
    }
  }

  ${media.phone} {
    flex-wrap: wrap;
    align-items: start;
    min-height: 44px;
    padding: 8px;
    & > button {
      margin-left: 44px;
    }
  }
`;

/** 不在白名单里、刚想进来的那个人：一下就加上。 */
function LetIn({ uuid, name }: { uuid: string; name: string }) {
  const running = useRunning();
  const { value } = rosters.useAnswer();
  const [busy, setBusy] = useState(false);
  if (!running || !value?.whitelistOn || value.whitelist.some((each) => each.id === uuid)) return null;
  const add = async () => {
    setBusy(true);
    try {
      await changeRoster({ list: "whitelist", add: true, id: uuid, name });
      toast({ title: t(`${name} 可以进来了`, `${name} can join now`), text: t("加进白名单了，让他再试一次", "Added to the whitelist. Ask them to try again"), icon: "shield" });
    } catch (reason) {
      toast.bad(reason);
      setBusy(false);
    }
  };
  return <Button size="small" busy={busy} onClick={() => void add()}>{t("让他进来", "Let them in")}</Button>;
}

const Event = memo(function Event({ event, clock }: { event: TimelineEvent; clock?: boolean }) {
  const { icon, text, tone, href } = tell(event);
  return (
    <Row data-tone={tone}>
      <span><Icon name={icon} /></span>
      <p>{href ? <Link href={href}>{text}</Link> : text}</p>
      {event.kind === "refused" && event.reason === "whitelist" && event.uuid && event.name && <LetIn uuid={event.uuid} name={event.name} />}
      {(event.kind === "crashed" || event.kind === "islandDead") && event.report && <ReportButton name={event.report} />}
      {clock ? <time dateTime={new Date(event.atMs).toISOString()} title={formatDate(event.atMs)}>{formatClock(event.atMs)}</time> : <When at={event.atMs} />}
    </Row>
  );
});

const Trouble = ({ from }: { from: Timeline }) => (
  <Empty bad title={t("读不到大事记", "Cannot read what happened")}>
    <Button size="small" onClick={() => void from.refresh()}>{t("再试一次", "Try again")}</Button>
  </Empty>
);

const FEW = 6;

/** 总览上的最近几条。 */
export function Lately() {
  const { events, ready, error, more } = timeline.use((view) => view);
  return (
    <Window
      title={t("刚才发生了什么", "What just happened")}
      aside={(more || events.length > FEW) && <Link href={hrefTo("home", "events")}>{t("看以前的", "See older")}</Link>}
    >
      {!ready ? (error ? <Trouble from={timeline} /> : <Skeleton rows={4} />)
        : events.length === 0 ? <Dim>{t("还没发生过什么。谁来过、备份好了、哪里卡过，都会记在这里。", "Nothing yet. Visitors, backups and lag will be noted here.")}</Dim>
        : <ol>{events.slice(0, FEW).map((event) => <Event key={event.id} event={event} />)}</ol>}
    </Window>
  );
}

const SORTS = ["all", "people", "trouble", "backups", "changes"] as const;
type Sort = (typeof SORTS)[number];
const KINDS: Record<Exclude<Sort, "all">, TimelineKind[]> = {
  people: ["joined", "left", "refused", "said"],
  trouble: ["crashed", "lag", "hitch", "islandDead"],
  backups: ["backup", "restored"],
  changes: ["started", "stopped", "changed", "roster", "plugin"],
};

const Day = styled.h3`
  margin: 14px 0 6px;

  li:first-child > & {
    margin-top: 0;
  }
`;

function Book({ from }: { from: Timeline }) {
  from.useOpen();
  const { events, ready, error, more, loading } = from.use((view) => view);
  const now = useNow();
  if (!ready) return error ? <Trouble from={from} /> : <Skeleton rows={8} />;
  if (!events.length) return <Empty icon="sign" title={t("这一类还没有。", "None of these yet.")} />;
  const days: [name: string, events: TimelineEvent[]][] = [];
  for (const event of events) {
    const name = formatDay(event.atMs, now);
    if (days.at(-1)?.[0] !== name) days.push([name, []]);
    days.at(-1)![1].push(event);
  }
  return (
    <>
      <ol>
        {days.map(([name, list]) => (
          <li key={name}>
            <Day>{name}</Day>
            <ol>{list.map((event) => <Event key={event.id} event={event} clock />)}</ol>
          </li>
        ))}
      </ol>
      {more
        ? <Button wide busy={loading} onClick={() => void from.older()}>{error ? t("没读到，再试一次", "That failed. Try again") : t("再往前", "Older")}</Button>
        : <Dim>{t("再往前就没有了。", "That is all there is.")}</Dim>}
    </>
  );
}

const Wide = styled.div`
  display: grid;
  gap: 14px;
  max-width: 880px;
  margin: 0 auto;

  & > h1 {
    text-align: center;
  }
`;

/** 全部大事记，`#/home/events/<哪一类>`。 / The whole timeline. */
export function AllEvents() {
  const { rest } = useRoute();
  const sort = SORTS.find((each) => each === rest[1]) ?? "all";
  return (
    <Wide>
      <h1>{t("大事记", "What happened")}</h1>
      <div><Link tone="stone" size="small" icon="back" href={hrefTo("home")}>{t("总览", "Overview")}</Link></div>
      <Window label={t("大事记", "What happened")}>
        <Stack>
          <Choices<Sort>
            label={t("看哪些", "Show")}
            value={sort}
            options={[
              { value: "all", label: t("全部", "All") },
              { value: "people", label: t("人", "People") },
              { value: "trouble", label: t("卡过、出错", "Trouble") },
              { value: "backups", label: t("备份", "Backups") },
              { value: "changes", label: t("开停和改动", "Starts and changes") },
            ]}
            onChange={(next) => replace("home", "events", next)}
          />
          <Book key={sort} from={sort === "all" ? timeline : timelineOf(...KINDS[sort])} />
        </Stack>
      </Window>
    </Wide>
  );
}
