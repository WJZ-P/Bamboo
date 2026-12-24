import { type ReactNode, useId, useState } from "react";
import styled from "styled-components";

import { type GameModeName, playerDetail, type PlayerDetail, playerInventory, type PlayerInfo } from "../../api";
import { avatarOf } from "../../art/avatar";
import { actOn } from "../../lib/actOn";
import { copyValue } from "../../lib/copy";
import { tell } from "../../lib/events";
import { dimensionName, formatAgo, formatNumber, formatSpan, formatWhen, MODE_NAMES, placeText } from "../../lib/format";
import type { PlayerAction } from "../../lib/playerActions";
import { useAsk } from "../../state/ask";
import { islands, living, useQuiet, useWatch } from "../../state/live";
import { players } from "../../state/players";
import { useServer } from "../../state/ServerContext";
import { errorText } from "../../state/toastStore";
import type { RosterControl } from "../../state/useRosters";
import { appear } from "../../theme/mixins";
import { Button, DialogHeader, Modal, Segmented } from "../ui";
import { Bag } from "./Bag";
import { banText, ManagePlayer } from "./ManagePlayer";
import { TeleportDialog } from "./TeleportDialog";
import { Food, Hearts } from "./Vitals";

export type PlayerTab = "bag" | "ender" | "past" | "manage";

/** 背包隔这么久看一眼。 */
const BAG_MS = 5000;

const Body = styled.div`
  display: grid;
  grid-template-columns: 236px minmax(0, 418px);
  align-items: start;
  gap: 20px;
  min-height: 0;
  padding: 2px;
  overflow-y: auto;
  overflow-wrap: anywhere;
  line-height: 1.5;

  p { color: ${({ theme }) => theme.color.containerTextDim}; }
  [role="alert"] { color: #8a170d; }
  @media (max-width: 760px) { grid-template-columns: minmax(0, 1fr); gap: 14px; }
`;

const Side = styled.div`
  display: grid;
  gap: 12px;
`;

const Bars = styled.div`
  display: grid;
  gap: 4px;
  & > span { display: flex; flex-wrap: wrap; align-items: center; gap: 0 8px; }
`;

const Facts = styled.dl`
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 4px 12px;
  margin: 0;
  dt { color: ${({ theme }) => theme.color.containerTextDim}; }
  dd { margin: 0; text-align: right; user-select: text; }
`;

const Modes = styled.div`
  & > div { display: flex; width: 100%; }
  & > div > button { flex: 1; padding-inline: 0; }
`;

const Do = styled.div`
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 6px;
  button { padding-inline: 4px; }
  @media (max-width: 760px) { grid-template-columns: repeat(auto-fit, minmax(100px, 1fr)); }
`;

const Main = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  & > [role="radiogroup"] { justify-self: start; }
`;

const View = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
  ${appear}
`;

const Recent = styled.ul`
  display: grid;
  gap: 4px;
  margin: 0;
  padding: 10px 0 0;
  border-top: 2px solid rgba(0, 0, 0, 0.18);
  list-style: none;
  li { display: flex; gap: 10px; }
  time { flex: 0 0 92px; color: ${({ theme }) => theme.color.containerTextDim}; }
`;

const FactList = ({ items }: { items: readonly (false | null | undefined | readonly [string, ReactNode])[] }) => (
  <Facts>{items.map((item) => item && [<dt key={item[0]}>{item[0]}</dt>, <dd key={`${item[0]}-v`}>{item[1]}</dd>])}</Facts>
);

/** 在线的人这一秒怎么样：血、饿、延迟、在哪。 */
function Now({ player }: { player: PlayerInfo }) {
  const now = living.use((view) => view.byN.get(player.n));
  const island = islands.use((view) => (now ? view.byId.get(now.island) : undefined));
  const quiet = useQuiet();
  if (!now) return <p>{quiet ? "服务器没有新数据，不知道他现在怎么样。" : "正在等下一秒的数据…"}</p>;
  return <>
    {now.health === null ? <p>他那一片没有反应，看不到血量。</p> : (
      <Bars>
        <span title="血量"><Hearts value={now.health} max={now.maxHealth ?? 20} />{formatNumber(Math.ceil(now.health))} / {formatNumber(now.maxHealth ?? 20)}</span>
        <span title="饥饿值"><Food value={now.food ?? 0} />{now.food ?? 0} / 20</span>
      </Bars>
    )}
    {quiet && <p role="alert">服务器没有新数据，下面是刚才的。</p>}
    {(now.dead || now.asleep) && <p>{now.dead ? "死了，还没重生。" : "在睡觉。"}</p>}
    {island && island.state !== "ok" && (
      <p role="alert">{island.state === "stuck" ? "他那一片没有反应了，传送要等那边跑完。" : `他那一片有点卡，一秒只跑 ${Math.round(island.tps)} 刻。`}</p>
    )}
    <FactList items={[
      now.level !== null && ["等级", now.level],
      ["延迟", `${now.pingMs} ms`],
      ["在哪", <>{dimensionName(now.dim)}<br />{placeText(now.x, now.y, now.z)}{now.y === null && "（只知道大概）"}</>],
    ]} />
  </>;
}

function Past({ detail, player }: { detail: PlayerDetail; player: PlayerInfo | undefined }) {
  return <>
    <FactList items={[
      player ? ["这次进来", `${formatWhen(player.joinedAtMs)}，${formatAgo(player.joinedAtMs)}`]
        : detail.lastSeenMs !== null && ["上次在线", `${formatWhen(detail.lastSeenMs)}，${formatAgo(detail.lastSeenMs)}`],
      detail.firstSeenMs !== null && ["第一次来", formatWhen(detail.firstSeenMs)],
      ["一共玩了", formatSpan(detail.playedMs)],
      ["死过", `${formatNumber(detail.deaths)} 次`],
      ["打死怪物", `${formatNumber(detail.mobKills)} 只`],
      detail.playerKills > 0 && ["打死玩家", `${formatNumber(detail.playerKills)} 次`],
      detail.advancements && ["进度", `${detail.advancements.done} / ${detail.advancements.total}`],
      detail.respawn && ["床在", `${dimensionName(detail.respawn.dim)} ${placeText(detail.respawn.x, detail.respawn.y, detail.respawn.z)}`],
    ]} />
    {detail.recent.length > 0 && (
      <Recent aria-label="最近的事">
        {detail.recent.map((event) => <li key={event.id}><time>{formatWhen(event.atMs)}</time><span>{tell(event).text}</span></li>)}
      </Recent>
    )}
  </>;
}

/** 点开的这个人：身上有什么、怎么样、来过几回，和能对他做的事。换人时整个重来（`key`）。 */
export function PlayerDialog({ who, tab: first = "bag", control, onAct, onClose }: {
  who: { uuid: string; name: string };
  tab?: PlayerTab;
  control: RosterControl;
  onAct: (action: PlayerAction) => void;
  onClose: () => void;
}) {
  useWatch("players", "islands");
  const heading = useId();
  const { uuid, name } = who;
  const { phase, snapshot } = useServer();
  const player = players.use((view) => view.byUuid.get(uuid));
  const online = player !== undefined;
  const [tab, setTab] = useState<PlayerTab>(first);
  const [moving, setMoving] = useState(false);
  const [switching, setSwitching] = useState(false);
  const bag = useAsk(() => playerInventory(uuid), { turn: online, every: online ? BAG_MS : undefined });
  const about = useAsk(() => playerDetail(uuid), {
    turn: [online, control.rosters?.bans.length, control.rosters?.whitelist.length, control.rosters?.operators.length].join(),
  });
  const detail = about.value;
  const ban = control.rosters?.bans.find(({ id }) => id === uuid) ?? detail?.ban;
  const level = player?.opLevel ?? detail?.opLevel ?? 0;
  const can = online && phase === "running";
  const choose = (kind: PlayerAction["kind"]) => onAct({ kind, player: { uuid, name }, startedAtMs: snapshot?.startedAtMs ?? null });
  const setMode = async (to: GameModeName) => {
    if (to === player?.mode || switching) return;
    setSwitching(true);
    await actOn(who, { kind: "mode", to }, { title: `换成了${MODE_NAMES[to]}模式`, failed: "没换成模式", icon: "sword" });
    setSwitching(false);
  };
  const saved = bag.value;
  const note = [
    online ? "在线" : detail?.lastSeenMs != null ? `不在线，${formatAgo(detail.lastSeenMs)}来过` : "不在线",
    level > 0 && (level < 4 ? `管理员 ${level} 级` : "管理员"),
  ].filter(Boolean).join(" · ");
  const place = detail?.lastPlace;

  return (
    <Modal labelledBy={heading} width={730} onClose={onClose}>
      <DialogHeader id={heading} icon={<img src={avatarOf(uuid)} alt="" width={48} height={48} />} title={name} note={note} onClose={onClose} />
      <Body>
        <Side>
          {ban && <p role="alert">封禁中。{banText(ban)}</p>}
          {player ? <Now player={player} /> : <>
            {place && <FactList items={[["下线时在", <>{dimensionName(place.dim)}<br />{placeText(place.x, place.y, place.z)}</>]]} />}
          </>}
          {can && player && (
            <Modes><Segmented<GameModeName> value={player.mode} label="游戏模式" disabled={switching} onChange={(to) => void setMode(to)}
              options={(["survival", "creative", "adventure", "spectator"] as const).map((value) => ({ value, label: MODE_NAMES[value] }))} /></Modes>
          )}
          <Do>
            {can && <>
              <Button type="button" $size="small" aria-haspopup="dialog" onClick={() => setMoving(true)}>传送…</Button>
              <Button type="button" $size="small" onClick={() => void actOn(who, { kind: "teleport", to: "spawn" },
                { title: "送回出生点了", failed: "没送回去", icon: "map" })}>回出生点</Button>
              <Button type="button" $size="small" aria-haspopup="dialog" onClick={() => choose("message")}>私信…</Button>
              <Button type="button" $size="small" aria-haspopup="dialog" onClick={() => choose("kick")}>踢出…</Button>
            </>}
            <Button type="button" $size="small" title={uuid}
              onClick={() => void copyValue("UUID ", uuid, { body: name, avatar: uuid })}>复制 UUID</Button>
            <Button type="button" $size="small"
              onClick={() => void copyValue("玩家名", name, { body: name, avatar: uuid })}>复制名字</Button>
          </Do>
          {!can && <p>{phase === "running" ? "等他上线，才能私信、传送、换模式和踢出。" : "服务器没有在运行，现在只能看。"}</p>}
        </Side>
        <Main>
          <Segmented<PlayerTab> value={tab} label="看什么" onChange={setTab} options={[
            { value: "bag", label: "背包" }, { value: "ender", label: "末影箱" }, { value: "past", label: "经历" }, { value: "manage", label: "管理" },
          ]} />
          <View key={tab}>
            {(tab === "bag" || tab === "ender") && <>
              <Bag key={tab} bag={saved} ender={tab === "ender"} />
              {bag.error != null && !saved && <p role="alert">背包没读出来：{errorText(bag.error)} <Button type="button" $size="small" onClick={bag.again}>再读一次</Button></p>}
              {!saved && bag.error == null && <p role="status">正在翻他的背包…</p>}
              {saved?.atMs === null && <p role="alert">{saved.damaged
                ? "他的存档坏了，再前一份也读不出来。先别让他进来，从备份里恢复。" : "他的存档读不出来，看不到有什么。"}</p>}
              {saved?.atMs != null && (saved.damaged
                ? <p role="alert">他的存档坏了，这是再前一份的样子（{formatAgo(saved.atMs)}）。</p>
                : saved.source === "save" && <p>{online ? "他那一片没有反应，这是上次存盘时的样子" : "下线时的样子"}（{formatAgo(saved.atMs)}）。</p>)}
              {!!saved?.unreadable && <p role="alert">还有 {saved.unreadable} 件东西读不出来，没画在上面。</p>}
            </>}
            {tab === "past" && (detail ? <Past detail={detail} player={player} />
              : about.error != null ? <p role="alert">没读出来：{errorText(about.error)} <Button type="button" $size="small" onClick={about.again}>再读一次</Button></p>
              : <p role="status">正在读取…</p>)}
            {tab === "manage" && <ManagePlayer player={who} control={control} />}
          </View>
        </Main>
      </Body>
      {moving && <TeleportDialog player={who} onClose={() => setMoving(false)} />}
    </Modal>
  );
}
