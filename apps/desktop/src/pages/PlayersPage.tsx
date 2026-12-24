import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import styled, { css, keyframes } from "styled-components";

import type { PlayerView } from "../api/bamboo";
import { avatarOf } from "../art/avatar";
import { CardGrid, CardLink, CardScroll, PlayerSurface } from "../components/players/card";
import { KnownList } from "../components/players/KnownList";
import { PlayerDialog, type PlayerTab } from "../components/players/PlayerDialog";
import { PlayerActionDialog } from "../components/players/PlayerActionDialog";
import { RosterList, type RosterTab } from "../components/players/RosterList";
import { Heart } from "../components/players/Vitals";
import { Button, Panel, PanelHeader, SearchBox, Segmented, Slot, StateMessage } from "../components/ui";
import { isPanel } from "../api/panel";
import { connectGuide } from "../lib/address";
import { dimensionName, placeText } from "../lib/format";
import type { PlayerAction } from "../lib/playerActions";
import { living, useQuiet, useWatch } from "../state/live";
import { useNav } from "../state/nav";
import { players } from "../state/players";
import { useServer } from "../state/ServerContext";
import { useRosters } from "../state/useRosters";
import { appear, enter, textShadow } from "../theme/mixins";
import { theme } from "../theme/theme";

const Page = styled(Panel)`
  flex: 1;
  ${enter(0)}
`;

const Capacity = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  margin-right: 4px;
  text-align: right;
  white-space: nowrap;
  ${appear}
`;

const Tabs = styled.div`
  margin-bottom: var(--gap);
`;

const popOut = keyframes`
  to {
    opacity: 0;
    transform: scale(0.92);
  }
`;

const Card = styled(PlayerSurface)<{ $leaving: boolean; $joining: boolean }>`
  @media (max-width: 440px) { contain-intrinsic-size: auto 104px; }

  ${({ $joining }) => $joining && appear}
  ${({ $leaving }) => $leaving && css`
    @media (prefers-reduced-motion: no-preference) {
      animation: ${popOut} ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.easeIn} forwards;
    }
  `}
`;

const Face = styled.img`
  display: block;
  width: 48px;
  height: 48px;
`;

const Text = styled.div`
  flex: 1;
  min-width: 0;
`;

const PlayerName = styled(CardLink)`
  display: block;
  font-size: ${({ theme }) => theme.font.title};
  line-height: 28px;
  ${textShadow()}
  @container (max-width: 480px) { font-size: 18px; line-height: 24px; }
`;

const Line = styled.span`
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0 5px;
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 16px;

  & > span { overflow-wrap: anywhere; }
  [data-tone="bad"] { color: ${({ theme }) => theme.color.red}; }
  [data-tone="wait"] { color: ${({ theme }) => theme.color.gold}; }
`;

/** 排在名字右边；卡片太窄（手机）时换到下面，三个一样宽。 */
const Actions = styled.div`
  position: relative;
  display: flex;
  gap: 4px;
  @container (max-width: 389px) {
    flex: 1 0 100%;
    button { flex: 1; }
  }
`;

type Entry = { player: PlayerView; leaving?: boolean; joining?: boolean };

const byName = (a: Entry, b: Entry) => a.player.name.localeCompare(b.player.name);

/** 只给进出服的玩家播动画，筛选和切页不重播。 / Animate roster changes only. */
function usePresence(players: PlayerView[]) {
  const [shown, setShown] = useState<Entry[]>(() => players.map((player) => ({ player })).sort(byName));
  const previous = useRef(players);

  useEffect(() => {
    if (previous.current === players) return;
    const before = previous.current;
    previous.current = players;
    const known = new Set(before.map(({ uuid }) => uuid));
    const online = new Set(players.map(({ uuid }) => uuid));
    const departed = before.filter(({ uuid }) => !online.has(uuid));
    const next = players.map((player) => ({ player, joining: !known.has(player.uuid) }));
    const settled = players.map((player) => ({ player })).sort(byName);
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setShown(settled);
      return;
    }
    setShown([...next, ...departed.map((player) => ({ player, leaving: true }))].sort(byName));
    const timer = window.setTimeout(() => setShown(settled), theme.motion.quick);
    return () => window.clearTimeout(timer);
  }, [players]);

  return shown;
}

interface PlayerCardProps extends Entry {
  running: boolean;
  startedAtMs: number | null;
  show: (player: PlayerView, tab?: PlayerTab) => void;
  open: (action: PlayerAction) => void;
}

/** 名字下面两行：血量和延迟，在哪。每秒跟着变，只重画这两行。 */
function Vitals({ uuid }: { uuid: string }) {
  const n = players.use((view) => view.byUuid.get(uuid)?.n);
  const now = living.use((view) => (n === undefined ? undefined : view.byN.get(n)));
  const quiet = useQuiet();
  if (!now) return <Line>{quiet ? "没有新数据" : "刚进来…"}</Line>;
  const { health, pingMs } = now;
  const place = `${dimensionName(now.dim)} ${placeText(now.x, now.y, now.z)}`;
  return <>
    <Line>
      {health === null ? <span>看不到血量</span> : now.dead ? <span data-tone="bad">死了，还没重生</span> : <>
        <Heart $low={health <= 6} />
        <span data-tone={health <= 6 ? "bad" : undefined} title="血量">{Math.ceil(health)}/{Math.ceil(now.maxHealth ?? 20)}</span>
      </>}
      <span data-tone={pingMs >= 300 ? "bad" : pingMs >= 150 ? "wait" : undefined} title="延迟">· {pingMs} ms</span>
      {now.asleep && <span data-tone="wait">睡着</span>}
    </Line>
    <Line><span>{place}</span></Line>
  </>;
}

/** 名单每次整份推过来，里面的对象都是新的；按名字和 UUID 比，一个人进出不用重画所有卡片。 */
const samePlayer = ({ player: a, ...before }: PlayerCardProps, { player: b, ...after }: PlayerCardProps) =>
  a.uuid === b.uuid && a.name === b.name && !before.leaving === !after.leaving && !before.joining === !after.joining &&
  before.running === after.running && before.startedAtMs === after.startedAtMs && before.open === after.open && before.show === after.show;

const PlayerCard = memo(function PlayerCard({ player, leaving, joining, running, startedAtMs, open, show }: PlayerCardProps) {
  const disabled = leaving || !running;
  const choose = (kind: PlayerAction["kind"]) => open({ kind, player, startedAtMs });
  return (
    <Card $leaving={!!leaving} $joining={!!joining}>
      <Slot $size={56} $dark>
        <Face src={avatarOf(player.uuid)} alt="" />
      </Slot>
      <Text>
        <PlayerName type="button" aria-haspopup="dialog" title={`看 ${player.name} 的背包和经历`} disabled={leaving}
          onClick={() => show(player)}>{player.name}</PlayerName>
        <Vitals uuid={player.uuid} />
      </Text>
      <Actions>
        <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
          aria-label={`私信 ${player.name}`} onClick={() => choose("message")}>私信</Button>
        <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
          aria-label={`踢出 ${player.name}`} onClick={() => choose("kick")}>踢出</Button>
        <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
          aria-label={`管理 ${player.name}`} onClick={() => show(player, "manage")}>管理</Button>
      </Actions>
    </Card>
  );
}, samePlayer);

type Tab = "online" | "known" | RosterTab;

const TABS = [
  { value: "online", label: "在线" },
  { value: "known", label: "来过的人" },
  { value: "whitelist", label: "白名单" },
  { value: "operators", label: "管理员" },
  { value: "bans", label: "封禁" },
] as const satisfies { value: Tab; label: string }[];

export function PlayersPage() {
  const { snapshot, settings, phase } = useServer();
  const { go } = useNav();
  const [search, setSearch] = useState("");
  const [action, setAction] = useState<PlayerAction | null>(null);
  const [opened, setOpened] = useState<{ who: { uuid: string; name: string }; tab?: PlayerTab } | null>(null);
  const show = useCallback((who: { uuid: string; name: string }, first?: PlayerTab) => setOpened({ who, tab: first }), []);
  const [tab, setTab] = useState<Tab>("online");
  const rosters = useRosters((tab !== "online" && tab !== "known") || opened !== null);
  useWatch("players");
  const people = useMemo(() => snapshot?.players ?? [], [snapshot]);
  const shown = usePresence(people);
  const query = search.trim().toLowerCase();
  const visible = query
    ? shown.filter(
        ({ player }) => player.name.toLowerCase().includes(query) || player.uuid.toLowerCase().includes(query),
      )
    : shown;
  const maxPlayers = snapshot?.maxPlayers ?? settings?.maxPlayers ?? 0;
  const empty = {
    stopped: "启动后，玩家加入时会自动显示在这里。",
    starting: "正在启动，完成后将自动更新玩家列表。",
    stopping: "正在停止服务器，可在控制台查看存盘进度。",
    running: snapshot?.address
      ? connectGuide({
        listener: snapshot.address,
        lan: snapshot.lanAddress,
        running: true,
        remote: isPanel,
        proxied: !!settings && settings.forwarding !== "off",
        shared: settings?.publicAddress ?? "",
      }).first
      : "",
  };

  return (
    <Page>
      <PanelHeader title="玩家" icon="head">
        <Capacity key={people.length}>
          {tab === "online" && query && `匹配 ${visible.filter((item) => !item.leaving).length} 人 · `}
          {people.length} / {maxPlayers} 人在线
        </Capacity>
        {(tab !== "online" || shown.length > 0 || search) && (
          <SearchBox
            value={search}
            label="搜索玩家"
            placeholder="搜索名字或 UUID"
            width={252}
            onChange={setSearch}
          />
        )}
      </PanelHeader>
      <Tabs><Segmented value={tab} options={TABS} label="玩家名单" onChange={setTab} /></Tabs>
      {tab === "known" ? <KnownList query={query} onOpen={show} /> : tab !== "online" ? (
        <RosterList key={tab} tab={tab} query={query} control={rosters} />
      ) : shown.length === 0 ? (
        <StateMessage icon="head" title="暂无在线玩家" hint={empty[phase]}>
          <Button type="button" onClick={() => go(phase === "stopped" ? "overview" : "console")}>
            {phase === "stopped" ? "去总览页启动" : "查看控制台"}
          </Button>
        </StateMessage>
      ) : visible.length === 0 ? (
        <StateMessage icon="head" title="没有匹配的玩家" hint="可输入玩家名或 UUID 的一部分。">
          <Button type="button" onClick={() => setSearch("")}>清除搜索</Button>
        </StateMessage>
      ) : (
        <CardScroll>
          <CardGrid>
            {visible.map((entry) => (
              <PlayerCard
                key={entry.player.uuid}
                {...entry}
                running={phase === "running"}
                startedAtMs={snapshot?.startedAtMs ?? null}
                open={setAction}
                show={show}
              />
            ))}
          </CardGrid>
        </CardScroll>
      )}
      {opened && <PlayerDialog key={opened.who.uuid} {...opened} control={rosters} onAct={setAction} onClose={() => setOpened(null)} />}
      {action && <PlayerActionDialog action={action} onClose={() => setAction(null)} />}
    </Page>
  );
}
