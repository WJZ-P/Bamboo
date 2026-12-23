import { memo, useEffect, useMemo, useRef, useState } from "react";
import styled, { css, keyframes } from "styled-components";

import type { PlayerView } from "../api/bamboo";
import { avatarOf } from "../art/avatar";
import { Glyph } from "../art/Pix";
import { ManagePlayerDialog } from "../components/players/ManagePlayerDialog";
import { PlayerActionDialog } from "../components/players/PlayerActionDialog";
import { RosterList, type RosterTab } from "../components/players/RosterList";
import { Button, Panel, PanelHeader, SearchBox, Segmented, Slot, StateMessage } from "../components/ui";
import { isPanel } from "../api/panel";
import { connectGuide } from "../lib/address";
import { copyValue } from "../lib/copy";
import type { PlayerAction } from "../lib/playerActions";
import { useNav } from "../state/nav";
import { useServer } from "../state/ServerContext";
import { useRosters } from "../state/useRosters";
import { appear, enter, textShadow, truncate, wellSurface } from "../theme/mixins";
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

const Scroll = styled.div`
  flex: 1;
  min-height: 0;
  margin-right: -8px;
  padding-right: 8px;
  overflow-y: auto;
`;

const Tabs = styled.div`
  margin-bottom: var(--gap);
`;

const Grid = styled.ul`
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(400px, 100%), 1fr));
  gap: var(--gap);
  margin: 0;
  padding: 0;
  list-style: none;
`;

const popOut = keyframes`
  to {
    opacity: 0;
    transform: scale(0.92);
  }
`;

const Card = styled.li<{ $leaving: boolean; $joining: boolean }>`
  ${wellSurface}
  display: flex;
  flex-wrap: wrap;
  container-type: inline-size;
  align-items: center;
  gap: 8px var(--gap);
  min-width: 0;
  padding: 10px var(--gap);
  /* 几百人时，屏幕外的卡片不排版也不画；估的高度（不含内边距）要和画出来的一样，滚动条才不会跳。
     Off-screen cards cost nothing; the estimate matches what is drawn. */
  content-visibility: auto;
  contain-intrinsic-size: auto 56px;
  @media (max-width: 440px) { contain-intrinsic-size: auto 104px; }

  &:hover, &:focus-within {
    background: ${({ theme }) => theme.color.hover};
    border-color: ${({ theme }) => theme.color.greenDeep};
  }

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

const CopyValue = styled.button`
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 24px;
  text-align: left;
  cursor: copy;

  span { ${truncate} }

  &:hover {
    color: ${({ theme }) => theme.color.gold};
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
  }
`;

const PlayerName = styled(CopyValue)`
  line-height: 30px;
  font-size: ${({ theme }) => theme.font.title};
  color: ${({ theme }) => theme.color.text};
  ${textShadow()}
  @container (max-width: 480px) { font-size: 18px; line-height: 24px; }
  span { white-space: normal; overflow-wrap: anywhere; }
`;

/** 排在名字右边；卡片太窄（手机）时换到下面，三个一样宽。 */
const Actions = styled.div`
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
  open: (action: PlayerAction) => void;
  manage: (player: PlayerView) => void;
}

/** 名单每次整份推过来，里面的对象都是新的；按名字和 UUID 比，一个人进出不用重画所有卡片。 */
const samePlayer = ({ player: a, ...before }: PlayerCardProps, { player: b, ...after }: PlayerCardProps) =>
  a.uuid === b.uuid && a.name === b.name && !before.leaving === !after.leaving && !before.joining === !after.joining &&
  before.running === after.running && before.startedAtMs === after.startedAtMs && before.open === after.open && before.manage === after.manage;

const PlayerCard = memo(function PlayerCard({ player, leaving, joining, running, startedAtMs, open, manage }: PlayerCardProps) {
  const disabled = leaving || !running;
  const choose = (kind: PlayerAction["kind"]) => open({ kind, player, startedAtMs });
  const copy = (field: "name" | "uuid") =>
    copyValue(field === "name" ? "玩家名" : "UUID ", player[field], { body: player.name, avatar: player.uuid });

  return (
    <Card $leaving={!!leaving} $joining={!!joining}>
      <Slot $size={56} $dark>
        <Face src={avatarOf(player.uuid)} alt="" />
      </Slot>
      <Text>
        <PlayerName type="button" title="复制玩家名" aria-label={`复制玩家名 ${player.name}`} onClick={() => void copy("name")}>
          <span>{player.name}</span>
          <Glyph name="copy" scale={1} />
        </PlayerName>
        <CopyValue type="button" title={`复制 UUID · ${player.uuid}`} aria-label={`复制 UUID ${player.name}`} onClick={() => void copy("uuid")}>
          <Glyph name="copy" scale={1} />
          <span>{player.uuid}</span>
        </CopyValue>
      </Text>
      <Actions>
        <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
          aria-label={`私信 ${player.name}`} onClick={() => choose("message")}>私信</Button>
        <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
          aria-label={`踢出 ${player.name}`} onClick={() => choose("kick")}>踢出</Button>
        <Button type="button" $size="small" disabled={disabled} aria-haspopup="dialog"
          aria-label={`管理 ${player.name}`} onClick={() => manage(player)}>管理</Button>
      </Actions>
    </Card>
  );
}, samePlayer);

type Tab = "online" | RosterTab;

const TABS = [
  { value: "online", label: "在线" },
  { value: "whitelist", label: "白名单" },
  { value: "operators", label: "管理员" },
  { value: "bans", label: "封禁" },
] as const satisfies { value: Tab; label: string }[];

export function PlayersPage() {
  const { snapshot, settings, phase } = useServer();
  const { go } = useNav();
  const [search, setSearch] = useState("");
  const [action, setAction] = useState<PlayerAction | null>(null);
  const [managed, setManaged] = useState<PlayerView | null>(null);
  const [tab, setTab] = useState<Tab>("online");
  const rosters = useRosters(tab !== "online" || managed !== null);
  const players = useMemo(() => snapshot?.players ?? [], [snapshot]);
  const shown = usePresence(players);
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
      }).first
      : "",
  };

  return (
    <Page>
      <PanelHeader title="玩家" icon="head">
        <Capacity key={players.length}>
          {tab === "online" && query && `匹配 ${visible.filter((item) => !item.leaving).length} 人 · `}
          {players.length} / {maxPlayers} 人在线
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
      {tab !== "online" ? (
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
        <Scroll>
          <Grid>
            {visible.map((entry) => (
              <PlayerCard
                key={entry.player.uuid}
                {...entry}
                running={phase === "running"}
                startedAtMs={snapshot?.startedAtMs ?? null}
                open={setAction}
                manage={setManaged}
              />
            ))}
          </Grid>
        </Scroll>
      )}
      {managed && <ManagePlayerDialog player={managed} control={rosters} onClose={() => setManaged(null)} />}
      {action && <PlayerActionDialog action={action} onClose={() => setAction(null)} />}
    </Page>
  );
}
