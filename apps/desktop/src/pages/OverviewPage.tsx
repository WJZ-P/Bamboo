import { type ReactNode, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import styled, { keyframes } from "styled-components";

import { Glyph, Item, type ItemName } from "../art/Pix";
import { wordmark } from "../art/wordmark";
import { PixelChart } from "../components/console/charts";
import { LogLineRow } from "../components/console/LogLineRow";
import { Button, LinkButton, Odometer, Panel, PanelHeader, StatusLamp, Well } from "../components/ui";
import { copyText, formatBytes, formatDuration, formatPercent, memoryScale } from "../lib/format";
import { logStore } from "../state/logStore";
import { metricsStore } from "../state/metricsStore";
import { useNav } from "../state/nav";
import { type ServerPhase, useServer } from "../state/ServerContext";
import { toastStore } from "../state/toastStore";
import { enter, textShadow, wellSurface } from "../theme/mixins";
import { theme } from "../theme/theme";

/** 上半截不放面板，世界直接露出来；字标、状态和启动按钮浮在天空上。 */
const Hero = styled.div`
  position: relative;
  display: flex;
  flex: 1 1 0;
  flex-direction: column;
  justify-content: center;
  min-height: 236px;
  padding: 0 0 6px 10px;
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

const pulse = keyframes`
  0%, 100% { transform: rotate(-9deg) scale(1); }
  50% { transform: rotate(-9deg) scale(1.07); }
`;

/** 字标右下角一句斜着的黄字，慢慢地一胀一缩。 */
const Splash = styled.div`
  position: absolute;
  right: -96px;
  bottom: -4px;
  width: 220px;
  color: ${({ theme }) => theme.color.gold};
  font-size: ${({ theme }) => theme.font.title};
  line-height: 1;
  text-align: center;
  ${textShadow("#3f3600")}
  white-space: nowrap;
  transform: rotate(-9deg);
  animation: ${pulse} 1.6s ease-in-out infinite;
  pointer-events: none;

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const StatusRow = styled.h1`
  display: flex;
  align-items: center;
  gap: 14px;
  margin-top: 18px;
  padding-left: 6px;
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow("rgba(0, 0, 0, 0.85)")}
`;

const Motd = styled.p`
  margin-top: 2px;
  padding-left: 6px;
  overflow: hidden;
  color: ${({ theme }) => theme.color.text};
  line-height: 24px;
  text-overflow: ellipsis;
  ${textShadow("rgba(0, 0, 0, 0.85)")}
  white-space: nowrap;
  opacity: 0.86;
`;

const Actions = styled.div`
  display: flex;
  align-items: center;
  gap: 14px;
  margin-top: 16px;
`;

const PowerButton = styled(Button)`
  min-width: 248px;
`;

const dots = keyframes`
  0% { clip-path: inset(0 100% 0 0); }
  25% { clip-path: inset(0 66% 0 0); }
  50% { clip-path: inset(0 33% 0 0); }
  75%, 100% { clip-path: inset(0 0 0 0); }
`;

/** 「正在启动」后面一个一个冒出来的三个点。 */
const Dots = styled.span`
  display: inline-block;
  width: 1.5em;
  text-align: left;
  animation: ${dots} 1.2s steps(1) infinite;

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const AddressChip = styled.div`
  ${wellSurface}
  display: flex;
  align-items: center;
  gap: 12px;
  height: 60px;
  padding: 0 10px 0 16px;
  background: rgba(8, 9, 14, 0.72);
`;

const AddressLabel = styled.div`
  color: ${({ theme }) => theme.color.textDim};
  font-size: ${({ theme }) => theme.font.tiny};
  line-height: 14px;
`;

const AddressText = styled.code`
  display: block;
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
  grid-template-columns: repeat(6, minmax(0, 1fr));
  gap: 8px;
  ${enter(1)}
`;

const Tile = styled.div`
  ${wellSurface}
  position: relative;
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  height: 68px;
  padding: 0 10px;
  overflow: hidden;
  background: rgba(8, 9, 14, 0.78);

  /* 图标要压在垫底的小曲线上面。 */
  & > svg {
    position: relative;
  }

  /* 窗口窄的时候六格挤不下图标，只留文字。 */
  @container (max-width: 990px) {
    & > svg {
      display: none;
    }
  }
`;

const TileText = styled.div`
  position: relative;
  min-width: 0;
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
`;

/** 数据格底下垫着的小曲线。 */
const TileChart = styled(PixelChart)`
  position: absolute;
  inset: 6px 2px 2px 2px;
  opacity: 0.3;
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
  transition: transform 320ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

const Lower = styled.div`
  display: grid;
  flex: none;
  grid-template-columns: minmax(340px, 0.9fr) minmax(0, 1.6fr);
  gap: 12px;
  height: clamp(196px, 31vh, 320px);
  ${enter(2)}
`;

const Steps = styled.ol`
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin: 0;
  padding: 0;
  list-style: none;
`;

const Step = styled.li`
  display: flex;
  gap: 10px;
  line-height: 24px;
`;

const StepNumber = styled.span`
  display: flex;
  flex: none;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-image: var(--tex-bamboo);
  background-size: 32px 32px;
  box-shadow: inset 2px 2px 0 0 rgba(255, 255, 255, 0.3);
  line-height: 1;
  ${textShadow()}
`;

const Kbd = styled.span`
  color: ${({ theme }) => theme.color.gold};
`;

const RecentWell = styled(Well)`
  display: flex;
  flex: 1;
  flex-direction: column;
  justify-content: flex-end;
  min-height: 0;
  padding: 6px 10px;
  overflow: hidden;
`;

const Hint = styled.p`
  margin: auto;
  color: ${({ theme }) => theme.color.textFaint};
  text-align: center;
`;

const SPLASHES = ["用 Rust 重写！", "竹子长得真快！", "一刻不落！", "不止一条线程！", "方块，还是方块！", "逐位对拍！"];
const splash = SPLASHES[Math.floor(Math.random() * SPLASHES.length)];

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

function StatTile(props: { icon: ItemName | "head"; label: string; color?: string; children: ReactNode; extra?: ReactNode }) {
  return (
    <Tile>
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
  const samples = useSyncExternalStore(metricsStore.subscribe, metricsStore.getSnapshot);
  const latest = samples.at(-1);
  const cpu = useMemo(() => samples.map((sample) => sample.processCpu), [samples]);
  const memory = useMemo(() => samples.map((sample) => sample.processMemory), [samples]);
  const cpuSeries = useMemo(() => [{ values: cpu, stroke: theme.chart.cpu, fill: theme.chart.cpuFill }], [cpu]);
  const memorySeries = useMemo(
    () => [{ values: memory, stroke: theme.chart.memory, fill: theme.chart.memoryFill }],
    [memory],
  );
  // 小图不按 100% 画，不然平时 CPU 只有几个百分点，曲线贴在底上看不出起伏。
  const cpuMax = Math.max(10, ...cpu) * 1.5;

  return (
    <>
      <StatTile
        icon="chip"
        label="CPU"
        color={theme.chart.cpu}
        extra={<TileChart series={cpuSeries} max={cpuMax} />}
      >
        {latest ? formatPercent(latest.processCpu) : "--"}
      </StatTile>
      <StatTile
        icon="memory"
        label="内存"
        color={theme.chart.memory}
        extra={<TileChart series={memorySeries} max={memoryScale(memory) * 1.3} />}
      >
        {latest ? formatBytes(latest.processMemory) : "--"}
      </StatTile>
    </>
  );
}

const RECENT_LINES = 12;

/** 最近的几条日志，新的在下面。单独订阅日志，不让总览页的其余部分跟着刷新。 */
function RecentLogs() {
  const lines = useSyncExternalStore(logStore.subscribe, logStore.getSnapshot);
  const recent = lines.slice(-RECENT_LINES);
  return (
    <RecentWell>
      {recent.length === 0 ? (
        <Hint>启动服务器后，这里会显示最新的运行记录。</Hint>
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
  const address = snapshot?.address ?? `${settings?.host ?? "-"}:${settings?.port ?? "-"}`;
  const maxPlayers = snapshot?.maxPlayers ?? settings?.maxPlayers ?? 0;
  const online = snapshot?.players.length ?? 0;

  // 优雅停止要等世界存完盘；等了三秒还没完，才把按钮换成「强制停止」。
  useEffect(() => {
    setCanForce(false);
    if (phase !== "stopping") {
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
  return (
    <>
      <Hero>
        <MarkRow>
          <Mark src={mark.url} width={mark.width * 2} height={mark.height * 2} alt="Bamboo" />
          <Splash aria-hidden>{splash}</Splash>
        </MarkRow>
        <StatusRow>
          <StatusLamp
            $size={16}
            $state={phase === "running" ? "on" : phase === "stopped" ? "off" : "busy"}
          />
          {STATUS_TEXT[phase]}
        </StatusRow>
        <Motd>{settings?.motd ?? ""}</Motd>
        <Actions>
          {showStop ? (
            <PowerButton
              type="button"
              $variant="redstone"
              $size="large"
              disabled={phase === "stopping" && !canForce}
              title={phase === "stopping" ? "不等世界存盘，直接结束" : undefined}
              onClick={() => void (phase === "stopping" ? forceStop() : stop())}
            >
              <Glyph name="stop" scale={3} />
              {phase === "running" ? (
                "停止服务器"
              ) : canForce ? (
                "强制停止"
              ) : (
                <>
                  正在停止
                  <Dots>...</Dots>
                </>
              )}
            </PowerButton>
          ) : (
            <PowerButton
              type="button"
              $variant="bamboo"
              $size="large"
              disabled={phase === "starting" || !settings}
              onClick={() => void start()}
            >
              <Glyph name="play" scale={3} />
              {phase === "starting" ? (
                <>
                  正在启动
                  <Dots>...</Dots>
                </>
              ) : (
                "启动服务器"
              )}
            </PowerButton>
          )}
          <AddressChip>
            <div>
              <AddressLabel>{snapshot?.running ? "连接地址" : "启动后的地址"}</AddressLabel>
              <AddressText>{address}</AddressText>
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
        <StatTile icon="gem" label="游戏版本">
          {snapshot?.gameVersion ?? "-"}
        </StatTile>
        <StatTile icon="link" label="协议号">
          {snapshot?.protocolVersion ?? "-"}
        </StatTile>
        <MetricTiles />
      </Tiles>

      <Lower>
        <Panel>
          <PanelHeader title="如何连接" icon="sign" />
          <Steps>
            <Step>
              <StepNumber>1</StepNumber>
              <span>打开 Minecraft {snapshot?.gameVersion ?? ""} 的「多人游戏」</span>
            </Step>
            <Step>
              <StepNumber>2</StepNumber>
              <span>
                添加服务器，地址填 <Kbd>{address}</Kbd>
              </span>
            </Step>
            <Step>
              <StepNumber>3</StepNumber>
              <span>别的电脑来连，改填本机的局域网 IP</span>
            </Step>
          </Steps>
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
