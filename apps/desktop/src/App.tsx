import { type CSSProperties, useCallback, useEffect, useMemo, useState } from "react";
import styled, { css, keyframes, ThemeProvider } from "styled-components";

import { Hotbar } from "./components/layout/Hotbar";
import { LinkBanner } from "./components/layout/LinkBanner";
import { TitleBar } from "./components/layout/TitleBar";
import { Button, Panel, StateMessage, Toasts } from "./components/ui";
import { damagedSettings } from "./api/bamboo";
import { isPanel } from "./api/panel";
import { useSettingsRepair } from "./components/settings/RepairSettings";
import { openServerDirectory } from "./lib/openDirectory";
import { ConsolePage } from "./pages/ConsolePage";
import { OverviewPage } from "./pages/OverviewPage";
import { PlayersPage } from "./pages/PlayersPage";
import { PluginsPage } from "./pages/PluginsPage";
import { SettingsPage } from "./pages/SettingsPage";
import { WorldPage } from "./pages/WorldPage";
import { NavContext, PAGES, type PageId } from "./state/nav";
import { useColorMode, usePref } from "./state/prefs";
import { ServerProvider, useServer } from "./state/ServerContext";
import { SettingsDraftProvider } from "./state/SettingsDraft";
import { GlobalStyle } from "./theme/GlobalStyle";
import { lightTheme, theme } from "./theme/theme";
import { WorldBackdrop } from "./world/WorldBackdrop";

const Shell = styled.div`
  position: relative;
  display: flex;
  flex-direction: column;
  height: 100%;
  overflow: hidden;
  border: 2px solid ${({ theme }) => theme.color.ink};
`;

/** 压在世界上的一层暗色：总览页几乎不压，其它页压暗，让面板里的字好读。只变透明度。 */
const Dim = styled.div<{ $strong: boolean }>`
  position: absolute;
  inset: 0;
  background: ${({theme})=>theme.light ? "rgba(216,232,216,.39)" : "rgba(5,6,12,.62)"};
  opacity: ${({ $strong }) => ($strong ? 1 : 0)};
  pointer-events: none;
  transition: opacity ${({ theme }) => theme.motion.slow}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

/** 四周一圈固定的暗角，再给左边的快捷栏垫一道暗色，图标才压得住亮的天空。 */
const Vignette = styled.div`
  position: absolute;
  inset: 0;
  background:
    linear-gradient(90deg, rgba(0, 0, 0, 0.48) 0, rgba(0, 0, 0, 0) 150px),
    radial-gradient(ellipse 600px 300px at 16% 32%, rgba(4, 9, 12, 0.48), transparent),
    linear-gradient(180deg, rgba(0, 0, 0, 0.34) 40px, rgba(0, 0, 0, 0) 130px),
    radial-gradient(ellipse at 55% 40%, rgba(0, 0, 0, 0) 45%, rgba(0, 0, 0, 0.4) 100%);
  ${({theme})=>theme.light && css`
    background: linear-gradient(105deg, rgba(249,251,230,.94), rgba(241,249,227,.56) 48%, transparent 80%);
  `}
  @media (max-width: 560px) {
    background: linear-gradient(${({ theme }) => theme.light ? "#f7ffe9b5" : "#030610ad"} 270px, transparent 500px);
  }
  pointer-events: none;
`;

const Body = styled.div`
  position: relative;
  display: flex;
  flex: 1;
  min-height: 0;
  @media (max-width: 899px) { flex-direction: column; }
`;

const exit = keyframes`
  to {
    opacity: 0;
    transform: translate3d(0, calc(var(--enter-direction, 1) * -8px), 0);
  }
`;

const Stage = styled.main<{ $leaving: boolean }>`
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: var(--gap);
  min-width: 0;
  min-height: 0;
  padding: var(--inset) var(--inset) var(--inset) 4px;
  @media (max-width: 899px) {
    padding: var(--gap);
    overflow-y: auto;
  }
  ${({ $leaving }) =>
    $leaving &&
    css`
      animation: ${exit} ${({ theme }) => theme.motion.exit}ms ${({ theme }) => theme.motion.easeIn} forwards;
    `}

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const PAGE_VIEWS = {
  overview: OverviewPage,
  console: ConsolePage,
  players: PlayersPage,
  world: WorldPage,
  plugins: PluginsPage,
  settings: SettingsPage,
};

function Workspace() {
  const { phase, snapshot, settings, defaults, loadError, retry } = useServer();
  const [page, setPage] = useState<PageId>("overview");
  /** 真正画着的那一页：切页时旧页先退场，再换成新页。 */
  const [shown, setShown] = useState<PageId>("overview");
  const [direction, setDirection] = useState(1);
  const [staticSky, setStaticSky] = useState(false);
  const showStaticSky = useCallback(() => setStaticSky(true), []);
  const [backdrop] = usePref("bamboo.backdrop", ["live", "still"] as const);
  const go = useCallback((next: PageId) => {
    const from = PAGES.findIndex(({ id }) => id === shown);
    const to = PAGES.findIndex(({ id }) => id === next);
    setDirection(to > from ? 1 : -1);
    setPage(next);
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setShown(next);
    }
  }, [shown]);

  useEffect(() => {
    if (page === shown) {
      return;
    }
    const timer = window.setTimeout(() => setShown(page), theme.motion.exit);
    return () => window.clearTimeout(timer);
  }, [page, shown]);

  // 数字键 1–6 切页，正在输入框里打字时不响应；Ctrl / ⌘ + F 跳到这一页的搜索框，
  // 浏览器自带的查找搜不到虚拟列表里没画出来的日志。
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "f") {
        const search = document.querySelector<HTMLInputElement>("#root:not([inert]) input[data-search]");
        if (search) {
          event.preventDefault();
          search.focus();
          search.select();
        }
        return;
      }
      if (
        event.ctrlKey ||
        event.metaKey ||
        event.altKey ||
        document.querySelector('[role="dialog"]') ||
        target?.closest("input, textarea, [contenteditable], [role='dialog'], [role='slider']")
      ) {
        return;
      }
      const next = PAGES[Number(event.key) - 1];
      if (next) go(next.id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [go]);

  const nav = useMemo(() => ({ page, go }), [page, go]);
  const PageView = PAGE_VIEWS[shown];
  const loading = !snapshot || (shown === "overview" && !settings && !snapshot.running)
    || (shown === "settings" && (!settings || !defaults));
  const { ask: askRepair, dialog: repairDialog } = useSettingsRepair(retry);
  const [repairable, setRepairable] = useState(false);
  useEffect(() => {
    if (!loadError) return;
    let left = false;
    damagedSettings().then((files) => { if (!left) setRepairable(files.length > 0); }, () => {});
    return () => {
      left = true;
      setRepairable(false);
    };
  }, [loadError]);
  const [mode] = useColorMode();
  const day = mode === "light" || phase === "running" || phase === "starting" ? 1 : 0;

  return (
    <NavContext.Provider value={nav}>
      <Shell>
        <WorldBackdrop day={day} front={page === "overview"} still={backdrop === "still"} onStatic={showStaticSky} />
        <Vignette />
        <Dim $strong={page !== "overview"} />
        <TitleBar staticSky={staticSky} />
        <LinkBanner />
        <Body style={{ "--enter-direction": direction } as CSSProperties}>
          <Hotbar />
          <Stage key={shown} $leaving={page !== shown}>
            {loading ? (
              <Panel style={{ flex: 1 }}>
                {loadError ? (
                  <StateMessage icon="warning" title="读取服务器信息失败" hint={loadError}>
                    <Button type="button" onClick={retry}>重新读取</Button>
                    {!isPanel && <Button type="button" onClick={() => void openServerDirectory()}>打开服务器目录</Button>}
                    {repairable && <Button type="button" onClick={() => void askRepair()}>用默认设置重新生成…</Button>}
                  </StateMessage>
                ) : (
                  <StateMessage icon="clock" title="正在读取服务器信息" hint="读取完成后将自动显示。" />
                )}
              </Panel>
            ) : <PageView />}
          </Stage>
        </Body>
        {repairDialog}
        <Toasts />
      </Shell>
    </NavContext.Provider>
  );
}

export function App() {
  const [mode] = useColorMode();
  return (
    <ThemeProvider theme={mode === "light" ? lightTheme : theme}>
      <GlobalStyle />
      <ServerProvider>
        <SettingsDraftProvider>
          <Workspace />
        </SettingsDraftProvider>
      </ServerProvider>
    </ThemeProvider>
  );
}
