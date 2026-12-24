import { getCurrentWindow } from "@tauri-apps/api/window";
import { type ReactNode, useEffect, useState } from "react";
import styled from "styled-components";

import { isMac, TRAFFIC_LIGHTS } from "../api/desktop";
import { isPanel } from "../api/panel";
import { L, n, t } from "../i18n";
import { type Phase, server, usePhase } from "../state/server";
import { usePhone } from "../theme";
import { Button, cut, HoldButton, Icon, type IconName, IconButton, media, MenuButton, onDark, tiled, tip, unseen } from "../ui";
import { askForce, askRestart, askStop, cancelRestart, restartLater, startNow, stopNow } from "./power";
import { openSearch } from "./Search";
import { useServerName } from "./serverName";
import { phaseName, useStatus } from "./status";
import { UsersButton } from "./Users";

const Bar = styled.header`
  position: relative;
  z-index: 20;
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  height: 44px;
  padding: 0 14px;
  border-bottom: 2px solid #000000;
  background-color: #26262b;
  ${tiled("deepslate")}
  ${onDark}
  box-shadow: inset 0 2px 0 rgb(255 255 255 / 0.12), inset 0 -2px 0 rgb(0 0 0 / 0.5);

  /* 系统的三个圆点是按 40 像素高的一条摆在正中的（src-tauri/src/window.rs）。 */
  &[data-mac] {
    height: 40px;
    padding-left: ${TRAFFIC_LIGHTS};
  }

  &[data-frame] {
    padding-right: 0;
  }

  ${media.phone} {
    gap: 8px;
    height: calc(54px + env(safe-area-inset-top));
    padding: env(safe-area-inset-top) 8px 0;
  }
`;

/* 名字和一句话。手机上叠成两行。 / Name and status, stacked on phones. */
const Words = styled.div`
  display: flex;
  flex: 1;
  align-self: stretch;
  align-items: center;
  gap: 14px;
  min-width: 0;

  & > h1 {
    flex: 0 1 auto;
    font-size: inherit;
    line-height: 24px;
    ${cut}
  }

  & > [data-tone] {
    flex: 0 1 auto;
    color: var(--dim);
    ${cut}

    &[data-tone="bad"] { color: var(--bad); }
    &[data-tone="wait"] { color: var(--gold); }

    ${media.mouse} {
      &:is(a):hover {
        color: #ffffff;
        text-decoration: underline;
        text-decoration-thickness: 2px;
        text-underline-offset: 4px;
      }
    }
  }

  ${media.phone} {
    flex-direction: column;
    align-items: stretch;
    justify-content: center;
    gap: 0;

    & > h1, & > [data-tone] {
      line-height: 22px;
    }
    & > [data-tone] {
      font-size: 14px;
    }
  }
`;

const Tools = styled.div`
  display: flex;
  flex: none;
  align-items: center;
  gap: 8px;
`;

/* 样子是聊天框，点开就是搜索。 / Looks like the chat line; opens the search. */
const Finder = styled.button`
  display: flex;
  align-items: center;
  gap: 10px;
  width: 250px;
  height: 30px;
  padding: 0 10px;
  border: 2px solid #000000;
  background: rgb(0 0 0 / 0.55);
  color: var(--dim);

  & > span {
    flex: 1;
    min-width: 0;
    text-align: start;
    ${cut}
  }

  ${media.mouse} {
    &:hover {
      border-color: #ffffff;
      color: #ffffff;
    }
  }

  ${media.narrow} {
    width: 160px;
  }
`;

const Told = styled.span`
  ${unseen}
`;

const Buttons = styled.div`
  display: flex;
  align-self: stretch;
`;

const WindowButton = styled.button`
  display: grid;
  place-items: center;
  width: 46px;
  border-left: 2px solid rgb(0 0 0 / 0.55);
  color: var(--dim);

  &:hover {
    background-color: #6f6f6f;
    ${tiled("stone")}
    box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.3), inset -2px -2px 0 rgb(0 0 0 / 0.4);
    color: #ffffff;
  }

  &[data-close]:hover {
    background-color: #b3271d;
    background-image: var(--tex-redstone);
  }

  &:active {
    box-shadow: inset 2px 2px 0 rgb(0 0 0 / 0.4), inset -2px -2px 0 rgb(255 255 255 / 0.2);
  }

  &:focus-visible {
    outline-offset: -4px;
  }
`;

/** Windows 和 Linux 的窗口没有边框，三个按钮自己画。 / Windows and Linux windows draw their own. */
function WindowButtons() {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    const own = getCurrentWindow();
    let gone = false;
    const look = () => own.isMaximized().then((value) => !gone && setMaximized(Boolean(value))).catch(() => {});
    void look();
    const listening = own.onResized(() => void look()).catch(() => null);
    return () => {
      gone = true;
      void listening.then((stop) => stop?.());
    };
  }, []);
  const buttons: [label: string, icon: IconName, run: () => Promise<void>][] = [
    [t("最小化", "Minimize"), "minimize", () => getCurrentWindow().minimize()],
    maximized
      ? [t("还原", "Restore"), "restore", () => getCurrentWindow().toggleMaximize()]
      : [t("最大化", "Maximize"), "maximize", () => getCurrentWindow().toggleMaximize()],
    // 要不要问、停不停服，都由后端决定（api/desktop.ts）。 / The backend decides what closing means.
    [t("关闭", "Close"), "close", () => getCurrentWindow().close()],
  ];
  return (
    <Buttons>
      {buttons.map(([label, icon, run], index) => (
        <WindowButton key={index} type="button" aria-label={label} data-close={icon === "close" ? "" : undefined} onClick={() => void run().catch(() => {})} {...tip(label)}>
          <Icon name={icon} />
        </WindowButton>
      ))}
    </Buttons>
  );
}

/** 改过、要重启才生效的有几项，写在「重启」底下。 / How many saved settings wait for a restart. */
const useWaiting = () => server.use((view) => view.snapshot?.waiting.length ?? 0);

function Power({ phase, phone }: { phase: Phase | null; phone: boolean }) {
  const planned = server.use((view) => view.snapshot?.restartPlanned ?? false);
  const waiting = useWaiting();
  const [busy, setBusy] = useState(false);
  if (!phase) return null;
  if (phase === "stopped") {
    const go = async () => {
      setBusy(true);
      await startNow();
      setBusy(false);
    };
    return <Button size="small" icon="play" busy={busy} onClick={() => void go()}>{t("启动", "Start")}</Button>;
  }
  if (phase === "stopping") {
    return (
      <MenuButton size="small" icon="stop" items={[{ label: t("不等存盘，直接停…", "Quit without saving…"), icon: "warning", danger: true, onClick: () => void askForce() }]}>
        {phone ? t("在停", "Stopping") : t("正在停", "Stopping")}
      </MenuButton>
    );
  }
  if (phase !== "running") return <Button size="small" busy>{phase === "starting" ? t("正在开", "Starting") : t("正在重启", "Restarting")}</Button>;
  const effect = waiting ? t(`${waiting} 项设置会生效`, `${n(waiting, "setting")} will take effect`) : undefined;
  const restarts = [
    { label: t("现在重启…", "Restart now…"), icon: "restart" as const, note: effect, onClick: () => void askRestart() },
    planned
      ? { label: t("不等着重启了", "Cancel the planned restart"), icon: "undo" as const, onClick: () => void cancelRestart() }
      : { label: t("没人了再重启", "Restart once empty"), icon: "pause" as const, note: t("最后一个人走了就重启", "As soon as the last player leaves"), onClick: () => void restartLater() },
  ];
  if (phone) {
    return (
      <MenuButton size="small" icon="power" aria-label={t("重启和停止", "Restart and stop")} items={[...restarts, { label: t("停止服务器…", "Stop the server…"), icon: "stop", danger: true, onClick: () => void askStop() }]}>
        {null}
      </MenuButton>
    );
  }
  return (
    <>
      <MenuButton size="small" icon="restart" items={restarts} hint={effect}>
        {waiting ? t(`重启（${waiting}）`, `Restart (${waiting})`) : t("重启", "Restart")}
      </MenuButton>
      <HoldButton size="small" tone="stone" icon="stop" onDone={stopNow}>{t("按住停止", "Hold to stop")}</HoldButton>
    </>
  );
}

const SEARCH_KEYS = isMac ? "⌘K" : "Ctrl K";
const FIND = L("找玩家、设置、命令", "Find anything");

/** 顶上那一条。空的地方能拖着窗口走。 / The bar on top. Its bare parts drag the window. */
export function TopBar({ children }: { children?: ReactNode }) {
  const phase = usePhase();
  const status = useStatus();
  const name = useServerName();
  const phone = usePhone();
  const version = server.use((view) => view.snapshot?.bambooVersion);
  const game = server.use((view) => view.snapshot?.gameVersion);
  const drag = isPanel ? {} : { "data-tauri-drag-region": "" };
  return (
    <Bar {...drag} data-mac={!isPanel && isMac ? "" : undefined} data-frame={!isPanel && !isMac ? "" : undefined}>
      <Icon name="bamboo" />
      {phone ? (
        // 整块都能点，手指才按得准。 / One target tall enough for a finger.
        <Words as="a" href={status.href}>
          <h1>{name}</h1>
          <span data-tone={status.tone}>{status.text}</span>
        </Words>
      ) : (
        <Words {...drag}>
          <h1 {...drag} {...tip(version && { title: name, lore: `Bamboo ${version}`, note: `Minecraft Java ${game}` })}>{name}</h1>
          <a href={status.href} data-tone={status.tone}>{status.text}</a>
        </Words>
      )}
      <Told role="status">{phase && phaseName(phase)}</Told>
      <Tools>
        {phone
          ? <IconButton size="small" icon="search" label={t("搜索", "Search")} onClick={openSearch} />
          : (
            <Finder type="button" onClick={openSearch} aria-keyshortcuts={isMac ? "Meta+K" : "Control+K"}>
              <Icon name="search" />
              <span>{t(FIND)}</span>
              <small>{SEARCH_KEYS}</small>
            </Finder>
          )}
        <Power phase={phase} phone={phone} />
        {isPanel && <UsersButton />}
        {children}
      </Tools>
      {!isPanel && !isMac && <WindowButtons />}
    </Bar>
  );
}
