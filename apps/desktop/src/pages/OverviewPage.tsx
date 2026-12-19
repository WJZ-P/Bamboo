import { type ReactNode, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import styled, { css, useTheme } from "styled-components";

import { Glyph, Item, type ItemName } from "../art/Pix";
import { wordmark } from "../art/wordmark";
import { PixelChart } from "../components/console/charts";
import { LogLineRow } from "../components/console/LogLineRow";
import { TickHealth } from "../components/overview/TickHealth";
import { WorldBackups } from "../components/overview/WorldBackups";
import { Button, LinkButton, Odometer, Panel, PanelHeader, StatusLamp, Well } from "../components/ui";
import { copyText, formatBytes, formatDuration, formatPercent, localAddress, memoryScale } from "../lib/format";
import { logStore } from "../state/logStore";
import { metricsStore } from "../state/metricsStore";
import { useNav } from "../state/nav";
import { type ServerPhase, useServer } from "../state/ServerContext";
import { toastStore } from "../state/toastStore";
import { appear, enter, focusRing, textShadow, truncate, wellSurface } from "../theme/mixins";
import { isPanel } from "../api/panel";
import { theme } from "../theme/theme";

/** 上半截不放面板，世界直接露出来；字标、状态和启动按钮浮在天空上。 */
const Hero = styled.div`
  position: relative;
  display: flex;
  flex: 1 1 0;
  flex-direction: column;
  justify-content: center;
  min-height: 0;
  padding: 0 0 4px 2px;

  @media (max-height: 640px) {
    img { width: auto; height: 48px; }
  }
  @media (max-width: 899px) {
    flex: 0 0 auto;
    padding-top: 8px;
    overflow-wrap: anywhere;
    img { width: auto; height: 48px; }
  }
  ${enter(0)}
`;

const MarkRow = styled.div`
  position: relative;
  align-self: flex-start;
`;

const Mark = styled.img`
  display: block;
  filter: drop-shadow(4px 4px 0 rgba(0, 0, 0, 0.35));
  pointer-events: none;
`;

const Splash = styled.div`
  position: absolute;
  right: -64px;
  bottom: -6px;
  max-width: 220px;
  ${truncate}
  color: ${({ theme }) => theme.color.gold};
  font-size: ${({ theme }) => theme.font.title};
  line-height: 1;
  text-align: center;
  ${textShadow("#3f3600")}
  white-space: nowrap;
  transform: rotate(-9deg);
  pointer-events: none;
`;

const StatusLine = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 14px;
  margin-top: var(--inset);
`;

const StatusRow = styled.h1`
  display: flex;
  align-items: center;
  gap: var(--gap);
  padding-left: 4px;
  ${appear}
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow()}
`;

const ConnectionHint = styled.p`
  margin-top: 4px;
  padding-left: 4px;
  line-height: var(--row);
  ${textShadow()}
`;

const Actions = styled.div`
  display: flex;
  align-items: center;
  gap: var(--gap);
  margin-top: 16px;
  @media (max-width: 560px) {
    flex-direction: column;
    align-items: stretch;
    & > * { height: 52px; }
    & > div { justify-content: space-between; }
  }
`;

const PowerButton = styled(Button)`
  min-width: 248px;
  ${({ $variant }) => $variant === "bamboo" && css`
    background-image: none;
    &:hover:not(:disabled) { background-color: #469d2b; }
  `}
`;

const ActionLabel = styled.span`
  display: flex;
  align-items: center;
  gap: var(--gap);
  ${appear}
`;

const AddressChip = styled.div`
  ${wellSurface}
  display: flex;
  align-items: center;
  gap: var(--gap);
  min-width: 0;
  height: 60px;
  padding: 0 10px 0 16px;
  background: ${({theme})=>theme.light ? theme.color.screen : "rgba(8,9,14,.72)"};
`;

const AddressLabel = styled.div`
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 14px;
`;

const AddressText = styled.code`
  display: block;
  ${truncate}
  font-family: inherit;
  font-size: ${({ theme }) => theme.font.title};
  line-height: 28px;
  ${textShadow()}
  user-select: text;
`;

const Tiles = styled.div`
  display: grid;
  flex: none;
  container-type: inline-size;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  @media (max-width: 740px) { grid-template-columns: repeat(2, minmax(0, 1fr)); }
  gap: var(--gap);
  ${enter(1)}
`;

const Tile = styled.div`
  ${wellSurface}
  position: relative;
  display: flex;
  align-items: center;
  gap: var(--gap);
  min-width: 0;
  height: 76px;
  padding: 0 var(--inset);
  ${focusRing}

  &:is(button):hover {
    border-color: ${({ theme }) => theme.color.green};
  }

  @media (max-height: 640px) {
    height: 64px;
  }
  overflow: hidden;
  background: ${({theme})=>theme.light ? theme.color.screen : "rgba(8,9,14,.78)"};

  /* 图标要压在垫底的小曲线上面。 */
  & > svg {
    position: relative;
  }

  @container (max-width: 940px) {
    padding: 0 var(--gap);
    gap: 8px;
  }
`;

const TileText = styled.div`
  position: relative;
  min-width: 0;
  flex: 1;
  text-align: right;
`;

const TileLabel = styled.div`
  color: ${({ theme }) => theme.color.textDim};
  line-height: 20px;
  white-space: nowrap;
`;

const TileValue = styled.div<{ $color?: string }>`
  overflow: hidden;
  color: ${({ $color }) => $color ?? "inherit"};
  font-size: ${({ theme }) => theme.font.title};
  line-height: 30px;
  text-overflow: ellipsis;
  ${textShadow()}
  white-space: nowrap;
  @media (max-width: 420px) { font-size: 19px; }
`;

/** 数据格底下垫着的小曲线。 */
const TileChart = styled(PixelChart)`
  position: absolute;
  inset: 6px 2px 2px 2px;
  opacity: 0.22;
`;

/** 经验条样子的容量条：亮的那段只用 `transform` 伸缩。 */
const Meter = styled.div`
  position: absolute;
  right: 2px;
  bottom: 2px;
  left: 2px;
  height: 6px;
  overflow: hidden;
  background: rgba(0, 0, 0, 0.6);
`;

const MeterFill = styled.div`
  width: 100%;
  height: 100%;
  background:
    repeating-linear-gradient(90deg, transparent 0 14px, rgba(0, 0, 0, 0.45) 14px 16px),
    linear-gradient(#b8f070 0 2px, #7fe04f 2px 4px, #3f8f27 4px 6px);
  transform-origin: left;
  transition: transform ${({ theme }) => theme.motion.slow}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

const Lower = styled.div`
  display: grid;
  flex: none;
  grid-template-columns: minmax(340px, 0.9fr) minmax(0, 1.6fr);
  gap: var(--gap);
  height: clamp(218px, 31vh, 292px);
  ${enter(2)}

  @media (max-height: 640px) {
    height: 192px;
  }
  @media (max-width: 740px) {
    grid-template-columns: minmax(0, 1fr);
    grid-auto-rows: 192px;
    height: auto;
  }
`;

const Config = styled.dl`
  display: grid;
  flex: 1;
  grid-template-columns: auto minmax(0, 1fr);
  grid-template-rows: repeat(4, minmax(0, 1fr));
  align-items: center;
  column-gap: var(--gap);
  margin: 0;

  dt {
    display: flex;
    align-items: center;
    gap: 8px;
    color: ${({ theme }) => theme.color.textDim};
  }

  dd {
    ${truncate}
    margin: 0;
    text-align: right;
    user-select: text;
  }
`;

const RecentWell = styled(Well)`
  display: flex;
  flex: 1;
  flex-direction: column;
  justify-content: flex-end;
  min-height: 0;
  padding: 4px var(--gap);
  overflow: hidden;
`;

const Hint = styled.p`
  margin: auto;
  color: ${({ theme }) => theme.color.textFaint};
  text-align: center;
`;

const STATUS_TEXT: Record<ServerPhase, string> = {
  stopped: "服务器已停止",
  starting: "服务器正在启动",
  running: "服务器运行中",
  stopping: "服务器正在停止",
};

/** 运行时长每秒变化，单独做成组件，不让整个页面跟着重渲染。 */
function Uptime({ startedAtMs }: { startedAtMs: number | null }) {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (startedAtMs === null) {
      return;
    }
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [startedAtMs]);

  if (startedAtMs === null) {
    return <>--:--:--</>;
  }
  return <Odometer text={formatDuration((now - startedAtMs) / 1000)} />;
}

function StatTile(props: {
  icon: ItemName | "head";
  label: string;
  color?: string;
  children: ReactNode;
  extra?: ReactNode;
  link?: "players" | "console";
}) {
  const { go } = useNav();
  const { link } = props;
  return (
    <Tile
      as={link ? "button" : "div"}
      type={link ? "button" : undefined}
      title={link && (link === "players" ? "查看在线玩家" : "查看资源曲线")}
      onClick={link ? () => go(link) : undefined}
    >
      {props.extra}
      <Item name={props.icon} />
      <TileText>
        <TileLabel>{props.label}</TileLabel>
        <TileValue $color={props.color}>{props.children}</TileValue>
      </TileText>
    </Tile>
  );
}

/** CPU 和内存两格。单独订阅采样，每秒只刷新这两格。 */
function MetricTiles() {
  const theme = useTheme();
  const samples = useSyncExternalStore(metricsStore.subscribe, metricsStore.getSnapshot);
  const latest = samples.at(-1);
  const cpu = useMemo(() => samples.map((sample) => sample.processCpu), [samples]);
  const memory = useMemo(() => samples.map((sample) => sample.processMemory), [samples]);
  // 垫在数字底下的小图只画面积、不描线，免得一条亮线从数字中间穿过去。
  const cpuSeries = useMemo(() => [{ values: cpu, fill: theme.chart.cpu }], [cpu,theme]);
  const memorySeries = useMemo(() => [{ values: memory, fill: theme.chart.memory }], [memory,theme]);
  // 小图不按 100% 画，不然平时 CPU 只有几个百分点，曲线贴在底上看不出起伏。
  const cpuMax = Math.max(10, ...cpu) * 1.5;

  return (
    <>
      <StatTile
        icon="chip"
        label="进程 CPU"
        link="console"
        color={theme.chart.cpu}
        extra={<TileChart series={cpuSeries} max={cpuMax} />}
      >
        {latest ? formatPercent(latest.processCpu) : "--"}
      </StatTile>
      <StatTile
        icon="memory"
        label="进程内存"
        link="console"
        color={theme.chart.memory}
        extra={<TileChart series={memorySeries} max={memoryScale(memory) * 1.3} />}
      >
        {latest ? formatBytes(latest.processMemory) : "--"}
      </StatTile>
    </>
  );
}

/** 最近的几条日志，新的在下面。单独订阅日志，不让总览页的其余部分跟着刷新。 */
function RecentLogs() {
  const lines = useSyncExternalStore(logStore.subscribe, logStore.getSnapshot);
  const ref = useRef<HTMLDivElement>(null);
  const [count, setCount] = useState(0);
  useEffect(() => {
    const observer = new ResizeObserver(([entry]) => {
      setCount(Math.floor(entry.contentRect.height / theme.layout.row));
    });
    if (ref.current) observer.observe(ref.current);
    return () => observer.disconnect();
  }, []);
  const recent = count ? lines.slice(-count) : [];
  return (
    <RecentWell ref={ref}>
      {lines.length === 0 ? (
        <Hint>暂无日志，可在控制台查看后续输出。</Hint>
      ) : (
        recent.map((line) => <LogLineRow key={line.id} line={line} />)
      )}
    </RecentWell>
  );
}

export function OverviewPage() {
  const { snapshot, settings, phase, start, stop, forceStop } = useServer();
  const { go } = useNav();
  const mark = useMemo(() => wordmark(), []);
  const [canForce, setCanForce] = useState(false);
  const listener = snapshot?.address ?? (settings ? `${settings.host.trim()}:${settings.port}` : "");
  const address = isPanel ? listener : localAddress(listener);
  const maxPlayers = snapshot?.maxPlayers ?? settings?.maxPlayers ?? 0;
  const online = snapshot?.players.length ?? 0;

  // 优雅停止要等世界存完盘；等了三秒还没完，才把按钮换成「强制停止」。
  useEffect(() => {
    setCanForce(false);
    if (isPanel || phase !== "stopping") {
      return;
    }
    const timer = window.setTimeout(() => setCanForce(true), 3000);
    return () => window.clearTimeout(timer);
  }, [phase]);

  const copyAddress = async () => {
    const copied = await copyText(address);
    toastStore.push(
      copied
        ? { kind: "success", title: "地址已复制", body: address, icon: "link" }
        : { kind: "error", title: "复制失败", body: "系统没有让应用写剪贴板", icon: "warning" },
    );
  };

  const showStop = phase === "running" || phase === "stopping";
  const label = {
    starting: "正在启动…",
    running: "停止服务器",
    stopping: canForce ? "强制停止" : "正在存盘…",
    stopped: "启动服务器",
  }[phase];
  const auth = settings?.forwarding === "modern"
    ? "现代转发"
    : settings?.forwarding === "legacy"
      ? "传统转发"
      : settings?.onlineMode ? "正版验证" : "离线模式";
  return (
    <>
      <Hero>
        <MarkRow>
          <Mark src={mark.url} width={mark.width * 2} height={mark.height * 2} alt="Bamboo" />
          <Splash>MC {snapshot?.gameVersion}</Splash>
        </MarkRow>
        <StatusLine>
          <StatusRow key={phase} aria-live="polite">
            <StatusLamp
              $size={16}
              $state={phase === "running" ? "on" : phase === "stopped" ? "off" : "busy"}
            />
            {STATUS_TEXT[phase]}
          </StatusRow>
          {phase === "running" && snapshot?.startedAtMs != null && <TickHealth startedAtMs={snapshot.startedAtMs} />}
        </StatusLine>
        <ConnectionHint>
          {isPanel ? "连接游戏时请使用服务器的实际 IP 或域名。" : address !== listener
            ? `${showStop ? "监听" : "将监听"} ${listener} · 局域网玩家请填写这台电脑的局域网 IP`
            : "在游戏的「多人游戏」中添加服务器，填入下方地址。"}
        </ConnectionHint>
        <Actions>
          <PowerButton
            type="button"
            $variant={showStop ? "redstone" : "bamboo"}
            disabled={showStop ? phase === "stopping" && !canForce : phase === "starting" || !settings}
            $size="large"
            title={canForce ? "不等世界存盘，直接结束" : undefined}
            onClick={() => void (phase === "stopping" ? forceStop() : showStop ? stop() : start())}
          >
            <ActionLabel key={label}>
              <Glyph name={showStop ? "stop" : "play"} scale={3} />
              {label}
            </ActionLabel>
          </PowerButton>
          <AddressChip>
            <div style={{ minWidth: 0 }}>
              <AddressLabel>{isPanel ? "服务端监听地址" : snapshot?.running ? "本机连接地址" : "启动后本机连接"}</AddressLabel>
              <AddressText title={address}>{address}</AddressText>
            </div>
            <Button type="button" $square aria-label="复制地址" title="复制地址" onClick={() => void copyAddress()}>
              <Glyph name="copy" />
            </Button>
          </AddressChip>
        </Actions>
      </Hero>

      <Tiles>
        <StatTile
          icon="head"
          label="在线玩家"
          link="players"
          extra={
            <Meter>
              <MeterFill style={{ transform: `scaleX(${maxPlayers > 0 ? Math.min(1, online / maxPlayers) : 0})` }} />
            </Meter>
          }
        >
          <Odometer text={String(online)} /> / {maxPlayers}
        </StatTile>
        <StatTile icon="clock" label="运行时长">
          <Uptime startedAtMs={snapshot?.startedAtMs ?? null} />
        </StatTile>
        <MetricTiles />
      </Tiles>

      <Lower>
        <Panel>
          <PanelHeader title={showStop ? "下次启动" : "启动配置"} icon="sign">
            <WorldBackups />
            <LinkButton type="button" onClick={() => go("settings")}>
              修改设置 <Glyph name="chevronRight" />
            </LinkButton>
          </PanelHeader>
          {settings ? (
            <Config>
              <dt><Item name="sapling" scale={1} />世界</dt>
              <dd title={settings.levelName}>{settings.levelName}</dd>
              <dt><Item name="scroll" scale={1} />介绍</dt>
              <dd title={settings.motd}>{settings.motd || "未填写"}</dd>
              <dt><Item name="shield" scale={1} />登录方式</dt>
              <dd>{auth}</dd>
              <dt><Item name="signal" scale={1} />视距</dt>
              <dd>{settings.viewDistance} 区块</dd>
            </Config>
          ) : <Hint>请在设置页重新读取配置。</Hint>}
        </Panel>
        <Panel>
          <PanelHeader title="最近日志" icon="scroll">
            <LinkButton type="button" onClick={() => go("console")}>
              打开控制台
              <Glyph name="chevronRight" />
            </LinkButton>
          </PanelHeader>
          <RecentLogs />
        </Panel>
      </Lower>
    </>
  );
}
