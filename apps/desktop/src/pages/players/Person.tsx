import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { type GameModeName, playerDetail, type PlayerDetail, playerInventory, type PlayerInfo } from "../../api";
import { errorText, formatNumber, formatSpan, t } from "../../i18n";
import { rosters } from "../../state/lists";
import { islands, living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { usePhase } from "../../state/server";
import { world } from "../../state/world";
import { usePhone } from "../../theme";
import {
  Ago, Button, Choices, copyText, Count, Dim, Doll, Empty, Facts, Food, Grow, Hearts, Input, Line, media, MenuButton, Notice, Ping, Icon, Since, Skeleton,
  Stack, tip, Unseen, When, Window,
} from "../../ui";
import { pardon, type Person as Who, quietly, setMode, teleport, whisper, whitelist } from "./act";
import { useAsk } from "./ask";
import { Armour, Bag, BagNote, Offhand } from "./Bag";
import { Fresh, useOld } from "./cells";
import { askRank, type Doing } from "./dialogs";
import { eventText } from "./events";
import { known } from "./known";
import { banText, StartButton } from "./lists";
import { coordinates, dimensionName, islandState, modeChoices, modeName, levelText, placeText, whereabouts } from "./words";

/** 背包隔这么久看一眼。 */
const BAG_MS = 5000;
/** 走了以后，这么久存档一定写好了。 */
const SAVED_MS = 2000;

const Body = styled.div`
  display: grid;
  grid-template-columns: 44px auto minmax(0, 1fr);
  gap: 8px;
  margin-bottom: 12px;

  ${media.phone} {
    grid-template-columns: 40px auto minmax(0, 1fr);
  }
`;

/** 说一句的框和按钮。对一个人、对选上的几个人都用它。 */
export function Whisper({ people, label }: { people: Who[]; label: string }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const send = async () => {
    if (!text.trim() || busy) return;
    setBusy(true);
    if (await quietly(whisper(people, text.trim()))) setText("");
    setBusy(false);
  };
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void send();
      }}
    >
      <Line $nowrap>
        <Input aria-label={label} placeholder={label} value={text} onChange={setText} maxLength={1000} disabled={!people.length} />
        <Button type="submit" busy={busy} disabled={!text.trim() || !people.length}>{t("发送", "Send")}</Button>
      </Line>
    </form>
  );
}

/** 换模式：和 F3+F4 一样的四格。 */
export function Modes({ people, now, label }: { people: Who[]; now: GameModeName | null; label?: ReactNode }) {
  const [busy, setBusy] = useState<GameModeName | null>(null);
  return (
    <Line $gap={8}>
      <Choices<GameModeName>
        look="icon"
        label={t("游戏模式", "Game mode")}
        value={now}
        busy={busy}
        disabled={!people.length}
        options={modeChoices(now, people.length === 1 ? people[0].name : undefined)}
        onChange={async (to) => {
          if (to === now || busy) return;
          setBusy(to);
          await quietly(setMode(people, to));
          setBusy(null);
        }}
      />
      {label}
    </Line>
  );
}

/** 在线的人这一秒怎么样：血、饿、等级、在哪。 */
function Now({ player }: { player: PlayerInfo }) {
  const now = living.use((view) => view.byN.get(player.n));
  const quiet = useQuiet();
  const old = useOld(now?.island);
  if (!now && quiet) return <Dim>{t("服务器没有新数据，不知道他怎么样。", "No news from the server, so how they are is unknown.")}</Dim>;
  if (!now) return <Dim>{t("刚进来，等下一秒的数据；在看片尾的人也没有。", "Waiting for the next update. Players watching the credits have none.")}</Dim>;
  return (
    <Fresh data-old={old ? "" : undefined}>
      <Stack $gap={4}>
        {now.health === null ? <Dim>{t("他那边没反应，看不到血量。", "No answer from where they are, so health is unknown.")}</Dim> : (
          <>
            <Hearts value={now.health} max={now.maxHealth ?? 20} hint={{ title: t(`血量 ${formatNumber(now.health)} / ${formatNumber(now.maxHealth ?? 20)}`, `Health ${formatNumber(now.health)} / ${formatNumber(now.maxHealth ?? 20)}`) }} />
            <Food value={now.food ?? 0} hint={{ title: t(`饥饿值 ${now.food ?? 0} / 20`, `Hunger ${now.food ?? 0} / 20`) }} />
          </>
        )}
        <Line $gap={8}>
          {now.level !== null && <span>{t(<>等级 <Count value={now.level} /></>, <>Level <Count value={now.level} /></>)}</span>}
          <Ping ms={now.pingMs} />
        </Line>
        <span {...tip({ title: t("坐标", "Coordinates"), lore: `${dimensionName(now.dim)} ${coordinates(now)}`, note: now.y === null ? t("只知道在哪个区块", "Only the chunk is known") : undefined }, { tap: true })}>
          {coordinates(now)}
        </span>
        {(now.dead || now.asleep) && <Dim>{now.dead ? t("死了，还没重生", "Dead, not respawned yet") : t("在睡觉", "Asleep")}</Dim>}
      </Stack>
    </Fresh>
  );
}

/** 他在哪、那边卡不卡，写在名字右边。 */
function Where({ player }: { player: PlayerInfo }) {
  const now = living.use((view) => view.byN.get(player.n));
  const spawn = world.use((view) => view.info?.spawn);
  return <Dim>{now && whereabouts(now, spawn)}</Dim>;
}

/** 他那一片：几个人、卡不卡。卡着才占地方。 */
function AreaNote({ player }: { player: PlayerInfo }) {
  const island = living.use((view) => view.byN.get(player.n)?.island);
  const area = islands.use((view) => (island === undefined ? undefined : view.byId.get(island)));
  if (!area || !islandState(area.state)) return null;
  return (
    <Notice tone={area.state === "stuck" ? "bad" : "wait"} icon="clock" style={{ marginBottom: 12 }}>
      {area.state === "stuck"
        ? t("他那一片没反应了，数字停在卡住的时候。传送他要等那边跑完。", "The area they are in is not responding, so the numbers are from when it got stuck. Teleporting them has to wait for it.")
        : t(`他那一片有点卡，一秒只跑 ${Math.round(area.tps)} 刻。去「性能」看原因。`, `The area they are in is lagging at ${Math.round(area.tps)} ticks a second. See Performance for why.`)}
    </Notice>
  );
}

type View = "bag" | "ender" | "past";

function Past({ detail, player }: { detail: PlayerDetail; player: PlayerInfo | undefined }) {
  // 统计存盘时才写，在线的人从问到的那一刻接着往下数。 / Statistics are only written on a save.
  const playing = useMemo(() => Date.now() - detail.playedMs, [detail]);
  const lines = detail.recent.flatMap((event) => {
    const text = eventText(event);
    return text ? [{ id: event.id, at: event.atMs, text }] : [];
  });
  return (
    <Stack>
      <Facts
        items={[
          player && [t("这次进来", "This visit"), <Since key="since" at={player.joinedAtMs} />],
          [t("一共玩了", "Played in all"), player ? <Since key="all" at={Math.min(player.joinedAtMs, playing)} /> : formatSpan(detail.playedMs)],
          detail.firstSeenMs !== null && [t("第一次来", "First here"), <When key="first" at={detail.firstSeenMs} />],
          [t("死过", "Deaths"), t(`${formatNumber(detail.deaths)} 次`, formatNumber(detail.deaths))],
          [t("打死怪物", "Mobs killed"), t(`${formatNumber(detail.mobKills)} 只`, formatNumber(detail.mobKills))],
          detail.playerKills > 0 && [t("打死玩家", "Players killed"), t(`${formatNumber(detail.playerKills)} 次`, formatNumber(detail.playerKills))],
          detail.advancements && [t("进度", "Advancements"), `${detail.advancements.done} / ${detail.advancements.total}`],
          detail.respawn && [t("床在", "Respawns at"), placeText(detail.respawn)],
        ]}
      />
      {lines.length > 0 && (
        <Recent aria-label={t("最近的事", "Lately")}>
          {lines.map(({ id, at, text }) => <li key={id}><Dim><Ago at={at} /></Dim><span>{text}</span></li>)}
        </Recent>
      )}
    </Stack>
  );
}
const Recent = styled.ul`
  display: grid;
  gap: 4px;

  & > li {
    display: grid;
    grid-template-columns: 112px minmax(0, 1fr);
    gap: 12px;
    overflow-wrap: anywhere;
  }
`;

/** 点开的这个人：背包界面、统计，和能对他做的事。换人时整个重来（`key`）。 */
export function PersonPanel({ uuid, onDo }: { uuid: string; onDo: (doing: Doing) => void }) {
  const player = players.use((view) => view.byUuid.get(uuid));
  const lists = rosters.use((answer) => answer.value);
  const listed = known.use((view) => view.list);
  const online = player !== undefined;
  const running = usePhase() === "running";
  const phone = usePhone();
  const [view, setView] = useState<View>("bag");
  const left = useLeft(online);
  const bag = useAsk(() => playerInventory(uuid), { turn: `${online} ${left}`, every: online ? BAG_MS : undefined });
  // 名单改了、进来了、走了，都再问一次。 / Asked again when they come, go or a list changes.
  const about = useAsk(() => playerDetail(uuid), { turn: `${online} ${left} ${useTurns(lists)}` });
  const detail = about.value;

  const ban = lists ? lists.bans.find(({ id }) => id === uuid) : detail?.ban ? { ...detail.ban, id: uuid, name: detail.name } : undefined;
  const level = lists?.operators.find(({ id }) => id === uuid)?.level ?? player?.opLevel ?? detail?.opLevel ?? 0;
  const whitelisted = lists ? lists.whitelist.some(({ id }) => id === uuid) : (detail?.whitelisted ?? false);
  const name = player?.name ?? detail?.name ?? ban?.name ?? lists?.operators.find(({ id }) => id === uuid)?.name
    ?? lists?.whitelist.find(({ id }) => id === uuid)?.name ?? listed.find((each) => each.uuid === uuid)?.name;

  if (name === undefined) {
    return (
      <Window look="chest" label={t("这个人", "This player")}>
        {about.error ? (
          <Empty bad title={errorText(about.error)} note={t("地址可能写错了，或者换了一个世界。", "The address may be wrong, or this is another world.")}>
            <Button onClick={about.again}>{t("再读一次", "Try again")}</Button>
          </Empty>
        ) : <Skeleton rows={4} />}
      </Window>
    );
  }
  const who: Who = { uuid, name };
  /** 在名单里、但从来没进来过。 */
  const stranger = !online && !detail && about.error !== null;
  return (
    <Window look="chest" title={<Title name={name} level={level} whitelisted={whitelisted} />} aside={player ? <Where player={player} /> : <Dim>{!detail ? null : detail.lastSeenMs === null ? t("不在线", "Offline") : <Ago at={detail.lastSeenMs} />}</Dim>}>
      {ban && (
        <Notice
          tone="bad" icon="barrier" style={{ marginBottom: 12 }}
          action={running && <Button size="small" onClick={() => void pardon([{ ...who, ban }])}>{t("放出来", "Unban")}</Button>}
        >
          {banText(ban)}
        </Notice>
      )}
      {player && <AreaNote player={player} />}
      <Body>
        <Armour bag={bag.value} />
        <Doll id={uuid} name={name} scale={phone ? 5 : 6} />
        {player ? (
          <Stack $gap={8}>
            <Now player={player} />
            {!phone && <Modes people={[who]} now={player.mode} label={<Dim>{modeName(player.mode)}</Dim>} />}
          </Stack>
        ) : (
          <Stack $gap={4}>
            <p>{stranger ? t("还没来过", "Never been here") : t("不在线", "Offline")}</p>
            {detail?.lastPlace && <Dim>{t(`下线时在${placeText(detail.lastPlace)}`, `Left at ${placeText(detail.lastPlace)}`)}</Dim>}
            {detail && <Dim>{t(`一共玩了 ${formatSpan(detail.playedMs)}`, `Played ${formatSpan(detail.playedMs)} in all`)}</Dim>}
          </Stack>
        )}
      </Body>
      {phone && player && <div style={{ marginBottom: 14 }}><Modes people={[who]} now={player.mode} label={<Dim>{modeName(player.mode)}</Dim>} /></div>}
      {!stranger && (
        <Stack $gap={10}>
          <Line $nowrap>
            <Grow>
              <Choices<View>
                label={t("看什么", "What to look at")}
                value={view}
                onChange={setView}
                options={[
                  { value: "bag", label: t("背包", "Bag") }, { value: "ender", label: t("末影箱", "Ender chest") }, { value: "past", label: t("经历", "Record") },
                ]}
              />
            </Grow>
            {view === "bag" && <Hand><Offhand bag={bag.value} /></Hand>}
          </Line>
          {view !== "past" ? (
            <>
              <Bag bag={bag.value} ender={view === "ender"} />
              <BagNote answer={bag} online={online} again={bag.again} />
            </>
          ) : detail ? <Past detail={detail} player={player} />
          : about.error ? (
            <Empty bad title={t("没读出来", "Could not be read")} note={errorText(about.error)}>
              <Button onClick={about.again}>{t("再读一次", "Try again")}</Button>
            </Empty>
          ) : <Skeleton rows={4} rowHeight={40} />}
        </Stack>
      )}
      <Actions who={who} online={online} running={running} level={level} whitelisted={whitelisted} banned={Boolean(ban)} onDo={onDo} />
    </Window>
  );
}
/** 名字，后面跟着王冠、盾牌：是管理员、在白名单里。 */
function Title({ name, level, whitelisted }: { name: string; level: number; whitelisted: boolean }) {
  return (
    <Named>
      {name}
      {level > 0 && <Badge icon="crown" title={t(`管理员 ${level} 级`, `Operator, level ${level}`)} lore={levelText(level)} />}
      {whitelisted && <Badge icon="shield" title={t("在白名单里", "On the whitelist")} />}
    </Named>
  );
}
function Badge({ icon, title, lore }: { icon: "crown" | "shield"; title: string; lore?: string }) {
  return (
    <span {...tip({ title, lore }, { tap: true })}>
      <Icon name={icon} dots={0.75} />
      <Unseen>{t("，", ", ")}{title}</Unseen>
    </span>
  );
}
const Named = styled.span`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 8px;
`;
const Hand = styled.div`
  flex: none;
  width: 44px;
`;

/**
 * 走了几次，走后过一会儿才数：名单先到，存档后写好，马上去读可能还是上一次存的样子。
 * How many times they left, counted a little late: the list changes before the save is written.
 */
function useLeft(online: boolean) {
  const [left, setLeft] = useState(0);
  const was = useRef(online);
  useEffect(() => {
    const gone = was.current && !online;
    was.current = online;
    if (!gone) return;
    const timer = window.setTimeout(() => setLeft((old) => old + 1), SAVED_MS);
    return () => window.clearTimeout(timer);
  }, [online]);
  return left;
}

/** `value` 换过几次。 */
function useTurns(value: unknown) {
  const [turns, setTurns] = useState(0);
  const [last, setLast] = useState(value);
  useEffect(() => {
    if (value === last) return;
    setLast(value);
    // 头一次拿到不算改了。 / The first arrival is not a change.
    if (last !== null) setTurns((old) => old + 1);
  }, [value, last]);
  return turns;
}

function Actions({ who, online, running, level, whitelisted, banned, onDo }: {
  who: Who;
  online: boolean;
  running: boolean;
  level: number;
  whitelisted: boolean;
  banned: boolean;
  onDo: (doing: Doing) => void;
}) {
  const people = [who];
  if (!running) {
    return (
      <Foot>
        <Notice tone="wait" icon="night" action={<StartButton />}>
          {t("没开服，只能看。开服以后能封、改名单；踢、传送、换模式、私信还得他在线。", "The server is stopped, so you can only look. Banning and lists need it running; kicking, teleporting, modes and messages also need them online.")}
        </Notice>
      </Foot>
    );
  }
  const more = [
    { label: whitelisted ? t("移出白名单", "Take off the whitelist") : t("加进白名单", "Add to the whitelist"), icon: "shield" as const, onClick: () => void whitelist(people, !whitelisted) },
    level > 0
      ? { label: t("撤掉管理员…", "Remove as operator…"), icon: "crown" as const, onClick: () => void askRank(people, false) }
      : { label: t("让他当管理员…", "Make operator…"), icon: "crown" as const, onClick: () => void askRank(people, true) },
    { label: t("复制 UUID", "Copy UUID"), icon: "copy" as const, note: who.uuid, onClick: () => void copyText(who.uuid, t("UUID 复制好了", "UUID copied")) },
  ];
  return (
    <Foot>
      {online ? <Whisper people={people} label={t(`私信 ${who.name}`, `Message ${who.name}`)} /> : (
        <Dim>{t("他不在线，私信、传送、换模式、踢都要等他来。", "They are offline. Messages, teleports, modes and kicks have to wait until they are back.")}</Dim>
      )}
      <Line $gap={8}>
        {online && <Button size="small" onClick={() => onDo({ kind: "teleport", people })}>{t("传送到…", "Teleport")}</Button>}
        {online && <Button size="small" onClick={() => void quietly(teleport(people, "spawn", t("在出生点", "At spawn")))}>{t("回出生点", "To spawn")}</Button>}
        <MenuButton size="small" align="start" items={more}>{t("更多", "More")}</MenuButton>
        <Grow />
        {online && <Button size="small" tone="redstone" onClick={() => onDo({ kind: "kick", people })}>{t("踢…", "Kick")}</Button>}
        {!banned && <Button size="small" tone="redstone" onClick={() => onDo({ kind: "ban", people })}>{t("封…", "Ban")}</Button>}
      </Line>
    </Foot>
  );
}
const Foot = styled.div`
  display: grid;
  gap: 12px;
  margin-top: 16px;
`;
