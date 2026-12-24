import { Component, type ReactNode, useEffect, useRef, useState } from "react";
import styled from "styled-components";

import { errorText, t, useLanguage } from "../i18n";
import { usePref } from "../state/prefs";
import { useRunning } from "../state/server";
import { useWorldClock } from "../state/world";
import { Button, Empty, media, Overlays, unseen, Window } from "../ui";
import { WorldBackdrop } from "../world/WorldBackdrop";
import { Hud, PLACES } from "./Hud";
import { LeaveGuard } from "./leave";
import { usePageView } from "./pages";
import { go, type PageId, PAGES, usePage } from "./route";
import { Search } from "./Search";
import { Strips } from "./Strips";
import { TopBar } from "./TopBar";

const Frame = styled.div`
  position: relative;
  display: grid;
  grid-template-rows: auto auto minmax(0, 1fr) auto;
  grid-template-columns: minmax(0, 1fr);
  height: 100%;
`;

/* 不在总览时世界压暗，字才看得清。 / Dimmed behind every page but the overview. */
const Shade = styled.div`
  position: absolute;
  inset: 0;
  background: rgb(8 10 16 / 0.45);
  pointer-events: none;
`;

/* 底下淡出去，内容像是滑到快捷栏后面。 */
const Main = styled.main`
  position: relative;
  min-height: 0;
  margin-bottom: 12px;
  padding: 18px clamp(12px, 4vw, 56px) 60px;
  overflow: auto;
  overscroll-behavior: contain;
  mask-image: linear-gradient(#000000 calc(100% - 46px), transparent);

  &:focus {
    outline: none;
  }
`;

const Skip = styled.a`
  &:not(:focus) {
    ${unseen}
  }

  &:focus {
    position: absolute;
    z-index: 60;
    top: 8px;
    left: 8px;
    padding: 6px 14px;
    background: #000000;
  }

  ${media.phone} {
    display: none;
  }
`;

const NIGHT = 12_500;
const MORNING = 23_500;

/** 世界几点，背景就几点；没开服是夜里。 / Shows the time of the world, and night while stopped. */
function Backdrop({ front }: { front: boolean }) {
  const running = useRunning();
  const clock = useWorldClock();
  const [motion] = usePref("bamboo.backdrop", ["live", "still"] as const);
  const at = clock?.dayTime ?? 6000;
  return <WorldBackdrop day={running && (at < NIGHT || at > MORNING) ? 1 : 0} front={front} still={motion === "still"} onStatic={nothing} />;
}
const nothing = () => {};

/** 一页出错不连累别的：顶栏和快捷栏还在，换一页、再试一次都行。 / One broken page leaves the shell working. */
class Safe extends Component<{ children: ReactNode }, { error: unknown }> {
  state = { error: null as unknown };
  static getDerivedStateFromError(error: unknown) {
    return { error: error ?? new Error() };
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <Window>
        <Empty bad title={t("这一页出错了", "This page broke")} note={errorText(this.state.error)}>
          {/* 整页重开：面板换过版本以后，旧地址上的文件已经没有了。 / After an update the old files are gone. */}
          <Button onClick={() => window.location.reload()}>{t("重新打开", "Reload")}</Button>
        </Empty>
      </Window>
    );
  }
}

function Page({ page }: { page: PageId }) {
  const View = usePageView(page);
  return View && <View />;
}

/** 1 到 7 换页，和换手里的东西一样。正在打字、有弹窗时不算。 */
function useNumberKeys() {
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.defaultPrevented) return;
      const page = PAGES[Number(event.key) - 1];
      if (!page || document.getElementById("root")?.inert) return;
      if ((event.target as Element).closest?.("input, textarea, select, [contenteditable], [role='menu'], [role='listbox']")) return;
      go(page);
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
}

function Shell() {
  const page = usePage();
  const main = useRef<HTMLElement>(null);
  const [first] = useState(page);
  const moved = useRef(false);
  useNumberKeys();
  // 换页以后从正文接着走，读屏会念出页名。 / Focus follows to the new page, which announces its name.
  useEffect(() => {
    if (moved.current || page !== first) {
      moved.current = true;
      // 页面自己要了焦点（控制台的输入框）就不抢。 / Unless the page took focus itself.
      if (!main.current?.contains(document.activeElement)) main.current?.focus({ preventScroll: true });
    }
  }, [page, first]);
  return (
    <>
      <Backdrop front={page === "home"} />
      {page !== "home" && <Shade />}
      <Frame>
        <Skip href="#main" onClick={(event) => { event.preventDefault(); main.current?.focus(); }}>{t("跳到正文", "Skip to the content")}</Skip>
        <TopBar />
        <Strips />
        <Main key={page} ref={main} id="main" tabIndex={-1} aria-label={t(PLACES[page].name)}>
          <Safe><Page page={page} /></Safe>
        </Main>
        <Hud />
      </Frame>
      <Search />
      <LeaveGuard />
    </>
  );
}

export function App() {
  return (
    <>
      {/* 换语言就整页重建；没填完的都在 store 里。 / Changing the language rebuilds the page. */}
      <Shell key={useLanguage()} />
      <Overlays />
    </>
  );
}
