import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

import { getRosters, type RosterChange, type Rosters } from "../api/bamboo";
import { link } from "../api/panel";
import { useServer } from "./ServerContext";
import { errorText, toastStore } from "./toastStore";

/**
 * 按 UUID 加人最准，可是很久没来的人后端可能只认得名字。这时按名字再加一次，再看加进去的是不是同一个人：
 * 正版玩家改过名的话，旧名字可能已经是别人的了。
 *
 * Adds by UUID, then by name for someone the backend has forgotten, and checks it was the same person.
 */
async function put(next: RosterChange, name: string) {
  if (!("add" in next) || !next.add || !next.id || next.list === "ipBans") return getRosters(next);
  const { list, id } = next;
  try {
    return await getRosters(next);
  } catch (reason) {
    const before = new Set((await getRosters())[list].map((entry) => entry.id));
    let after: Rosters;
    try {
      after = await getRosters({ ...next, id: undefined, name });
    } catch {
      throw reason;
    }
    if (after[list].some((entry) => entry.id === id)) return after;
    for (const entry of after[list].filter((each) => !before.has(each.id))) await getRosters({ list, add: false, id: entry.id });
    throw new Error(`「${name}」这个名字现在是别人的了。`);
  }
}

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
      const latest = await put(next, done.body);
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
