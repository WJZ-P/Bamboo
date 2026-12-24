import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  defaultSettings,
  getSnapshot,
  loadSettings,
  onPlayersChanged,
  onStateChanged,
  type PlayerView,
  saveSettings,
  sendCommand,
  type ServerSettings,
  type ServerSnapshot,
  type SettingsResult,
  startServer,
  restartServer,
  stopServer,
} from "../api/bamboo";
import { shownAddress } from "../lib/address";
import { errorText, toastStore } from "./toastStore";

/** 服务器现在处在哪一步。`starting` / `stopping` 期间启动、停止的请求还没返回。 */
export type ServerPhase = "stopped" | "starting" | "running" | "stopping";

interface ServerContextValue {
  snapshot: ServerSnapshot | null;
  settings: ServerSettings | null;
  /** 出厂设置，设置页用它显示每一项的默认值。 */
  defaults: ServerSettings | null;
  phase: ServerPhase;
  loadError: string | null;
  retry: () => void;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  /** 运行期间保存过设置，要重启服务器才用得上。 */
  outdated: boolean;
  /** 优雅停止再启动。停服失败时不接着启动。 */
  restart: () => Promise<void>;
  /** 优雅停止还没结束时再停一次：不等存盘，强制退出。 */
  forceStop: () => Promise<void>;
  /** 向服务器控制台发一行命令，成功返回 true；失败会弹提示。 */
  runCommand: (command: string) => Promise<boolean>;
  updateSettings: (settings: ServerSettings) => Promise<SettingsResult>;
  adoptSettings: (settings: ServerSettings) => void;
}

const ServerContext = createContext<ServerContextValue | null>(null);

const reportError = (title: string) => (reason: unknown) =>
  toastStore.push({ kind: "error", title, body: errorText(reason), icon: "warning" });

/** 开不了服多半要改设置，提示里带上去设置页的按钮。 */
const reportLaunchError = (title: string, reason: unknown) =>
  toastStore.push({
    kind: "error",
    title,
    body: errorText(reason),
    icon: "warning",
    action: { page: "settings", label: "检查设置" },
  });

/** 上一次停得不正常时弹的提示。 */
const PROBLEMS = {
  unsaved: {
    title: "有东西没存进盘里",
    body: "服务器停下了，但有的改动没有存上，或者存档里有读不了的区块。先看控制台里的红字，弄清楚再启动。",
  },
  failed: {
    title: "服务器出错停了",
    body: "不是你按的停止。控制台里的红字写着原因。",
  },
};

/** 玩家名单变了：进来的、离开的各弹一条提示。一次变太多（比如刚连上）就不弹。 */
function announce(before: PlayerView[], after: PlayerView[]) {
  const joined = after.filter((player) => before.every((old) => old.uuid !== player.uuid));
  const left = before.filter((player) => after.every((now) => now.uuid !== player.uuid));
  if (joined.length + left.length > 3) {
    return;
  }
  for (const player of joined) {
    toastStore.push({ kind: "success", title: `${player.name} 加入了游戏`, avatar: player.uuid, roster: true });
  }
  for (const player of left) {
    toastStore.push({ kind: "info", title: `${player.name} 退出了游戏`, avatar: player.uuid, roster: true });
  }
}

export function ServerProvider({ children }: { children: ReactNode }) {
  const [snapshot, setSnapshot] = useState<ServerSnapshot | null>(null);
  const [settings, setSettings] = useState<ServerSettings | null>(null);
  const [defaults, setDefaults] = useState<ServerSettings | null>(null);
  const [pending, setPending] = useState<"start" | "stop" | null>(null);
  const [outdated, setOutdated] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const retry = useCallback(() => {
    setLoadError(null);
    setAttempt((value) => value + 1);
  }, []);
  const playersRef = useRef<PlayerView[] | null>(null);
  const runningRef = useRef<boolean | null>(null);
  const problemRef = useRef<ServerSnapshot["problem"]>(null);
  const restartingRef = useRef(false);

  /**
   * 收下一份新状态。启动、停止的返回值和后端推来的事件都走这里，谁先到谁弹提示，
   * 服务器自己结束（比如在控制台输了 stop）也一样会提示。
   */
  const accept = useCallback((value: ServerSnapshot) => {
    const before = runningRef.current;
    runningRef.current = value.running;
    playersRef.current = value.running ? value.players : null;
    setSnapshot(value);
    const problem = value.problem !== problemRef.current ? value.problem : null;
    problemRef.current = value.problem;
    if (problem) {
      toastStore.push({
        kind: "error",
        ...PROBLEMS[problem],
        icon: "warning",
        action: { page: "console", label: "看控制台" },
      });
    }
    if (before === null || before === value.running) {
      return;
    }
    setOutdated(false);
    // 重启中途停下的那一刻不算“已停止”，接着就开服。
    if (restartingRef.current && !value.running) {
      setPending("start");
      return;
    }
    if (problem && !value.running) return;
    toastStore.push(
      value.running
        ? {
            kind: "success",
            title: "服务器已启动",
            body: value.address ? `${value.lanAddress ? "局域网" : "连接"}地址 ${shownAddress(value)}` : undefined,
            icon: "grass",
          }
        : { kind: "info", title: "服务器已停止", icon: "grass" },
    );
  }, []);

  useEffect(() => {
    const unlisteners = [
      onStateChanged(accept),
      onPlayersChanged((players) => {
        if (playersRef.current) {
          announce(playersRef.current, players);
        }
        playersRef.current = players;
        setSnapshot((current) => (current ? { ...current, players } : current));
      }),
    ];

    return () => {
      unlisteners.forEach((unlisten) => void unlisten.then((stop) => stop()));
    };
  }, [accept]);

  useEffect(() => {
    let disposed = false;
    const failed = (reason: unknown) => {
      if (!disposed) setLoadError(errorText(reason));
    };
    if (runningRef.current === null) {
      getSnapshot()
        .then((value) => {
          if (!disposed && runningRef.current === null) accept(value);
        })
        .catch(failed);
    }
    loadSettings()
      .then((value) => !disposed && setSettings((current) => current ?? value))
      .catch(failed);
    defaultSettings()
      .then((value) => !disposed && setDefaults(value))
      .catch(failed);
    return () => {
      disposed = true;
    };
  }, [accept, attempt]);

  const launch = useCallback(async () => {
    if (!settings) {
      return;
    }
    setPending("start");
    try {
      accept(await startServer(settings));
    } catch (reason) {
      reportLaunchError("启动失败", reason);
    } finally {
      setPending(null);
    }
  }, [settings, accept]);

  const start = useCallback(() => {
    toastStore.clearErrors();
    return launch();
  }, [launch]);

  const stop = useCallback(async () => {
    setPending("stop");
    toastStore.clearErrors();
    try {
      accept(await stopServer());
    } catch (reason) {
      reportError("停止失败")(reason);
    } finally {
      setPending(null);
    }
  }, [accept]);

  const restart = useCallback(async () => {
    // 没读到设置就开不回来，别先把它停了。
    if (!settings) return;
    toastStore.clearErrors();
    restartingRef.current = true;
    setPending("stop");
    try {
      accept(await restartServer(settings));
    } catch (reason) {
      reportLaunchError("重启失败", reason);
    } finally {
      restartingRef.current = false;
      setPending(null);
    }
  }, [settings, accept]);

  const forceStop = useCallback(async () => {
    try {
      accept(await stopServer());
    } catch (reason) {
      reportError("强制停止失败")(reason);
    }
  }, [accept]);

  const runCommand = useCallback(async (command: string) => {
    try {
      await sendCommand(command);
      return true;
    } catch (reason) {
      reportError("命令没有发出去")(reason);
      return false;
    }
  }, []);

  const updateSettings = useCallback(async (next: ServerSettings) => {
    if (!settings) throw new Error("请先读取服务器设置。");
    const result = await saveSettings(next, settings);
    if (result.saved) {
      setSettings(result.settings);
      // 日志级别跟着整个应用走，重启服务器不会换。
      const { logLevel: _, ...after } = result.settings;
      const { logLevel: __, ...before } = settings;
      if (runningRef.current && JSON.stringify(after) !== JSON.stringify(before)) setOutdated(true);
    }
    return result;
  }, [settings]);

  const running = snapshot?.running ?? false;
  const phase: ServerPhase =
    pending === "start" ? "starting" : pending === "stop" ? "stopping" : running ? "running" : "stopped";

  const value = useMemo(
    () => ({
      snapshot,
      settings,
      defaults,
      phase,
      loadError,
      retry,
      start,
      stop,
      outdated,
      restart,
      forceStop,
      runCommand,
      updateSettings,
      adoptSettings: setSettings,
    }),
    [snapshot, settings, defaults, phase, loadError, retry, start, stop, outdated, restart, forceStop, runCommand, updateSettings],
  );

  return <ServerContext.Provider value={value}>{children}</ServerContext.Provider>;
}

export function useServer() {
  const value = useContext(ServerContext);
  if (!value) {
    throw new Error("useServer 必须在 ServerProvider 内部使用");
  }
  return value;
}
