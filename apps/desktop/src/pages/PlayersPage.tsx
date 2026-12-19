import { useEffect, useMemo, useRef, useState } from "react";
import styled, { css, keyframes } from "styled-components";

import type { PlayerView } from "../api/bamboo";
import { avatarOf } from "../art/avatar";
import { Glyph } from "../art/Pix";
import { Button, Panel, PanelHeader, SearchBox, Slot, StateMessage } from "../components/ui";
import { copyText, localAddress } from "../lib/format";
import { useNav } from "../state/nav";
import { useServer } from "../state/ServerContext";
import { toastStore } from "../state/toastStore";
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

const Grid = styled.ul`
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(360px, 100%), 1fr));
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
  align-items: center;
  gap: var(--gap);
  min-width: 0;
  padding: 10px var(--gap);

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

const PlayerName = styled.div`
  ${truncate}
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  @media (max-width: 460px) {
    font-size: 18px;
    line-height: 24px;
    overflow-wrap: anywhere;
    white-space: normal;
  }
  ${textShadow()}
`;

/** UUID 整条是个按钮，点一下复制。 */
const Uuid = styled.button`
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  padding: 0;
  overflow: hidden;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 20px;

  span { ${truncate} }

  &:hover {
    color: ${({ theme }) => theme.color.gold};
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
  }
`;

const KickButton = styled(Button)`
  width: 92px;
  @media (max-width: 460px) { width: 80px; padding-inline: 4px; height: 38px; }

  span { ${appear} }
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

function PlayerCard({ player, leaving, joining }: Entry) {
  const { phase, runCommand } = useServer();
  const [confirming, setConfirming] = useState(false);
  const timer = useRef(0);

  useEffect(() => () => window.clearTimeout(timer.current), []);

  const copy = async () => {
    const copied = await copyText(player.uuid);
    toastStore.push(
      copied
        ? { kind: "success", title: "UUID 已复制", body: player.name, avatar: player.uuid }
        : { kind: "error", title: "复制失败", body: "系统没有让应用写剪贴板", icon: "warning" },
    );
  };

  // 踢人要点两下：第一下按钮变成「确认踢出」，三秒内不点就变回去。
  const kick = () => {
    window.clearTimeout(timer.current);
    if (!confirming) {
      setConfirming(true);
      timer.current = window.setTimeout(() => setConfirming(false), 3000);
      return;
    }
    setConfirming(false);
    void runCommand(`kick ${player.name}`);
  };

  return (
    <Card $leaving={!!leaving} $joining={!!joining}>
      <Slot $size={56} $dark>
        <Face src={avatarOf(player.uuid)} alt="" />
      </Slot>
      <Text>
        <PlayerName title={player.name}>{player.name}</PlayerName>
        <Uuid type="button" title={`复制 UUID · ${player.uuid}`} onClick={() => void copy()}>
          <Glyph name="copy" scale={1} />
          <span>{player.uuid}</span>
        </Uuid>
      </Text>
      <KickButton
        type="button"
        $size="small"
        $variant={confirming ? "redstone" : "stone"}
        disabled={leaving || phase !== "running"}
        aria-label={`${confirming ? "确认踢出" : "踢出"} ${player.name}`}
        title={confirming ? "3 秒内再次点击确认" : `踢出 ${player.name}`}
        onClick={kick}
      >
        <span key={String(confirming)}>{confirming ? "确认踢出" : "踢出"}</span>
      </KickButton>
    </Card>
  );
}

export function PlayersPage() {
  const { snapshot, settings, phase } = useServer();
  const { go } = useNav();
  const [search, setSearch] = useState("");
  const players = useMemo(() => snapshot?.players ?? [], [snapshot]);
  const shown = usePresence(players);
  const query = search.trim().toLowerCase();
  const visible = query
    ? shown.filter(
        ({ player }) => player.name.toLowerCase().includes(query) || player.uuid.toLowerCase().includes(query),
      )
    : shown;
  const maxPlayers = snapshot?.maxPlayers ?? settings?.maxPlayers ?? 0;
  const address = localAddress(snapshot?.address ?? "");
  const empty = {
    stopped: "启动后，玩家加入时会自动显示在这里。",
    starting: "正在启动，完成后将自动更新玩家列表。",
    stopping: "正在停止服务器，可在控制台查看存盘进度。",
    running: `在本机的「多人游戏」中添加服务器 ${address}。`,
  };

  return (
    <Page>
      <PanelHeader title="在线玩家" icon="head">
        <Capacity key={players.length}>
          {query && `匹配 ${visible.filter((item) => !item.leaving).length} 人 · `}
          {players.length} / {maxPlayers} 人
        </Capacity>
        {(shown.length > 0 || search) && (
          <SearchBox
            value={search}
            label="搜索玩家"
            placeholder="搜索名字或 UUID"
            width={252}
            onChange={setSearch}
          />
        )}
      </PanelHeader>
      {shown.length === 0 ? (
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
              <PlayerCard key={entry.player.uuid} {...entry} />
            ))}
          </Grid>
        </Scroll>
      )}
    </Page>
  );
}
