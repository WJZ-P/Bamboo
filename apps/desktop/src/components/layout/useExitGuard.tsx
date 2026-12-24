import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import styled from "styled-components";

import { type CloseQuestion, closeWindow, isMac, onCloseAsked, tellWindow } from "../../api/desktop";
import { isPanel, logout } from "../../api/panel";
import type { ServerPhase } from "../../state/ServerContext";
import { pluginDrafts } from "../../state/pluginDrafts";
import { useSettingsDraft } from "../../state/SettingsDraft";
import { errorText, toastStore } from "../../state/toastStore";
import { Button, Modal } from "../ui";

const Confirmation = styled.div`
  display: grid;
  gap: var(--inset);
  overflow-y: auto;
  h2 { font-size: ${({ theme }) => theme.font.title}; }
  footer { display: flex; justify-content: flex-end; flex-wrap: wrap; gap: var(--gap); }
`;

function beforeUnload(event: BeforeUnloadEvent) {
  event.preventDefault();
  event.returnValue = true;
}

function report(title: string, error: unknown) {
  toastStore.push({ kind: "error", title, body: errorText(error), icon: "warning" });
}

/**
 * A browser tab never owns the server. The desktop window shares its process, but closing only puts
 * the window away; the backend decides when to ask and what (see `api/desktop.ts`).
 */
export function useExitGuard(phase: ServerPhase) {
  const { unsaved: settings } = useSettingsDraft();
  const files = pluginDrafts.use((drafts) => Object.keys(drafts).length);
  const unsaved = settings + files;
  const dirty = unsaved > 0;
  const desktopPhase = isPanel ? "stopped" : phase;
  const running = desktopPhase === "running";
  const busy = desktopPhase === "starting" || desktopPhase === "stopping";
  const [asking, setAsking] = useState<CloseQuestion | null>(null);
  const [closing, setClosing] = useState(false);
  const leaving = useRef(false);

  useLayoutEffect(() => {
    // Never turn a wait notice into a different confirmation under the pointer.
    setAsking(null);
  }, [desktopPhase, dirty]);

  useEffect(() => {
    if (!isPanel || !dirty || leaving.current) return;
    window.addEventListener("beforeunload", beforeUnload);
    return () => window.removeEventListener("beforeunload", beforeUnload);
  }, [dirty]);

  useEffect(() => {
    if (isPanel) return;
    const listening = onCloseAsked((question) => {
      if (!leaving.current && !document.querySelector('[role="dialog"]')) setAsking(question);
    });
    return () => void listening.then((stop) => stop());
  }, []);
  // 上面那个先登记，后端收到这句时已经在听了。 / Runs after the listener above has registered.
  useEffect(() => {
    if (!isPanel) void tellWindow(dirty).catch(() => {});
  }, [dirty]);

  const exit = async (how: "away" | "leave") => {
    if (leaving.current) return;
    if (how === "away") {
      setAsking(null);
      await closeWindow("away").catch((error) => report("关闭失败", error));
      return;
    }
    leaving.current = true;
    if (!isPanel) setClosing(true);
    try {
      if (isPanel) {
        await logout();
        // Do not prompt a second time after explicit confirmation.
        window.removeEventListener("beforeunload", beforeUnload);
        window.location.reload();
      } else {
        // The backend stops and saves the server before it exits. Never send stop_server here: a
        // second stop while saving can be interpreted as a force quit.
        await closeWindow("leave");
      }
    } catch (error) {
      leaving.current = false;
      setClosing(false);
      setAsking(null);
      report(dirty ? "退出失败，修改仍保留" : "关闭失败", error);
    }
  };
  const cancel = () => {
    if (!leaving.current) setAsking(null);
  };
  const confirmLabel = isPanel ? "放弃并退出" : running ? "停服存盘并关闭" : "放弃并关闭";
  return {
    requestExit: () => {
      if (leaving.current) return;
      if (!isPanel) void getCurrentWindow().close();
      else if (dirty) setAsking("leave");
      else void exit("leave");
    },
    confirmation: (closing || asking) && (
      <Modal labelledBy="exit-title" onClose={cancel}>
        <Confirmation>
          {closing ? (
            <>
              <h2 id="exit-title">正在退出…</h2>
              <p role="status">服务器存好世界以后，应用会自动退出。</p>
            </>
          ) : asking === "away" ? (
            <>
              <h2 id="exit-title">关掉窗口，服务器接着开</h2>
              <p>
                窗口只是收起来，玩家照常玩。以后关窗口都是这样，不再提醒。要再打开窗口或者停服，点
                {isMac ? "屏幕顶上菜单栏" : "任务栏"}里的竹子图标。
              </p>
              <footer>
                <Button type="button" onClick={() => void exit("leave")}>停服并退出</Button>
                <Button type="button" $variant="bamboo" onClick={() => void exit("away")}>收起窗口</Button>
              </footer>
            </>
          ) : busy ? (
            <>
              <h2 id="exit-title">{desktopPhase === "starting" ? "服务器正在启动" : "服务器正在停服存盘"}</h2>
              <p>请等这一步完成后再关闭窗口。</p>
              <footer><Button type="button" onClick={cancel}>知道了</Button></footer>
            </>
          ) : (
            <>
              <h2 id="exit-title">
                {running ? "停止服务器并关闭窗口？" : isPanel ? "放弃修改并退出面板？" : "放弃修改并关闭窗口？"}
              </h2>
              {running && <p>在线玩家会断开连接。应用会等服务器保存世界并停止后再退出。</p>}
              {dirty && <p>还有 {unsaved} 处{files > 0 ? (settings > 0 ? "设置和插件配置" : "插件配置") : "设置"}没有保存。退出后这些修改会丢失。</p>}
              {isPanel && <p>这个浏览器要重新输入令牌才能再进来。服务器不会停。</p>}
              <footer>
                <Button type="button" onClick={cancel}>{dirty ? "继续编辑" : "取消"}</Button>
                <Button type="button" $variant="redstone" onClick={() => void exit("leave")}>{confirmLabel}</Button>
              </footer>
            </>
          )}
        </Confirmation>
      </Modal>
    ),
  };
}
