import { isMac, TRAFFIC_LIGHTS } from "../../api/desktop";
import { isPanel } from "../../api/panel";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import styled from "styled-components";

import { Glyph, type GlyphName, Item } from "../../art/Pix";
import { shownAddress } from "../../lib/address";
import { useNav } from "../../state/nav";
import { useColorMode, usePref } from "../../state/prefs";
import { type ServerPhase, useServer } from "../../state/ServerContext";
import { appear, springy, textShadow, truncate } from "../../theme/mixins";
import { StatusLamp } from "../ui";
import { useExitGuard } from "./useExitGuard";

const Bar = styled.header`
  position: relative;
  z-index: 20;
  display: flex;
  flex: none;
  align-items: center;
  gap: 10px;
  height: ${({ theme }) => theme.layout.titleBar}px;
  @media (max-width: 700px) {
    gap: 4px;
    padding-right: 4px;
    height: 46px;
    & > button { width: 34px; height: 34px; flex: none; }
  }
  padding-left: 6px;
  border-bottom: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme }) => (theme.light ? "#e6e8d9" : "#26262b")};
  background-image: ${({ theme }) => (theme.light ? "var(--tex-grain)" : "var(--tex-deepslate)")};
  background-size: 32px 32px;
  box-shadow:
    inset 0 2px 0 0 rgba(255, 255, 255, 0.12),
    inset 0 -2px 0 0 rgba(0, 0, 0, 0.45),
    0 4px 0 0 rgba(0, 0, 0, 0.3);
`;

const Brand = styled.div`
  display: flex;
  align-items: center;
  gap: 8px;
  pointer-events: none;
  @media (max-width: 700px) {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    min-width: 0;
    gap: 0 4px;
    line-height: 18px;
    & > svg { grid-row: 1 / 3; }
    & > span { ${truncate} }
    & > span:nth-child(2):last-child { grid-row: 1 / 3; align-self: center; }
  }
  ${textShadow()}
`;

/** 总览页的字标旁边已经写了游戏版本，这里写 Bamboo 自己的；其他页面写游戏版本。 */
const Sub = styled.span`
  pointer-events: auto;
  color: ${({ theme }) => theme.color.textFaint};
  @media (max-width: 700px) { font-size: 12px; }
`;

const Grow = styled.div`
  flex: 1;
  align-self: stretch;
`;

const Status = styled.div`
  display: flex;
  align-items: center;
  gap: 10px;
  height: 28px;
  padding: 0 10px 0 12px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.color.well};
  box-shadow:
    inset 2px 2px 0 0 rgba(0, 0, 0, 0.5),
    inset -2px -2px 0 0 rgba(255, 255, 255, 0.08);
  color: ${({ theme }) => theme.color.textDim};
  min-width: 0;
  white-space: nowrap;
  @media (max-width: 520px) {
    flex: none;
    gap: 6px;
    padding-inline: 8px;
  }
`;

const Address = styled.span`
  ${truncate}
  /* 完整地址和复制操作始终在总览页。 */
  @media (max-width: 520px) { display: none; }
`;

const Strong = styled.span`
  ${appear}
  color: ${({ theme }) => theme.color.text};
`;

/** 标题栏上的小按钮：暂停或者继续背景世界的动画。 */
const BackdropButton = styled.button`
  display: flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  padding: 0;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.color.well};
  box-shadow:
    inset 2px 2px 0 0 rgba(255, 255, 255, 0.12),
    inset -2px -2px 0 0 rgba(0, 0, 0, 0.5);
  color: ${({ theme }) => theme.color.textDim};
  ${springy}

  &:hover {
    border-color: ${({ theme }) => theme.color.edge};
    color: ${({ theme }) => theme.color.text};
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
    outline-offset: 2px;
  }
`;

/** 单独放一层，窗口按钮之间才不会带上标题栏的间距。 */
const WindowControls = styled.div`
  display: flex;
  align-self: stretch;
  margin-left: 2px;
`;

const WindowButton = styled.button<{ $danger?: boolean }>`
  display: flex;
  align-items: center;
  justify-content: center;
  width: 46px;
  @media (max-width: 700px) { width: 30px; }
  padding: 0;
  border: 0;
  border-left: 2px solid rgba(0, 0, 0, 0.55);
  background: none;
  color: ${({ theme }) => theme.color.textDim};

  &:hover {
    background-color: ${({ theme, $danger }) => ($danger ? theme.color.redstone.face : theme.color.stone.face)};
    background-image: var(--tex-${({ $danger }) => ($danger ? "redstone" : "stone")});
    background-size: 32px 32px;
    box-shadow:
      inset 2px 2px 0 0 rgba(255, 255, 255, 0.3),
      inset -2px -2px 0 0 rgba(0, 0, 0, 0.4);
    color: #ffffff;
  }

  &:active {
    box-shadow:
      inset 2px 2px 0 0 rgba(0, 0, 0, 0.4),
      inset -2px -2px 0 0 rgba(255, 255, 255, 0.2);
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
    outline-offset: -4px;
  }
`;

const PHASE_TEXT: Record<ServerPhase, string> = {
  stopped: "已停止",
  starting: "启动中",
  running: "运行中",
  stopping: "停止中",
};

const lampOf = (phase: ServerPhase) => (phase === "running" ? "on" : phase === "stopped" ? "off" : "busy");

/** 自绘标题栏。`data-tauri-drag-region` 让这块区域可以拖动窗口。 */
export function TitleBar({ staticSky }: { staticSky: boolean }) {
  const { page } = useNav();
  const { snapshot, phase } = useServer();
  const { requestExit, confirmation } = useExitGuard(phase);
  const [mode, setMode] = useColorMode();
  const [maximized, setMaximized] = useState(false);
  const [backdrop, setBackdrop] = usePref("bamboo.backdrop", ["live", "still"] as const);

  // 窗口对象要在组件里取：模块顶层调用会早于浏览器预览的假后端装好。
  useEffect(() => {
    if (isPanel) return;
    const appWindow = getCurrentWindow();
    let disposed = false;
    const refresh = () =>
      appWindow
        .isMaximized()
        .then((value) => !disposed && setMaximized(Boolean(value)))
        .catch(() => {});
    refresh();
    const unlisten = appWindow.onResized(refresh).catch(() => null);
    return () => {
      disposed = true;
      void unlisten.then((stop) => stop?.());
    };
  }, []);

  const buttons: { label: string; glyph: GlyphName; danger?: boolean; run: () => void }[] = [
    { label: "最小化", glyph: "minimize", run: () => void getCurrentWindow().minimize() },
    {
      label: maximized ? "还原" : "最大化",
      glyph: maximized ? "restore" : "maximize",
      run: () => void getCurrentWindow().toggleMaximize(),
    },
    { label: "关闭", glyph: "close", danger: true, run: requestExit },
  ];

  return (
    <Bar data-tauri-drag-region style={!isPanel && isMac ? { paddingLeft: TRAFFIC_LIGHTS } : undefined}>
      <Brand>
        <Item name="bamboo" />
        <span>Bamboo{isPanel ? " · Web" : ""}</span>
        {snapshot && (
          <Sub
            data-tauri-drag-region
            title={`Bamboo ${snapshot.bambooVersion} · Minecraft Java ${snapshot.gameVersion}（协议版本 ${snapshot.protocolVersion}）`}
          >
            {page === "overview" ? snapshot.bambooVersion : `MC ${snapshot.gameVersion}`}
          </Sub>
        )}
      </Brand>
      <Grow data-tauri-drag-region />
      <BackdropButton
        type="button"
        title={mode === "dark" ? "切换到浅色模式" : "切换到深色模式"}
        aria-label="浅色模式"
        aria-pressed={mode === "light"}
        onClick={() => setMode(mode === "dark" ? "light" : "dark")}
      >
        <Glyph name={mode === "dark" ? "sun" : "moon"} />
      </BackdropButton>
      {/* 只有总览页的世界会动；没有显卡时画的是静态天空，也用不上这个按钮。 */}
      {page === "overview" && !staticSky && (
        <BackdropButton
          type="button"
          aria-pressed={backdrop === "live"}
          aria-label="动态背景"
          title={backdrop === "live" ? "背景世界在动，点一下让它停住（更省电）" : "背景世界停住了，点一下让它动起来"}
          onClick={() => setBackdrop(backdrop === "live" ? "still" : "live")}
        >
          <Glyph name={backdrop === "live" ? "pause" : "play"} />
        </BackdropButton>
      )}
      {page !== "overview" && snapshot && (
        <Status>
          <StatusLamp key={phase} $state={lampOf(phase)} />
          <Strong>{PHASE_TEXT[phase]}</Strong>
          {phase === "running" && snapshot.address && (
            <Address title={`${snapshot.lanAddress ? "局域网连接地址" : "连接地址"} · 监听 ${snapshot.address}`}>
              {shownAddress(snapshot)}
            </Address>
          )}
        </Status>
      )}
      {isPanel ? (
        <BackdropButton type="button" title="退出面板" aria-label="退出面板" onClick={requestExit}>
          <Glyph name="close" />
        </BackdropButton>
      ) : isMac ? null : (
        <WindowControls>
          {buttons.map(({ label, glyph, danger, run }) => (
            <WindowButton key={glyph} type="button" aria-label={label} title={label} $danger={danger} onClick={run}>
              <Glyph name={glyph} />
            </WindowButton>
          ))}
        </WindowControls>
      )}
      {confirmation}
    </Bar>
  );
}
