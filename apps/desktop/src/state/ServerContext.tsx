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
  mergePerformancePreset,
  onPlayersChanged,
  onStateChanged,
  performancePresets,
  type PerformancePreset,
  type PerformancePresets,
  type PlayerView,
  saveSettings,
  sendCommand,
  type ServerSettings,
  type ServerSnapshot,
  startServer,
  stopServer,
} from "../api/bamboo";
import { errorText, toastStore } from "./toastStore";

/** 服务器现在处在哪一步。`starting` / `stopping` 期间启动、停止的请求还没返回。 */
export type ServerPhase = "stopped" | "starting" | "running" | "stopping";

interface ServerContextValue {
  snapshot: ServerSnapshot | null;
  settings: ServerSettings | null;
  /** 出厂设置，设置页用它显示每一项的默认值。 */
  defaults: ServerSettings | null;
  /** 一键性能模式的推荐值和精确模式的值。 */
  presets: PerformancePresets | null;
  phase: ServerPhase;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  /** 优雅停止还没结束时再停一次：不等存盘，强制退出。 */
  forceStop: () => Promise<void>;
  /** 向服务器控制台发一行命令，成功返回 true；失败会弹提示。 */
  runCommand: (command: string) => Promise<boolean>;
  updateSettings: (settings: ServerSettings) => Promise<void>;
  /** 以已保存的设置为基准套用一键预设并保存，返回保存后的完整设置。 */
  applyPerformancePreset: (preset: PerformancePreset) => Promise<ServerSettings>;
}

const ServerContext = createContext<ServerContextValue | null>(null);

const reportError = (title: string) => (reason: unknown) =>
  toastStore.push({ kind: "error", title, body: errorText(reason), icon: "warning" });

/** 玩家名单变了：进来的、离开的各弹一条提示。一次变太多（比如刚连上）就不弹。 */
function announce(before: PlayerView[], after: PlayerView[]) {
  const joined = after.filter((player) => before.every((old) => old.uuid !== player.uuid));
  const left = before.filter((player) => after.every((now) => now.uuid !== player.uuid));
  if (joined.length + left.length > 3) {
    return;
  }
  for (const player of joined) {
    toastStore.push({ kind: "success", title: `${player.name} 加入了游戏`, avatar: player.uuid });
  }
  for (const player of left) {
    toastStore.push({ kind: "info", title: `${player.name} 退出了游戏`, avatar: player.uuid });
  }
}

export function ServerProvider({ children }: { children: ReactNode }) {
  const [snapshot, setSnapshot] = useState<ServerSnapshot | null>(null);
  const [settings, setSettings] = useState<ServerSettings | null>(null);
  const [defaults, setDefaults] = useState<ServerSettings | null>(null);
  const [presets, setPresets] = useState<PerformancePresets | null>(null);
  const [pending, setPending] = useState<"start" | "stop" | null>(null);
  const playersRef = useRef<PlayerView[] | null>(null);
  const runningRef = useRef<boolean | null>(null);

  /**
   * 收下一份新状态。启动、停止的返回值和后端推来的事件都走这里，谁先到谁弹提示，
   * 服务器自己结束（比如在控制台输了 stop）也一样会提示。
   */
  const accept = useCallback((value: ServerSnapshot) => {
    const before = runningRef.current;
    runningRef.current = value.running;
    playersRef.current = value.running ? value.players : null;
    setSnapshot(value);
    if (before === null || before === value.running) {
      return;
    }
    toastStore.push(
      value.running
        ? {
            kind: "success",
            title: "服务器已启动",
            body: value.address ? `正在监听 ${value.address}` : undefined,
            icon: "grass",
          }
        : { kind: "info", title: "服务器已停止", icon: "grass" },
    );
  }, []);

  useEffect(() => {
    let disposed = false;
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

    getSnapshot()
      .then((value) => !disposed && accept(value))
      .catch(reportError("读取服务器状态失败"));
    loadSettings()
      .then((value) => !disposed && setSettings(value))
      .catch(reportError("读取设置失败"));
    defaultSettings()
      .then((value) => !disposed && setDefaults(value))
      .catch(reportError("读取默认设置失败"));
    performancePresets()
      .then((value) => !disposed && setPresets(value))
      .catch(reportError("读取性能预设失败"));

    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => void unlisten.then((stop) => stop()));
    };
  }, [accept]);

  const start = useCallback(async () => {
    if (!settings) {
      return;
    }
    setPending("start");
    toastStore.clearErrors();
    try {
      accept(await startServer(settings));
    } catch (reason) {
      reportError("启动失败")(reason);
    } finally {
      setPending(null);
    }
  }, [settings, accept]);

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
    await saveSettings(next);
    setSettings(next);
  }, []);

  /**
   * 以上次保存的设置为基准合并预设，界面草稿里其它未保存的修改不参与。
   * Merge a preset on top of the last saved settings; other unsaved draft
   * edits are deliberately left out.
   */
  const applyPerformancePreset = useCallback(
    async (preset: PerformancePreset) => {
      if (!settings) {
        throw new Error("设置还没有加载完");
      }
      const merged = await mergePerformancePreset(settings, preset);
      await updateSettings(merged);
      return merged;
    },
    [settings, updateSettings],
  );

  const running = snapshot?.running ?? false;
  const phase: ServerPhase =
    pending === "start" ? "starting" : pending === "stop" ? "stopping" : running ? "running" : "stopped";

  const value = useMemo(
    () => ({
      snapshot,
      settings,
      defaults,
      presets,
      phase,
      start,
      stop,
      forceStop,
      runCommand,
      updateSettings,
      applyPerformancePreset,
    }),
    [
      snapshot,
      settings,
      defaults,
      presets,
      phase,
      start,
      stop,
      forceStop,
      runCommand,
      updateSettings,
      applyPerformancePreset,
    ],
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
