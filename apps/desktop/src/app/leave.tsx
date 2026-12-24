import { useEffect, useLayoutEffect, useState } from "react";

import { type CloseQuestion, closeWindow, isMac, onCloseAsked, tellWindow } from "../api/desktop";
import { isPanel, logout } from "../api/panel";
import { t } from "../i18n";
import { usePhase } from "../state/server";
import { settings } from "../state/settings";
import { ask, Button, Dialog, HoldButton, toast } from "../ui";

function holdBack(event: BeforeUnloadEvent) {
  event.preventDefault();
}

/** 退出网页面板。服务器不受影响。 / Signs this browser out; the server keeps running. */
export function leavePanel() {
  const unsaved = Object.keys(settings.get().draft).length;
  void ask({
    title: t("退出面板？", "Sign out?"),
    note: [
      unsaved > 0 && t(`还有 ${unsaved} 项设置没保存，退出就没了。`, `${unsaved} unsaved settings will be lost.`),
      t("服务器接着开。下次进来要再输一次令牌。", "The server keeps running. Coming back needs the token."),
    ].filter(Boolean).join(" "),
    confirm: t("退出", "Sign out"),
    async run() {
      await logout();
      // 已经问过了，浏览器别再问一遍。 / Already confirmed; the browser must not ask again.
      window.removeEventListener("beforeunload", holdBack);
      window.location.reload();
    },
  });
}

/** 网页面板：有没保存的设置时，关标签页让浏览器拦一下。 */
export function KeepDraft() {
  const dirty = settings.useUnsaved() > 0;
  useEffect(() => {
    if (!dirty) return;
    window.addEventListener("beforeunload", holdBack);
    return () => window.removeEventListener("beforeunload", holdBack);
  }, [dirty]);
  return null;
}

/**
 * 桌面窗口关掉时后端来问的那两句。什么时候问、关了会怎样见 `api/desktop.ts`。
 *
 * The two questions the backend asks when the desktop window closes.
 */
export function CloseAsk() {
  const phase = usePhase();
  const unsaved = settings.useUnsaved();
  const dirty = unsaved > 0;
  const running = phase === "running";
  const [asking, setAsking] = useState<CloseQuestion | null>(null);
  const [leaving, setLeaving] = useState(false);

  // 弹着的时候服务器换了一步，问的就不是一回事了，收起来重新问。 / The question no longer fits.
  useLayoutEffect(() => setAsking(null), [phase, dirty]);
  useEffect(() => {
    const listening = onCloseAsked(setAsking);
    return () => void listening.then((stop) => stop());
  }, []);
  // 上面那个先登记，后端收到这句时已经在听了；换语言会整页重建，也会再说一次。
  useEffect(() => void tellWindow(dirty).catch(() => {}), [dirty]);

  if (leaving) {
    return (
      <Dialog busy title={t("正在退出…", "Quitting…")} note={t("世界存好以后窗口会自己关。", "The window closes once the world is saved.")} onClose={() => {}} />
    );
  }
  if (!asking) return null;
  const shut = () => setAsking(null);
  const go = async (how: CloseQuestion) => {
    if (how === "leave") setLeaving(true);
    try {
      await closeWindow(how);
      shut();
    } catch (error) {
      toast.bad(error);
    } finally {
      // 停服由后端做，成了就退出，回不到这里。 / On success the process is gone by now.
      setLeaving(false);
    }
  };
  if (asking === "away") {
    return (
      <Dialog
        title={t("关掉窗口，服务器接着开", "The server stays on")}
        note={isMac
          ? t("窗口只是收起来，玩家照常玩，以后不再提醒。要再打开或者停服，点屏幕顶上菜单栏里的竹子。", "The window is only put away and players keep playing. You will not be asked again. To come back or stop the server, click the bamboo in the menu bar.")
          : t("窗口只是收起来，玩家照常玩，以后不再提醒。要再打开或者停服，点任务栏角落里的竹子。", "The window is only put away and players keep playing. You will not be asked again. To come back or stop the server, click the bamboo in the system tray.")}
        onClose={shut}
        actions={
          <>
            <HoldButton onDone={() => go("leave")}>{t("按住停服并退出", "Hold to stop and quit")}</HoldButton>
            <Button tone="bamboo" data-autofocus onClick={() => void go("away")}>{t("收起窗口", "Put it away")}</Button>
          </>
        }
      />
    );
  }
  if (phase === "starting" || phase === "stopping" || phase === "restarting") {
    return (
      <Dialog
        title={phase === "stopping" ? t("正在存盘停服", "Saving and stopping") : t("服务器正在开", "The server is starting")}
        note={t("等这一步做完再关窗口。", "Close the window once this is done.")}
        onClose={shut}
        actions={<Button onClick={shut}>{t("知道了", "All right")}</Button>}
      />
    );
  }
  return (
    <Dialog
      title={running ? t("停服并关掉窗口？", "Stop the server and close?") : t("关掉窗口？", "Close the window?")}
      note={[
        running && t("在玩的人会断开。世界存好以后窗口才关。", "Players will be disconnected. The window closes once the world is saved."),
        dirty && t(`还有 ${unsaved} 项设置没保存，关了就没了。`, `${unsaved} unsaved settings will be lost.`),
      ].filter(Boolean).join(" ")}
      onClose={shut}
      actions={
        <>
          <Button onClick={shut}>{dirty ? t("接着改", "Keep editing") : t("取消", "Cancel")}</Button>
          <HoldButton onDone={() => go("leave")}>{running ? t("按住停服并关闭", "Hold to stop and close") : t("按住放弃并关闭", "Hold to discard and close")}</HoldButton>
        </>
      }
    />
  );
}

/** 关窗、关标签页时别丢东西。 */
export const LeaveGuard = isPanel ? KeepDraft : CloseAsk;
