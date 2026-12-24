import { type ReactNode, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import styled, { useTheme } from "styled-components";

import { avatarOf } from "../art/avatar";
import { Glyph, Item, type ItemName } from "../art/Pix";
import { wordmark } from "../art/wordmark";
import { PixelChart } from "../components/console/charts";
import { LogLineRow } from "../components/console/LogLineRow";
import { RecentEvents } from "../components/overview/RecentEvents";
import { TickHealth } from "../components/overview/TickHealth";
import { WorldBackups } from "../components/overview/WorldBackups";
import { PowerControls } from "../components/server/PowerControls";
import { Button, LinkButton, Odometer, Panel, PanelHeader, Segmented, StatusLamp, Well } from "../components/ui";
import { openConnectHelp } from "../api/bamboo";
import { CONNECT_HELP_URL } from "../lib/links";
import { connectGuide, joinAddress } from "../lib/address";
import { copyValue } from "../lib/copy";
import { formatBytes, formatDuration, formatPercent, memoryScale } from "../lib/format";
import { logStore } from "../state/logStore";
import { metricsStore } from "../state/metricsStore";
import { useNav } from "../state/nav";
import { usePref } from "../state/prefs";
import { type ServerPhase, useServer } from "../state/ServerContext";
import { errorText, toastStore } from "../state/toastStore";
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
  bottom: -12px;
  max-width: 220px;
  ${truncate}
  /* 一半压在字标上、一半在天空上，两种配色都用游戏里的亮黄，浅色时再描一圈深边。 */
  color: #ffd83d;
  font-size: ${({ theme }) => theme.font.title};
  line-height: 1.5;
  text-align: center;
  text-shadow: ${({ theme }) => theme.light
    ? "2px 0 #3f3600, -2px 0 #3f3600, 0 2px #3f3600, 0 -2px #3f3600, 4px 4px #3f360066"
    : "2px 2px 0 #3f3600"};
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
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 8px;
  margin-top: 4px;
  padding-left: 4px;
  line-height: var(--row);
  ${textShadow()}
`;

/** 窗口窄时这一行会伸到树林上，浅色下深字看不清，垫一层底。 */
const HelpLink = styled(LinkButton)`
  padding: 0 4px;
  background: ${({ theme }) => theme.light ? "rgba(243, 245, 230, 0.8)" : "none"};
  color: inherit;
  line-height: inherit;
  text-decoration: underline;
  text-underline-offset: 4px;
  ${textShadow()}
`;

/** 连不上时的排查步骤在网站上。面板用普通链接，桌面窗口交给系统浏览器。 */
function ConnectHelp() {
  const text = "朋友连不上怎么办？";
  const title = "打开网页上的排查步骤";
  if (isPanel) {
    return <HelpLink as="a" href={CONNECT_HELP_URL} target="_blank" rel="noreferrer" title={title}>{text}</HelpLink>;
  }
  const open = () =>
    openConnectHelp().catch((reason) =>
      toastStore.push({ kind: "error", title: "打不开网页", body: `${errorText(reason)}。地址：${CONNECT_HELP_URL}`, icon: "link" }));
  return <HelpLink type="button" title={title} onClick={() => void open()}>{text}</HelpLink>;
}

const Actions = styled.div`
  display: flex;
  align-items: center;
  gap: var(--gap);
  margin-top: 16px;
  @media (max-width: 560px) {
    flex-wrap: wrap;
    & > * { height: 52px; }
    & > div { flex: 1 0 100%; justify-content: space-between; }
  }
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

  /* 能点的：图标跳一下，按下时整块沉一点。 */
  @media (prefers-reduced-motion: no-preference) {
    transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring};
    & > svg { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
    @media (hover: hover) {
      &:is(button):hover > svg { transform: translateY(-2px) scale(1.1); }
    }
    &:is(button):active { transform: translateY(2px); transition-duration: 40ms; }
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

/** 在线的几个人的头像。放得下几个就几个，放不下的折到下一行、裁掉。 / As many faces as fit. */
const Faces = styled.div`
  position: relative;
  display: flex;
  flex: 1;
  flex-wrap: wrap;
  gap: 4px;
  min-width: 0;
  height: 24px;
  margin-top: -4px;
  overflow: hidden;

  img {
    display: block;
    width: 24px;
    height: 24px;
    border: 2px solid ${({ theme }) => theme.color.ink};
    ${appear}
  }

  & + div { flex: none; }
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
  /** 图标和数字中间的。 */
  middle?: ReactNode;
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
      {props.middle}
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

const RECENT = [{ value: "events", label: "大事记" }, { value: "logs", label: "日志" }] as const;

export function OverviewPage() {
  const { snapshot, settings, phase } = useServer();
  const { go } = useNav();
  const [recent, setRecent] = usePref("bamboo.recent", ["events", "logs"] as const);
  const mark = useMemo(() => wordmark(), []);
  const guide = connectGuide({
    listener: snapshot?.address ?? (settings ? joinAddress(settings.host.trim(), settings.port) : ""),
    lan: snapshot?.lanAddress ?? null,
    running: !!snapshot?.running,
    remote: isPanel,
    proxied: !!settings && settings.forwarding !== "off",
    shared: settings?.publicAddress ?? "",
  });
  const maxPlayers = snapshot?.maxPlayers ?? settings?.maxPlayers ?? 0;
  const online = snapshot?.players.length ?? 0;

  const copyAddress = (address: string) => void copyValue("地址", address, { icon: "link" });

  const showStop = phase === "running" || phase === "stopping";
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
        {phase === "stopped" && snapshot?.problem && (
          <ConnectionHint role="alert">
            {{ unsaved: "上次停止时有东西没存进盘里。", failed: "上次是出错停的。", killed: "上次是被强行关掉的，可能断过电。" }[snapshot.problem]}
            <HelpLink type="button" onClick={() => go("console")}>看控制台里的红字</HelpLink>
          </ConnectionHint>
        )}
        <ConnectionHint>
          {phase === "stopping" ? "正在存盘停服，新的玩家暂时进不来。" : guide.hint}
          <ConnectHelp />
        </ConnectionHint>
        <Actions>
          <PowerControls />
          <AddressChip>
            <div style={{ minWidth: 0 }}>
              <AddressLabel>{guide.label}</AddressLabel>
              <AddressText title={guide.value}>{guide.value}</AddressText>
            </div>
            {guide.copy && (
              <Button type="button" $square aria-label={`复制地址 ${guide.value}`} title="复制地址" onClick={() => copyAddress(guide.value)}>
                <Glyph name="copy" />
              </Button>
            )}
          </AddressChip>
        </Actions>
      </Hero>

      <Tiles>
        <StatTile
          icon="head"
          label="在线玩家"
          link="players"
          middle={online > 0 && (
            <Faces aria-hidden>
              {snapshot?.players.slice(0, 12).map(({ uuid }) => <img key={uuid} src={avatarOf(uuid)} alt="" />)}
            </Faces>
          )}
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
          <PanelHeader title={recent === "events" ? "最近大事" : "最近日志"} icon="scroll">
            <Segmented value={recent} options={RECENT} label="看什么" onChange={setRecent} />
            <LinkButton type="button" onClick={() => go("console")}>
              打开控制台
              <Glyph name="chevronRight" />
            </LinkButton>
          </PanelHeader>
          {recent === "events" ? <RecentEvents /> : <RecentLogs />}
        </Panel>
      </Lower>
    </>
  );
}
