import { useEffect, useMemo, useRef, useState } from "react";
import styled, { css, keyframes } from "styled-components";

import type { PlayerView } from "../api/bamboo";
import { avatarOf } from "../art/avatar";
import { Item } from "../art/Pix";
import { Button, Panel, PanelHeader, SearchBox, Slot } from "../components/ui";
import { copyText } from "../lib/format";
import { useNav } from "../state/nav";
import { useServer } from "../state/ServerContext";
import { toastStore } from "../state/toastStore";
import { enter, textShadow, wellSurface } from "../theme/mixins";

const Page = styled(Panel)`
  flex: 1;
  ${enter(0)}
`;

const Capacity = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  white-space: nowrap;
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
  grid-template-columns: repeat(auto-fill, minmax(400px, 1fr));
  gap: 10px;
  margin: 0;
  padding: 0;
  list-style: none;
`;

const popIn = keyframes`
  from {
    opacity: 0;
    transform: scale(0.92);
  }
  to {
    opacity: 1;
    transform: none;
  }
`;

const popOut = keyframes`
  to {
    opacity: 0;
    transform: scale(0.92);
  }
`;

const Card = styled.li<{ $leaving: boolean }>`
  ${wellSurface}
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  padding: 10px 12px;
  animation: ${({ $leaving }) =>
    $leaving
      ? css`${popOut} 160ms ease-in forwards`
      : css`${popIn} 220ms ${({ theme }) => theme.motion.easeOut} backwards`};

  &:hover {
    background: rgba(255, 255, 255, 0.05);
  }

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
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
  overflow: hidden;
  font-size: ${({ theme }) => theme.font.title};
  line-height: 30px;
  text-overflow: ellipsis;
  ${textShadow()}
  white-space: nowrap;
`;

/** UUID 整条是个按钮，点一下复制。 */
const Uuid = styled.button`
  display: block;
  max-width: 100%;
  padding: 0;
  overflow: hidden;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textFaint};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 18px;
  text-overflow: ellipsis;
  white-space: nowrap;

  &:hover {
    color: ${({ theme }) => theme.color.gold};
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
  }
`;

const Empty = styled.div`
  display: flex;
  flex: 1;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  color: ${({ theme }) => theme.color.textDim};
  text-align: center;
`;

const Ghost = styled.div`
  margin-bottom: 6px;
  filter: grayscale(1) brightness(0.7);
  opacity: 0.7;
`;

const EmptyTitle = styled.p`
  color: ${({ theme }) => theme.color.text};
  font-size: ${({ theme }) => theme.font.title};
  ${textShadow()}
`;

const EXIT_MS = 160;

/** 离开的玩家多留一小会儿，等退场动画播完再从列表里拿掉。 */
function usePresence(players: PlayerView[]) {
  const [shown, setShown] = useState(() => players.map((player) => ({ player, leaving: false })));

  useEffect(() => {
    setShown((current) => {
      const online = new Set(players.map((player) => player.uuid));
      const kept = current
        .filter(({ player }) => !online.has(player.uuid))
        .map(({ player }) => ({ player, leaving: true }));
      return [...players.map((player) => ({ player, leaving: false })), ...kept].sort((left, right) =>
        left.player.name.localeCompare(right.player.name),
      );
    });
    const timer = window.setTimeout(
      () => setShown((current) => current.filter(({ leaving }) => !leaving)),
      EXIT_MS,
    );
    return () => window.clearTimeout(timer);
  }, [players]);

  return shown;
}

function PlayerCard({ player, leaving }: { player: PlayerView; leaving: boolean }) {
  const { runCommand } = useServer();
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
    <Card $leaving={leaving}>
      <Slot $size={60} $dark>
        <Face src={avatarOf(player.uuid)} alt="" />
      </Slot>
      <Text>
        <PlayerName>{player.name}</PlayerName>
        <Uuid type="button" title="点一下复制 UUID" onClick={() => void copy()}>
          {player.uuid}
        </Uuid>
      </Text>
      <Button
        type="button"
        $size="small"
        $variant={confirming ? "redstone" : "stone"}
        disabled={leaving}
        title="把这名玩家请出服务器（kick）"
        onClick={kick}
      >
        {confirming ? "确认踢出" : "踢出"}
      </Button>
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
  const address = snapshot?.address ?? "";

  return (
    <Page>
      <PanelHeader title="在线玩家" icon="head">
        <Capacity>
          {players.length} / {maxPlayers} 人
        </Capacity>
        <SearchBox
          value={search}
          label="搜索玩家"
          placeholder="按名字或 UUID 找"
          width={230}
          onChange={setSearch}
        />
      </PanelHeader>
      {shown.length === 0 ? (
        <Empty>
          <Ghost>
            <Item name="head" scale={4} />
          </Ghost>
          <EmptyTitle>现在没有玩家在线</EmptyTitle>
          {phase === "running" ? (
            <p>在游戏的「多人游戏」里添加服务器 {address}，进来的玩家会出现在这里。</p>
          ) : (
            <>
              <p>服务器还没有启动。</p>
              <Button type="button" onClick={() => go("overview")}>
                去总览页启动
              </Button>
            </>
          )}
        </Empty>
      ) : visible.length === 0 ? (
        <Empty>
          <EmptyTitle>没有找到「{search.trim()}」</EmptyTitle>
          <p>在线的 {players.length} 名玩家里没有名字或 UUID 对得上的。</p>
        </Empty>
      ) : (
        <Scroll>
          <Grid>
            {visible.map(({ player, leaving }) => (
              <PlayerCard key={player.uuid} player={player} leaving={leaving} />
            ))}
          </Grid>
        </Scroll>
      )}
    </Page>
  );
}
