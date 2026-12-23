import { getCurrentWindow } from "@tauri-apps/api/window";
import { useLayoutEffect, useRef, useState } from "react";
import styled from "styled-components";

import { isPanel, logout } from "../../api/panel";
import type { ServerPhase } from "../../state/ServerContext";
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

/** A browser tab never owns the server. The desktop window owns the whole process. */
export function useExitGuard(phase: ServerPhase) {
  const { unsaved } = useSettingsDraft();
  const dirty = unsaved > 0;
  const desktopPhase = isPanel ? "stopped" : phase;
  const running = desktopPhase === "running";
  const busy = desktopPhase === "starting" || desktopPhase === "stopping";
  const guarded = dirty || running || busy;
  const [asking, setAsking] = useState(false);
  const [closing, setClosing] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const leaving = useRef(false);
  const unwatch = useRef<() => Promise<void>>(async () => {});

  useLayoutEffect(() => {
    // Never turn a wait notice into a different confirmation under the pointer.
    setAsking(false);
  }, [desktopPhase, dirty]);

  useLayoutEffect(() => {
    if (!guarded || leaving.current) return;
    if (isPanel) {
      window.addEventListener("beforeunload", beforeUnload);
      return () => window.removeEventListener("beforeunload", beforeUnload);
    }

    // Tauri's listener is async. Serialize replacement with the previous unlisten
    // so StrictMode and rapid edit/undo cycles cannot leave duplicate handlers.
    let disposed = false;
    const registration = unwatch.current().then(() => {
      if (disposed) return;
      return getCurrentWindow().onCloseRequested(event => {
        event.preventDefault();
        if (!disposed && !leaving.current && !document.querySelector('[role="dialog"]')) {
          setAsking(true);
        }
      });
    }).catch(error => {
      if (!disposed) report("系统关闭提醒未启用，请使用标题栏关闭", error);
    });
    let cleanup: Promise<void> | undefined;
    const release = () => {
      disposed = true;
      return cleanup ??= registration.then(stop => stop?.());
    };
    unwatch.current = release;
    return () => { void release().catch(error => report("解除关闭提醒失败", error)); };
  }, [guarded, attempt]);

  const exit = async () => {
    if (leaving.current || busy) return;
    leaving.current = true;
    if (running) setClosing(true);
    try {
      if (isPanel) {
        await logout();
        // Do not prompt a second time after explicit confirmation.
        window.removeEventListener("beforeunload", beforeUnload);
        window.location.reload();
      } else {
        // The native close path owns graceful shutdown. Never send stop_server
        // here: a second stop while saving can be interpreted as a force quit.
        await unwatch.current();
        await getCurrentWindow().close();
      }
    } catch (error) {
      leaving.current = false;
      setClosing(false);
      setAsking(false);
      setAttempt(n => n + 1);
      report(dirty ? "退出失败，修改仍保留" : "关闭失败", error);
    }
  };
  const cancel = () => {
    if (!leaving.current) setAsking(false);
  };
  const confirmLabel = isPanel ? "放弃并退出" : running ? "停服存盘并关闭" : "放弃并关闭";
  return {
    requestExit: () => {
      if (leaving.current) return;
      if (guarded) setAsking(true);
      else void exit();
    },
    confirmation: (closing || (asking && guarded)) && (
      <Modal labelledBy="exit-title" onClose={cancel}>
        <Confirmation>
          {closing ? (
            <>
              <h2 id="exit-title">正在停服存盘…</h2>
              <p role="status">存盘完成后，应用会自动退出。</p>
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
              {dirty && <p>还有 {unsaved} 项设置未保存。退出后这些修改会丢失。</p>}
              {isPanel && <p>这个浏览器要重新输入令牌才能再进来。服务器不会停。</p>}
              <footer>
                <Button type="button" onClick={cancel}>{dirty ? "继续编辑" : "取消"}</Button>
                <Button type="button" $variant="redstone" onClick={() => void exit()}>{confirmLabel}</Button>
              </footer>
            </>
          )}
        </Confirmation>
      </Modal>
    ),
  };
}
