import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

import { getRosters, type RosterChange, type Rosters } from "../api/bamboo";
import { link } from "../api/panel";
import { useServer } from "./ServerContext";
import { errorText, toastStore } from "./toastStore";

/** 管理名单。`enabled` 时才去读；开服、停服、和面板重新连上之后重读一次。 */
export function useRosters(enabled: boolean) {
  const { phase, snapshot } = useServer();
  const [rosters, setRosters] = useState<Rosters | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const working = useRef(false);
  const turn = useRef(0);

  const load = useCallback(async () => {
    const mine = ++turn.current;
    setError("");
    try {
      const latest = await getRosters();
      if (mine === turn.current) setRosters(latest);
    } catch (reason) {
      if (mine === turn.current) setError(errorText(reason));
    }
  }, []);

  const settled = phase === "running" || phase === "stopped";
  const generation = snapshot?.startedAtMs;
  const connected = useSyncExternalStore(link.subscribe, link.getSnapshot);
  useEffect(() => {
    if (enabled && settled && connected) void load();
  }, [enabled, settled, generation, connected, load]);

  /** 改一条，成功返回 true。`done` 是成功时的提示。 */
  const change = useCallback(async (next: RosterChange, done: { title: string; body: string; avatar?: string }) => {
    if (working.current) return false;
    working.current = true;
    setBusy(true);
    try {
      const latest = await getRosters(next);
      turn.current += 1;
      setRosters(latest);
      setError("");
      toastStore.push({ kind: "success", ...done, icon: "head" });
      return true;
    } catch (reason) {
      toastStore.push({ kind: "error", title: "名单没有改", body: errorText(reason), icon: "warning" });
      return false;
    } finally {
      working.current = false;
      setBusy(false);
    }
  }, []);

  return { rosters, error, busy, live: phase === "running", load, change };
}

export type RosterControl = ReturnType<typeof useRosters>;
