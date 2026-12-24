import { type ReactNode, type Ref, useEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import type { BanDetail, KnownPlayer, PlayerInfo } from "../../api";
import { startNow } from "../../app/power";
import { hrefTo } from "../../app/route";
import { errorText, formatWhen, n as count, t } from "../../i18n";
import { rosters, changeRoster } from "../../state/lists";
import { living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { usePhase } from "../../state/server";
import { NARROW, useMedia } from "../../theme/mode";
import {
  Ago, ask, Button, type Column, Dim, Empty, Icon, Input, Lever, Line, Link, media, Notice, Rows, type RowsHandle, SearchInput, Since,
  Skeleton, type Sort, toast, useNow, Window,
} from "../../ui";
import { pardon, pardonAddress, type Person, quietly, whitelist } from "./act";
import { Below, Face, NameCell, PingCell, WhereCell } from "./cells";
import { crew, endCrew, pickAlso, startCrew, togglePick } from "./crew";
import { askRank, type Doing } from "./dialogs";
import { olderKnown, readKnown, useKnown } from "./known";
import { levelText } from "./words";

/** 五张名单，每张一个窗口：上面找人、加人，下面是表。 / The five lists. */

const Tools = styled.div`
  display: grid;
  flex: none;
  gap: 10px;
  padding: 14px 16px 12px;

  ${media.phone} {
    padding: 12px 12px 10px;
  }
`;
const List = styled.div`
  display: flex;
  flex: 1;
  flex-direction: column;
  min-height: 0;
  padding: 0 16px 16px;

  ${media.phone} {
    padding: 0 12px 12px;
  }
`;

export interface ListProps {
  query: string;
  onQuery: (query: string) => void;
  /** 右边正在看的人。 */
  open: string | null;
  onOpen: (uuid: string) => void;
  onDo: (doing: Doing) => void;
  /** 换到「来过的」。 */
  onKnown: () => void;
  table: Ref<RowsHandle>;
}

const matches = (name: string, query: string) => name.toLowerCase().includes(query.trim().toLowerCase());
/** 旁边就是详情，上下键走到谁就看谁。手机上要按回车才翻过去。 */
const useBeside = () => !useMedia("(max-width: 767px)");

/** 找名字，右边一个「选几个人」。选着的时候换成选了几个。 */
function Finder({ query, onQuery, all, extra }: { query: string; onQuery: (query: string) => void; all: readonly Person[]; extra?: ReactNode }) {
  const on = crew.use((view) => view.on);
  return (
    <Tools>
      <Line $nowrap>
        <SearchInput label={t("找名字", "Find a name")} value={query} onChange={onQuery} />
        {!on && all.length > 1 && (
          <Button onClick={startCrew} hint={t("选上几个人，一起踢、封、传送", "Pick several people to kick, ban or teleport together")}>
            {t("选几个人", "Pick several")}
          </Button>
        )}
      </Line>
      {on && (
        <Line>
          <Button size="small" onClick={() => pickAlso(all)}>{query.trim() ? t("找到的都选上", "Pick all found") : t("全选上", "Pick all")}</Button>
          <Button size="small" onClick={startCrew}>{t("都不选", "Pick none")}</Button>
          <Button size="small" onClick={endCrew}>{t("不选了", "Done picking")}</Button>
        </Line>
      )}
      {extra}
    </Tools>
  );
}

/** 没开服时能看什么、不能做什么。 */
export function StoppedNote({ children }: { children: ReactNode }) {
  return (
    <Notice tone="wait" icon="night" action={<StartButton />}>
      {children}
    </Notice>
  );
}
export function StartButton() {
  const phase = usePhase();
  const starting = phase === "starting" || phase === "restarting";
  return (
    <Button size="small" busy={starting} disabled={phase === "stopping"} onClick={() => void startNow()}>
      {starting ? t("正在开服", "Starting") : phase === "stopping" ? t("正在存盘", "Saving") : t("开服", "Start the server")}
    </Button>
  );
}

// ---------------------------------------------------------------- 在线

/** 人少时一眼看得完，不画能排序的标题。 / Headings to sort by only show up once there is a crowd. */
const MANY = 12;
const infoId = ({ uuid }: PlayerInfo) => uuid;

function onlineColumns(narrow: boolean): Column<PlayerInfo>[] {
  const columns: Column<PlayerInfo>[] = [
    { id: "name", title: t("名字", "Name"), width: "1fr", sortable: true, cell: ({ n, name, opLevel }) => <NameCell n={n} name={name} opLevel={opLevel} /> },
  ];
  if (!narrow) {
    columns.push(
      { id: "where", title: t("在哪", "Where"), width: "1fr", align: "end", cell: ({ n }) => <WhereCell n={n} /> },
      { id: "since", title: t("待了", "Playing"), width: "124px", align: "end", sortable: true, cell: ({ joinedAtMs }) => <Dim><Since at={joinedAtMs} /></Dim> },
    );
  }
  columns.push({ id: "ping", title: t("网络", "Ping"), width: "52px", align: "end", phone: "end", sortable: true, cell: ({ n }) => <PingCell n={n} /> });
  return columns;
}

/** 按延迟排时每 10 秒重排一次，不然名单一直在跳。 */
function useSorted(list: readonly PlayerInfo[], sort: Sort | null) {
  const now = useNow();
  const live = sort?.by === "ping" ? now : 0;
  return useMemo(() => {
    if (!sort) return list;
    const { byN } = living.get();
    const compare = {
      name: (a: PlayerInfo, b: PlayerInfo) => a.name.localeCompare(b.name),
      since: (a: PlayerInfo, b: PlayerInfo) => b.joinedAtMs - a.joinedAtMs,
      ping: (a: PlayerInfo, b: PlayerInfo) => (byN.get(a.n)?.pingMs ?? 0) - (byN.get(b.n)?.pingMs ?? 0),
    }[sort.by];
    return compare ? [...list].sort((a, b) => (sort.down ? -1 : 1) * compare(a, b)) : list;
  }, [list, sort, live]);
}

export function OnlineList({ query, onQuery, open, onOpen, onKnown, table }: ListProps) {
  const rev = players.use((view) => view.rev);
  const all = players.use((view) => view.list);
  const phase = usePhase();
  const quiet = useQuiet();
  const heard = living.use((view) => view.atMs > 0);
  const narrow = useMedia(NARROW);
  const beside = useBeside();
  const choosing = crew.use((view) => view.on);
  const [sort, setSort] = useState<Sort | null>(null);
  const columns = useMemo(() => onlineColumns(narrow), [narrow]);
  const found = useMemo(() => (query.trim() ? all.filter(({ name }) => matches(name, query)) : all), [all, query]);
  const many = all.length > MANY;
  const list = useSorted(found, many ? sort : null);
  const lead = useMemo(() => ({ uuid }: PlayerInfo) => <Face uuid={uuid} choosing={choosing} />, [choosing]);
  const empty =
    phase === null || (phase === "running" && rev === 0) ? <Skeleton />
    : phase !== "running" ? (
      <Empty
        icon="night"
        title={phase === "stopped" ? t("没开服，所以没人在线", "The server is stopped, so nobody is online") : phase === "stopping" ? t("正在关服", "The server is stopping") : t("正在开服，还没人能进来", "Starting. Nobody can join yet")}
        note={t("来过的人和三份名单照样能看；踢人、传送、改名单要先开服。", "You can still look at past players and the lists. Kicking, teleporting and changing lists need a running server.")}
      >
        <Button onClick={onKnown}>{t("看来过的人", "See past players")}</Button>
        <StartButton />
      </Empty>
    )
    : query.trim() ? (
      <Empty icon="search" title={t(`在线的人里没有「${query.trim()}」`, `Nobody online matches "${query.trim()}"`)}>
        <Button onClick={onKnown}>{t("在来过的人里找", "Search past players")}</Button>
      </Empty>
    )
    : (
      <Empty icon="head" title={t("现在没人在线", "Nobody is online")} note={t("把地址发给朋友，他们进来就会出现在这里。", "Send your friends the address. They show up here once they join.")}>
        <Link tone="stone" href={hrefTo("home")}>{t("去拿地址", "Get the address")}</Link>
        <Button onClick={onKnown}>{t("看来过的人", "See past players")}</Button>
      </Empty>
    );
  return (
    <Window fill tight label={t("在线的人", "Players online")}>
      {all.length > 0 && <Finder query={query} onQuery={onQuery} all={found} />}
      <List>
        {quiet && all.length > 0 && (
          <Notice tone="wait" icon="clock" style={{ marginBottom: 10 }}>
            {heard
              ? t("三秒多没有新数据了，服务器可能卡住了。血量和位置是最后一次收到的。", "No news for over three seconds; the server may be stuck. Health and places are the last ones received.")
              : t("三秒多没有新数据了，服务器可能卡住了，血量和位置都还不知道。", "No news for over three seconds; the server may be stuck. Health and places are not known yet.")}
          </Notice>
        )}
        <Rows
          ref={table}
          label={t("在线的人", "Players online")}
          items={list}
          id={infoId}
          columns={columns}
          lead={lead}
          selected={choosing ? null : open}
          onOpen={choosing ? togglePick : ({ uuid }) => onOpen(uuid)}
          follow={beside && !choosing}
          sort={sort ?? undefined}
          onSort={many ? setSort : undefined}
          empty={empty}
        />
      </List>
    </Window>
  );
}

// ---------------------------------------------------------------- 来过的

const knownId = ({ uuid }: KnownPlayer) => uuid;

/** 最后一次来是什么时候；在线的写在线。 */
function LastSeen({ uuid, lastSeenMs }: KnownPlayer) {
  const online = players.use((view) => view.byUuid.has(uuid));
  if (online) return <span style={{ color: "var(--green)" }}>{t("在线", "Online")}</span>;
  return <Dim>{lastSeenMs === null ? t("不知道什么时候", "Unknown when") : <Ago at={lastSeenMs} />}</Dim>;
}
function Marks({ opLevel, whitelisted, banned }: KnownPlayer) {
  const said = [banned && t("封着", "Banned"), opLevel > 0 && t("管理员", "Operator"), whitelisted && t("白名单", "Whitelisted")].filter(Boolean);
  if (!said.length) return null;
  return <span style={banned ? { color: "var(--bad)" } : undefined}>{said.join(t("，", ", "))}</span>;
}
const knownColumns = (narrow: boolean): Column<KnownPlayer>[] => [
  {
    id: "name", title: t("名字", "Name"), width: "1fr",
    cell: (player) => (
      <>{player.name}<Below>{narrow && <LastSeen {...player} />}{narrow && " "}<Marks {...player} /></Below></>
    ),
  },
  ...(narrow ? [] : [{ id: "seen", title: t("最后一次来", "Last here"), width: "200px", align: "end" as const, cell: (player: KnownPlayer) => <LastSeen {...player} /> }]),
];

export function KnownList({ query, onQuery, open, onOpen, table }: ListProps) {
  const { list, total, error, query: answered } = useKnown(query);
  const narrow = useMedia(NARROW);
  const beside = useBeside();
  const choosing = crew.use((view) => view.on);
  const columns = useMemo(() => knownColumns(narrow), [narrow]);
  const lead = useMemo(() => ({ uuid }: KnownPlayer) => <Face uuid={uuid} choosing={choosing} />, [choosing]);
  const empty = error ? (
    <Empty bad title={t("来过的人没读出来", "Could not read who has been here")} note={errorText(error)}>
      <Button onClick={() => void readKnown()}>{t("再读一次", "Try again")}</Button>
    </Empty>
  ) : total === null || answered !== query.trim() ? <Skeleton />
  : query.trim() ? <Empty icon="search" title={t(`没有叫「${query.trim()}」的人来过`, `Nobody called "${query.trim()}" has been here`)} />
  : <Empty icon="head" title={t("还没有人来过", "Nobody has been here yet")} note={t("有人进来玩过以后，名字会一直留在这里。", "Everyone who joins is remembered here.")} />;
  return (
    <Window fill tight label={t("来过的人", "Past players")}>
      {(total !== 0 || query) && (
        <Finder
          query={query} onQuery={onQuery} all={list}
          extra={total !== null && total > 0 && (
            <Dim role="status">
              {query.trim() ? t(`找到 ${total} 个人`, `${count(total, "player")} found`) : t(`一共来过 ${total} 个人，最近来的在前`, `${count(total, "player")} so far, most recent first`)}
            </Dim>
          )}
        />
      )}
      <List>
        <Rows
          ref={table}
          label={t("来过的人", "Past players")}
          items={list}
          id={knownId}
          columns={columns}
          lead={lead}
          selected={choosing ? null : open}
          onOpen={choosing ? togglePick : ({ uuid }) => onOpen(uuid)}
          follow={beside && !choosing}
          onEnd={() => void olderKnown()}
          empty={empty}
        />
      </List>
    </Window>
  );
}

// ---------------------------------------------------------------- 白名单、封禁、管理员

interface Entry {
  /** UUID，或者 IP。 */
  id: string;
  name: string;
  address?: boolean;
  level?: number;
  ban?: BanDetail;
}
const entryId = ({ id }: Entry) => id;
export type RosterName = "whitelist" | "bans" | "operators";

/** 还要封多久、为什么。 */
export function banText({ reason, expiresAtMs }: BanDetail, now = Date.now()) {
  const until = expiresAtMs === null ? t("永久", "Forever") : t(`到${formatWhen(expiresAtMs, now)}`, `Until ${formatWhen(expiresAtMs, now)}`);
  return reason ? t(`${until}：${reason}`, `${until}: ${reason}`) : until;
}

function Note({ id, address, level, ban }: Entry) {
  const now = useNow();
  const online = players.use((view) => view.byUuid.has(id));
  if (ban) return <Below>{address && t("这个 IP，", "This IP address. ")}{banText(ban, now)}</Below>;
  if (level !== undefined) return <Below>{t(`${level} 级：${levelText(level)}`, `Level ${level}: ${levelText(level)}`)}</Below>;
  return online ? <Below style={{ color: "var(--green)" }}>{t("在线", "Online")}</Below> : <Below>{t("不在线", "Offline")}</Below>;
}
const rosterColumns = (): Column<Entry>[] => [
  { id: "name", title: t("名字", "Name"), width: "1fr", cell: (entry) => <>{entry.name}<Note {...entry} /></> },
];
const rosterLead = ({ id, address }: Entry) => (address ? <Icon name="barrier" dots={1.25} /> : <Face uuid={id} choosing={false} />);

const WORDS = () => ({
  whitelist: {
    label: t("白名单", "Whitelist"), add: t("加进来", "Add"), empty: t("白名单是空的", "The whitelist is empty"),
    note: t("在上面写名字加人，一次能写好几个。", "Type names above to add people, several at once if you like."),
  },
  bans: {
    label: t("封禁", "Banned"), add: t("封掉…", "Ban…"), empty: t("没有人被封", "Nobody is banned"),
    note: t("谁捣乱，点开他就能封；也可以在上面写名字。", "Open a troublemaker to ban them, or type a name above."),
  },
  operators: {
    label: t("管理员", "Operators"), add: t("让他当…", "Make operator…"), empty: t("还没有管理员", "No operators yet"),
    note: t("管理员在游戏里能用命令。给自己加一个，就不用每次回这里来。", "Operators can use commands in the game. Add yourself to save trips here."),
  },
});

/** 写好几个名字，空格、逗号、换行都行，重复的只算一个。 */
const readNames = (text: string) => [...new Map(text.split(/[\s,，、;；]+/).filter(Boolean).map((name) => [name.toLowerCase(), name])).values()];

export function RosterList({ list, query, onQuery, open, onOpen, onDo, table }: ListProps & { list: RosterName }) {
  const { value, error } = rosters.useAnswer();
  const running = usePhase() === "running";
  const beside = useBeside();
  const words = WORDS()[list];
  const columns = useMemo(rosterColumns, []);
  const all = useMemo((): Entry[] => {
    if (!value) return [];
    if (list === "whitelist") return value.whitelist;
    if (list === "operators") return [...value.operators].sort((a, b) => b.level - a.level);
    return [
      ...value.bans.map(({ id, name, ...ban }) => ({ id, name, ban })),
      ...value.ipBans.map(({ ip, ...ban }) => ({ id: ip, name: ip, address: true, ban })),
    ];
  }, [value, list]);
  const found = useMemo(() => (query.trim() ? all.filter(({ name }) => matches(name, query)) : all), [all, query]);
  const action = useMemo(
    () =>
      running
        ? ({ id, name, address, ban }: Entry) => ({
            label: list === "bans" ? (address ? t("放开", "Unban") : t("放出来", "Unban")) : list === "whitelist" ? t("移出去", "Remove") : t("撤掉", "Remove"),
            name: list === "bans" ? t(`放开 ${name}`, `Unban ${name}`) : t(`把 ${name} 移出${words.label}`, `Remove ${name}`),
            run: () => {
              const person = { uuid: id, name };
              if (address) {
                void ask({
                  title: t(`放开 ${name}？`, `Unban ${name}?`), note: t("放开以后想再封，要等他在线时重新封人、连 IP。", "To ban it again you would have to ban the player while they are online."),
                  confirm: t("放开", "Unban"), run: () => pardonAddress(id),
                });
              } else if (list === "bans") void pardon([{ ...person, ban }]);
              else if (list === "whitelist") void whitelist([person], false);
              else void askRank([person], false);
            },
          })
        : undefined,
    [running, list, words.label],
  );
  return (
    <Window fill tight label={words.label}>
      <Tools>
        {list === "whitelist" && value && <WhitelistSwitch on={value.whitelistOn} listed={value.whitelist} running={running} />}
        {!running && value && (
          <StoppedNote>{t("没开服，名单只能看。开服以后才能加人、移出去。", "The server is stopped, so the lists can only be read. Start it to change them.")}</StoppedNote>
        )}
        {running && value && <Adder key={list} list={list} known={all} label={words.add} onDo={onDo} />}
        {(all.length > 8 || query) && <SearchInput label={t("在名单里找", "Search this list")} value={query} onChange={onQuery} />}
      </Tools>
      <List>
        <Rows
          ref={table}
          label={words.label}
          items={found}
          id={entryId}
          columns={columns}
          lead={rosterLead}
          action={action}
          selected={open}
          onOpen={({ id, address }) => !address && onOpen(id)}
          follow={beside}
          empty={
            error && !value ? (
              <Empty bad title={t("名单没读出来", "Could not read the lists")} note={errorText(error)}>
                <Button onClick={() => void rosters.refresh()}>{t("再读一次", "Try again")}</Button>
              </Empty>
            ) : !value ? <Skeleton />
            : query.trim() && all.length ? <Empty icon="search" title={t(`名单里没有「${query.trim()}」`, `"${query.trim()}" is not on this list`)} />
            : <Empty icon={list === "whitelist" ? "shield" : list === "bans" ? "barrier" : "crown"} title={words.empty} note={running ? words.note : undefined} />
          }
        />
      </List>
    </Window>
  );
}

/** 写名字加人。在线的、来过的、没来过的都行；几个里有没成的，名字留在框里。 */
function Adder({ list, known, label, onDo }: { list: RosterName; known: readonly Entry[]; label: string; onDo: ListProps["onDo"] }) {
  const [text, setText] = useState("");
  const [step, setStep] = useState<number | null>(null);
  const names = readNames(text);
  /** 弹窗里取消了，名字还在框里；真的封上了才清掉。 / Cancelling the dialog keeps what was typed. */
  const asked = useRef(false);
  useEffect(() => {
    if (!asked.current || !names.length || !names.every((name) => known.some((entry) => entry.name.toLowerCase() === name.toLowerCase()))) return;
    asked.current = false;
    setText("");
  }, [known]);
  const submit = async () => {
    const fresh = names.filter((name) => !known.some((entry) => entry.name.toLowerCase() === name.toLowerCase()));
    if (!fresh.length) {
      if (names.length) toast({ title: t("已经在名单里了", "Already on the list"), icon: "sign" });
      return setText("");
    }
    const { byUuid } = players.get();
    const here = new Map([...byUuid.values()].map((player) => [player.name.toLowerCase(), player.uuid]));
    const people = fresh.map((name) => ({ uuid: here.get(name.toLowerCase()) ?? "", name }));
    if (list === "bans") {
      asked.current = true;
      onDo({ kind: "ban", people });
    } else if (list === "operators") {
      if (await askRank(people, true)) setText("");
    } else {
      setStep(0);
      const { failed } = await whitelist(people, true, setStep);
      setStep(null);
      setText(failed.map(({ who }) => who.name).join(" "));
    }
  };
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (step === null) void submit();
      }}
    >
      <Line $nowrap>
        <Input
          aria-label={t("要加的名字", "Names to add")}
          placeholder={t("写名字，几个人用空格隔开", "Names, separated by spaces")}
          value={text}
          onChange={setText}
          spellCheck={false}
          autoCapitalize="none"
        />
        <Button type="submit" tone="bamboo" disabled={!names.length} busy={step === null ? undefined : step / names.length}>
          {names.length > 1 ? `${label} ${names.length}` : label}
        </Button>
      </Line>
    </form>
  );
}

/** 白名单的总开关。打开前先说清楚谁会进不来。 */
function WhitelistSwitch({ on, listed, running }: { on: boolean; listed: readonly { id: string }[]; running: boolean }) {
  const [busy, setBusy] = useState(false);
  const here = players.use((view) => view.list);
  const ids = useMemo(() => new Set(listed.map(({ id }) => id)), [listed]);
  // 管理员不在名单里也进得来。 / Operators get in anyway.
  const outside = here.filter(({ uuid, opLevel }) => !ids.has(uuid) && opLevel === 0);
  const turn = async (next: boolean) => {
    setBusy(true);
    await quietly(changeRoster({ list: "whitelist", enabled: next }));
    setBusy(false);
  };
  return (
    <>
      <Lever
        on={on}
        busy={busy}
        disabled={!running}
        onChange={(next) => void turn(next)}
        note={
          on
            ? listed.length ? t(`只有这 ${listed.length} 个人和管理员进得来。`, `Only these ${count(listed.length, "player")} and operators can join.`)
              : t("名单还是空的，现在只有管理员进得来。", "The list is empty, so only operators can join.")
            : t("现在谁都能进来。", "Anyone can join.")
        }
      >
        {t("只让白名单里的人进来", "Only let in people on the whitelist")}
      </Lever>
      {running && outside.length > 0 && (
        <Line>
          <Dim style={{ flex: "1 1 200px" }}>
            {t(`在线的人里有 ${outside.length} 个不在名单里。`, `${outside.length} of the players online ${outside.length === 1 ? "is" : "are"} not on the list.`)}
          </Dim>
          <AddAll people={outside} />
        </Line>
      )}
    </>
  );
}
function AddAll({ people }: { people: readonly Person[] }) {
  const [step, setStep] = useState<number | null>(null);
  return (
    <Button
      size="small"
      busy={step === null ? undefined : step / people.length}
      onClick={async () => {
        setStep(0);
        await whitelist([...people], true, setStep);
        setStep(null);
      }}
    >
      {t("把他们都加进来", "Add them all")}
    </Button>
  );
}
