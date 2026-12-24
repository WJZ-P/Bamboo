import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import styled from "styled-components";

import type { LogLine } from "../../api";
import { go, linkTo, replace, useRoute } from "../../app/route";
import { logText, protectLog } from "../../components/console/logSelection";
import { errorText, formatBytes, formatDate, formatDay, formatNumber, n, t } from "../../i18n";
import { logs } from "../../state/logs";
import { players } from "../../state/players";
import { usePhase } from "../../state/server";
import { settings } from "../../state/settings";
import { usePhone } from "../../theme";
import {
  Button, copyText, Empty, IconButton, Link, media, MenuButton, onDark, Pick, scroll, SearchInput, TabPanel, Tabs, Tag, Unseen,
} from "../../ui";
import { answers, forget, history } from "./answers";
import { dayOf, days, dayStart, useDay } from "./days";
import { doorLine, doors } from "./door";
import { Lines, type Tone } from "./Lines";
import { Quick } from "./Quick";
import { isChat, isReply, isSent, sieve, sifter, type Tab } from "./sift";
import { Typing, type TypingHandle } from "./Typing";

/**
 * 控制台：聊天框，底下一行说话、发命令。
 *
 * 地址：`#/console` 是现在的日志；`#/console/2026-12-23` 翻那一天，`?at=<毫秒>` 直接翻到那一刻；
 * `?line=/give …` 把一条命令填进输入框，不替人发。
 *
 * The console. `#/console/<day>?at=<ms>` opens an old log at a moment, and `?line=` fills in a command
 * without sending it.
 */
const Page = styled.div`
  display: flex;
  flex-direction: column;
  gap: 8px;
  height: 100%;
  min-height: 420px;
  max-width: 1240px;
  margin: 0 auto;

  ${media.phone} { min-height: 340px; }
`;

const Chat = styled.div`
  display: grid;
  flex: 1;
  grid-template: "tabs tools" auto "box box" minmax(0, 1fr) / auto minmax(0, 1fr);
  min-height: 0;

  & > [role="tablist"] { grid-area: tabs; }
  & > [role="tabpanel"] { grid-area: box; }

  ${media.narrow} { grid-template: "tools" auto "tabs" auto "box" minmax(0, 1fr) / minmax(0, 1fr); }
`;

const Tools = styled.div`
  display: flex;
  grid-area: tools;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  min-width: 0;
  padding: 0 0 8px 16px;

  & > :first-child { flex: 1 1 140px; min-width: 0; max-width: 280px; }
  & > [role="combobox"] { width: 168px; }
  & > [role="combobox"] + [role="combobox"] { width: 124px; }

  ${media.narrow} { padding-left: 0; & > :first-child { max-width: none; } }
  ${media.phone} {
    & > [role="combobox"] { width: 112px; padding-inline: 10px; }

    /* 翻旧日志时多一个钟点，搜索自己占一行。 */
    &[data-day] { flex-wrap: wrap; }
    &[data-day] > :first-child { flex-basis: 100%; }
    &[data-day] > [role="combobox"] { flex: 1; }
  }
`;

const Strip = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 12px;
  padding: 6px 8px 6px 14px;
  border: 2px solid #000000;
  background: rgb(0 0 0 / 0.78);
  ${onDark}

  & > span { color: var(--dim); overflow-wrap: anywhere; }
  & > div { display: flex; flex-wrap: wrap; gap: 8px; margin-left: auto; }
`;

const Said = styled.section`
  position: relative;
  max-height: min(180px, 26dvh);
  padding: 6px 52px 8px 14px;
  border: 2px solid #000000;
  background: rgb(12 26 34 / 0.92);
  box-shadow: inset 4px 0 0 #3f9ab8;
  ${scroll}
  ${onDark}

  &[data-bad] { background: rgb(44 14 12 / 0.92); box-shadow: inset 4px 0 0 #ff5a4a; }

  & > p { color: #7fd8ff; overflow-wrap: anywhere; }
  & > p + pre { margin-top: 0; }
  & > pre { overflow-wrap: anywhere; white-space: pre-wrap; font: inherit; }
  & > pre[data-state="bad"] { color: var(--bad); }
  & > pre[data-state="busy"] { color: var(--dim); }
  & > pre + p { margin-top: 6px; }
  & > button { position: absolute; top: 4px; right: 4px; }
`;

const Foot = styled.div`
  display: flex;
  align-items: center;
  gap: 10px;
  ${media.narrow} { flex-direction: column; align-items: stretch; }
`;

const DOOR_TONE = (line: LogLine): Tone => (line.target === "refused" ? "warn" : line.target === "left" ? "info" : "door");
const LOG_TONE = (line: LogLine): Tone =>
  line.level === "ERROR" ? "bad"
  : line.level === "WARN" ? "warn"
  : line.level !== "INFO" ? "faint"
  : isChat(line) ? "chat"
  : isSent(line) ? "me"
  : isReply(line) ? "reply"
  : "info";

const LEVELS = () => ({ ERROR: t("出错", "Error"), WARN: t("警告", "Warning"), INFO: t("平常", "Info"), DEBUG: t("调试", "Debug"), TRACE: t("细节", "Trace") });

/** 命令的结果单独一块，不混在日志里。 */
function Answers() {
  const list = answers.use((value) => value);
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [list]);
  const last = list.at(-1);
  if (!last) return null;
  return (
    <Said ref={box} aria-label={t("刚才发的和结果", "What you sent and what came of it")} data-bad={last.state === "bad" ? "" : undefined} aria-live="polite" tabIndex={0}>
      {list.map(({ id, line, kind, state, output }) => [
        <p key={`${id}-line`}>{kind === "say" ? t(`你说：${line}`, `You said: ${line}`) : line}</p>,
        <pre key={`${id}-out`} data-state={state}>
          {state === "busy" ? t("正在做…", "Working…")
            : output.length ? output.join("\n")
            : state === "ok" ? t("做好了", "Done") : t("没做成", "It did not work")}
        </pre>,
      ])}
      <IconButton size="small" tone="bare" icon="cross" label={t("收起结果", "Hide the result")} onClick={forget} />
    </Said>
  );
}

/** 挑中的那一行：什么时候、哪来的、说到了谁。 */
function Picked({ line, protect, onSource }: { line: LogLine; protect: (text: string) => string; onSource?: (source: string) => void }) {
  const people = players.use((view) => view.list);
  const about = people.filter(({ name }) => line.message.includes(name)).slice(0, 3);
  return (
    <Strip role="group" aria-label={t("挑中的这一行", "The chosen line")}>
      <span>{formatDate(line.timestampMs)}{onSource && ` · ${LEVELS()[line.level]} · ${line.target}`}</span>
      <div>
        {about.map(({ uuid, name }) => <Link key={uuid} tone="stone" size="small" icon="head" {...linkTo("players", uuid)}>{name}</Link>)}
        {onSource && line.target && <Button size="small" onClick={() => onSource(line.target)}>{t("只看同一来源", "Only this source")}</Button>}
        <Button size="small" icon="copy" onClick={() => void copyText(protect(line.message), t("复制好了", "Copied"))}>{t("复制", "Copy")}</Button>
      </div>
    </Strip>
  );
}

const TABS: readonly Tab[] = ["all", "chat", "door", "bad"];
/** 换页再回来还在刚才看的那种。 / Kept while the window is open. */
let lastTab: Tab = "all";

/** 停下打字一会儿才去问后端。 / Wait for a pause in typing before asking the host. */
function useLater<T>(value: T, ms: number) {
  const [late, setLate] = useState(value);
  useEffect(() => {
    const timer = window.setTimeout(() => setLate(value), ms);
    return () => window.clearTimeout(timer);
  }, [value, ms]);
  return late;
}

function save(text: string, name: string) {
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
  link.download = `${name}.txt`;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(link.href), 30_000);
}


export default function ConsolePage() {
  const { rest, query: asked } = useRoute();
  const day = /^\d{4}-\d\d-\d\d$/.test(rest[0] ?? "") ? rest[0] : "";
  const phone = usePhone();
  const phase = usePhase();
  const [tab, setTab] = useState(lastTab);
  const [typed, setTyped] = useState("");
  const [source, setSource] = useState("");
  /** 往上翻着时手里那一份；空的就是跟着最新的走。 */
  const [paused, setPaused] = useState<readonly LogLine[] | null>(null);
  const [picked, setPicked] = useState<number | null>(null);
  const typing = useRef<TypingHandle>(null);
  const secret = settings.useValue("forwardingSecret");
  const known = days.useAnswer();

  const now = typed.trim().toLowerCase();
  const late = useLater(now, 250);
  const query = day ? late : now;
  const by = useMemo(() => ({ tab, query, source }), [tab, query, source]);

  // 实时的。往上翻时留着那一份，日志滚掉旧的也不会把人拽走。
  logs.useLines();
  const live = useMemo(() => sifter(logs.getSnapshot, sieve({ tab, query: now, source }), paused), [tab, now, source, paused]);
  const { shown, held, fresh } = useSyncExternalStore(logs.subscribe, live);

  // 旧的。
  const old = useDay(tab === "door" ? "" : day, by, asked.at ? Number(asked.at) : null);

  // 进出的，从大事记来。 / Comings and goings come from the timeline.
  doors.useOpen();
  const door = doors.use((view) => view);
  const from = day ? dayStart(day) : -Infinity;
  const until = day ? new Date(from + 129_600_000).setHours(0, 0, 0, 0) : Infinity;
  const comings = useMemo(
    () => door.events.map(doorLine).filter(({ timestampMs, message }) => timestampMs >= from && timestampMs < until && message.toLowerCase().includes(now)).reverse(),
    [door.events, from, until, now],
  );
  const missing = tab === "door" && door.more && !door.error && !door.loading && (door.events.at(-1)?.atMs ?? 0) >= from;
  const olderDoors = useCallback(() => {
    if (missing) void doors.older();
  }, [missing]);
  useEffect(() => {
    // 那天还没翻到，或者一条都没对上，接着往前取。 / Keep paging back until the day is reached.
    if (missing && (day || !comings.length)) void doors.older();
  }, [missing, day, comings.length]);
  const [doorFollow, setDoorFollow] = useState(true);

  const isDoor = tab === "door";
  const lines = isDoor ? comings : day ? old.lines : shown;
  const follow = isDoor ? !day && doorFollow : !day && paused === null;

  // 换了看什么就从头来：不留着上一处的选中。 / A different view starts afresh.
  useEffect(() => {
    setPicked(null);
    setPaused(null);
    setDoorFollow(true);
  }, [tab, day, source]);

  useEffect(() => {
    if (asked.line === undefined) return;
    typing.current?.fill(asked.line);
    replace("console", ...rest);
  }, [asked.line]);

  const protect = useCallback((text: string) => protectLog(text, (part) => Boolean(secret) && part.includes(secret!)), [secret]);
  const running = phase === "running";
  const why = phase === "starting" || phase === "restarting" ? t("正在开服，开好了就能发", "Starting. You can send once it is up")
    : phase === "stopping" ? t("正在停服，不能发了", "Stopping. Nothing can be sent")
    : t("没开服，能看日志，不能发", "Stopped. You can read but not send");

  const pickedLine = picked === null ? undefined : lines.find(({ id }) => id === picked);
  const today = dayOf(Date.now());
  const dayOptions = [
    { value: "", label: t("现在", "Now"), note: t("一直跟着最新的", "Follows the newest") },
    ...(known.value ?? []).map(({ day: each, bytes }) => ({ value: each, label: formatDay(dayStart(each) + 43_200_000), note: formatBytes(bytes) })),
  ];
  if (day && !dayOptions.some(({ value }) => value === day)) dayOptions.push({ value: day, label: formatDay(dayStart(day) + 43_200_000), note: "" });

  const nothing = (() => {
    if (isDoor) {
      if (door.error) return <Empty bad title={t("没读到大事记", "Could not read the timeline")} note={errorText(door.error)}><Button onClick={() => void doors.refresh()}>{t("再读一次", "Try again")}</Button></Empty>;
      if (door.loading || missing) return <Empty title={t("正在往前翻…", "Looking back…")} />;
      return now
        ? <Empty icon="search" title={t(`没有人对得上「${typed.trim()}」`, `Nobody matches "${typed.trim()}"`)} />
        : <Empty icon="head" title={day ? t("这天没有人来过", "Nobody came that day") : t("还没有人来过", "Nobody has come yet")} />;
    }
    if (day && old.error) return <Empty bad title={t("这天的日志没读出来", "Could not read this day's log")} note={errorText(old.error)}><Button onClick={old.again}>{t("再读一次", "Try again")}</Button></Empty>;
    if (day && old.loading) return <Empty title={query ? t("正在找，日志大的话要几秒…", "Searching. A large log takes a few seconds…") : t("正在读…", "Reading…")} />;
    if (now || source) {
      return (
        <Empty icon="search" title={now ? t(`没有写着「${typed.trim()}」的`, `Nothing says "${typed.trim()}"`) : t("这个来源没有写过什么", "Nothing from this source")}
          note={!day && t("这里只找手边的一万行，更早的在右上角按天翻", "Only the last ten thousand lines are searched. Pick a day for older ones")}>
          <Button onClick={() => { setTyped(""); setSource(""); }}>{t("不找了", "Clear")}</Button>
          {!day && known.value?.[0] && <Button onClick={() => go("console", known.value![0].day)}>{t("在今天的日志里找", "Search the latest day")}</Button>}
        </Empty>
      );
    }
    if (tab === "bad") return <Empty icon="check" title={t("没有报错", "No errors")} note={t("很好，什么都没坏", "Nothing is broken")} />;
    if (tab === "chat") return <Empty icon="sign" title={t("还没有人说话", "Nobody has said anything")} />;
    return <Empty icon="scroll" title={day ? t("这天没有日志", "No log for this day") : t("还没有日志", "Nothing logged yet")} note={!day && !running && t("开服以后，发生的事都写在这里", "Everything that happens shows up here once it runs")} />;
  })();

  const toEnd = () => {
    setPicked(null);
    if (isDoor) setDoorFollow(true);
    else setPaused(null);
  };
  const over = !day && !follow
    ? <Button size="small" icon="toBottom" onClick={toEnd}>{fresh && !isDoor ? t(`回到最新，又来了 ${formatNumber(fresh)} 条`, `Newest, ${n(fresh, "new line")}`) : t("回到最新", "To the newest")}</Button>
    : day && !isDoor && lines.length > 0 && (old.loading || old.error)
      ? old.error ? <Button size="small" invalid onClick={old.again}>{t("后面没读出来，再试", "Could not read on. Try again")}</Button> : <Tag>{old.seeking ? t("正在翻过去…", "Going there…") : t("正在读…", "Reading…")}</Tag>
      : null;

  const all = () => logText(lines.map((line) => line), (text) => Boolean(secret) && text.includes(secret!));
  return (
    <Page>
      <Unseen as="h1">{t("控制台", "Console")}</Unseen>
      <Chat>
        <Tabs
          id="console"
          label={t("看哪些", "What to show")}
          value={tab}
          onChange={(next) => { lastTab = next; setTab(next); }}
          tabs={TABS.map((id) => ({
            id,
            icon: ({ all: "scroll", chat: "sign", door: "head", bad: "warning" } as const)[id],
            label: { all: t("全部", "All"), chat: t("聊天", "Chat"), door: t("进出", "Joins"), bad: t("报错", "Errors") }[id],
          }))}
        />
        <Tools data-day={day ? "" : undefined}>
          <SearchInput label={phone ? t("找字", "Find") : t("找日志里的字", "Find in the log")} value={typed} onChange={setTyped} />
          <Pick
            label={t("看哪天的", "Which day")}
            value={day}
            options={dayOptions}
            onChange={(next) => (next ? go("console", next) : go("console"))}
          />
          {day && !isDoor && (
            <Pick
              label={t("翻到几点", "Go to an hour")}
              value=""
              disabled={Boolean(query || source || tab !== "all")}
              options={[
                { value: "", label: t("几点", "Time"), disabled: true },
                ...Array.from({ length: 24 }, (_, hour) => ({ value: String(hour), label: `${hour}:00` })),
                { value: "last", label: t("最后", "The end") },
              ]}
              onChange={(next) => old.seek(next === "last" ? "last" : { hour: Number(next) })}
            />
          )}
          <MenuButton
            size="normal"
            icon="more"
            aria-label={t("更多", "More")}
            {...{ "data-square": "" }}
            menuLabel={t("更多", "More")}
            items={[
              { label: t("复制这里的全部", "Copy all shown"), icon: "copy", note: t(`${formatNumber(lines.length)} 行，密码会盖掉`, `${n(lines.length, "line")}, secrets masked`), disabled: !lines.length, onClick: () => void copyText(all(), t("复制好了", "Copied")) },
              { label: t("存成文件", "Save as a file"), icon: "save", disabled: !lines.length, onClick: () => save(all(), `bamboo-${day || today}`) },
              !day && !isDoor && { label: t("清空这里", "Clear this view"), icon: "trash", note: t("只清这个窗口，文件里还有", "Only here, the files stay"), onClick: () => { logs.clear(); setPaused(null); setPicked(null); } },
            ]}
          >
            {null}
          </MenuButton>
        </Tools>
        <TabPanel id="console" tab={tab}>
          <Lines
            key={`${isDoor ? "door" : "log"}-${day}`}
            label={isDoor ? t("谁来过、谁走了", "Who came and went") : day ? t(`${formatDay(dayStart(day) + 43_200_000)}的日志`, `Log of ${formatDay(dayStart(day) + 43_200_000)}`) : t("日志", "Log")}
            lines={lines}
            toneOf={isDoor ? DOOR_TONE : LOG_TONE}
            query={now}
            follow={follow}
            onFollow={day ? undefined : isDoor ? setDoorFollow : (on) => setPaused(on ? null : held)}
            picked={picked}
            onPick={setPicked}
            goTo={day && !isDoor ? old.goTo : null}
            onTop={isDoor ? olderDoors : day ? old.earlier : undefined}
            onEnd={day && !isDoor ? old.later : undefined}
            empty={nothing}
            over={over}
            protect={protect}
          />
        </TabPanel>
      </Chat>
      {source && !isDoor && (
        <Strip>
          <span>{t(`只看 ${source}`, `Only ${source}`)}</span>
          <div><Button size="small" icon="cross" onClick={() => setSource("")}>{t("都看", "Show all")}</Button></div>
        </Strip>
      )}
      {pickedLine && <Picked line={pickedLine} protect={protect} onSource={isDoor || source ? undefined : setSource} />}
      <Answers />
      <Foot>
        <Typing ref={typing} off={!running} why={why} />
        <Quick off={!running} onFill={(text) => typing.current?.fill(text)} typed={() => history()[0] ?? ""} />
      </Foot>
    </Page>
  );
}
