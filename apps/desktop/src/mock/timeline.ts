import type { TimelineEvent, TimelineKind, Who } from "../api";
import { demoLag } from "./lag";
import { emit, HOUR, MINUTE, NAMES, params, refuse, uuidOf } from "./stage";

type Bare = TimelineEvent extends infer E ? (E extends TimelineEvent ? Omit<E, "id" | "atMs"> : never) : never;

let nextId = 1;
/** 旧的在前。 */
const events: TimelineEvent[] = [];
const add = (event: Bare, atMs: number) => {
  const full = { ...event, id: nextId++, atMs } as TimelineEvent;
  events.push(full);
  return full;
};
export function remember(event: Bare) {
  emit("bamboo://event", add(event, Date.now()));
}
export const eventsOf = (uuid: string) =>
  events.filter((event) => "uuid" in event && event.uuid === uuid).reverse();

/** 这两天的事，每一种至少有一条。 / Two days of events with at least one of each kind. */
function seed() {
  const now = Date.now();
  const app: Who = { kind: "app" };
  const player = (name: string) => ({ uuid: uuidOf(name), name });
  const zhuzi: Who = { kind: "player", ...player("Zhuzi") };
  const past: [hoursAgo: number, event: Bare][] = [
    [52, { kind: "crashed", lastAliveMs: now - 52 * HOUR, reason: "watchdog", report: "crash-2026-12-22_03.12.44-server.txt", online: ["Kelp_Forest"] }],
    [51.8, { kind: "started", tookMs: 940, by: app }],
    [47, { kind: "plugin", by: app, plugin: "greeter", what: "installed", detail: "0.1.0" }],
    [46, { kind: "plugin", by: app, plugin: "economy", what: "updated", detail: "3.1.0 → 3.2.1" }],
    [45.5, { kind: "plugin", by: { kind: "auto" }, plugin: "shops", what: "failed", detail: "on_enable panicked" }],
    [40, { kind: "restored", name: "bamboo-1766000000000-0f3c.zip", keptAs: "world-before-restore-20261222-140512", by: app }],
    [30, { kind: "islandDead", dim: "minecraft:the_nether", x: -120, z: 55, players: ["Lapis_Lin"], report: "island-2026-12-19_21.05.10.txt" }],
    [28, { kind: "changed", by: zhuzi, area: "rule", what: "minecraft:keep_inventory", from: "false", to: "true" }],
    [27, { kind: "changed", by: { kind: "panel" }, area: "settings", what: "viewDistance", from: "12", to: "10" }],
    [26, { kind: "roster", by: zhuzi, list: "bans", add: true, name: "Griefer99" }],
    [25, { kind: "stopped", by: { kind: "system" }, ranMs: 26 * HOUR }],
    [16, { kind: "started", tookMs: 610, by: app }],
    [15, { kind: "backup", ok: false, auto: true, name: null, bytes: 0, error: { zh: "磁盘满了", en: "The disk is full" } }],
    [9, { kind: "backup", ok: true, auto: true, name: "bamboo-1766500000000-91ab.zip", bytes: 1.19e9, error: null }],
    [7, { kind: "stopped", by: zhuzi, ranMs: 9 * HOUR }],
    [3.4, { kind: "started", tookMs: 1380, by: app }],
    ...NAMES.slice(0, 9).map((name, i): [number, Bare] => [
      3.2 - i * 0.3, { kind: "joined", ...player(name), first: name === "SkyBridge" },
    ]),
    [2.6, { kind: "joined", ...player("Tuna_Can"), first: false }],
    [2.1, { kind: "left", ...player("Tuna_Can"), stayedMs: 31 * MINUTE, reason: "timeout", detail: null }],
    [2, { kind: "refused", ...player("Fox_1998"), reason: "whitelist", detail: null, times: 3 }],
    [1.9, { kind: "refused", uuid: null, name: null, reason: "version", detail: "769" }],
    [1.4, { kind: "said", by: app, text: "今晚九点修下界门，大家先别进去" }],
    [1.2, { kind: "hitch", ms: 412, place: { kind: "process" } }],
    [0.9, { kind: "backup", ok: true, auto: true, name: "bamboo-1766540000000-77c2.zip", bytes: 1.21e9, error: null }],
    [0.5, { kind: "changed", by: zhuzi, area: "world", what: "weather", from: "rain", to: "clear" }],
  ];
  const lagPast = demoLag("past", now).last!;
  past.push([0.35, {
    kind: "lag", endedAtMs: now - 0.31 * HOUR, place: lagPast.place, cause: { kind: "generating", chunks: 84 }, spot: null, worstMs: 96,
  }]);
  const before = params.state === "running" ? 0 : params.problem ? 7.2 : 3.5;
  past
    .filter(([hours]) => hours > before)
    .sort(([a], [b]) => b - a)
    .forEach(([hours, event]) => add(event, now - hours * HOUR));
  if (params.problem) {
    const reason = ({ failed: "error", killed: "killed", unsaved: "unsaved" } as const)[params.problem as "failed"];
    const at = now - 7 * HOUR;
    add({ kind: "crashed", lastAliveMs: at, reason, report: reason === "error" ? "crash-2026-12-22_03.12.44-server.txt" : null, online: ["Zhuzi", "PandaRoll"] }, at);
  }
  const scene = demoLag(params.lag ?? null, now).now;
  if (params.state === "running" && scene) {
    add({ kind: "lag", endedAtMs: null, place: scene.place, cause: scene.causes[0], spot: scene.spots[0] ?? null, worstMs: 143 }, scene.sinceMs);
  }
}
if (!params.first) seed();

export const timeline = {
  timeline({ before, limit, kinds }: { before: number | null; limit: number; kinds: TimelineKind[] | null }) {
    if (limit < 1) throw refuse("要几条写得不对。", "That is not a number of entries.");
    const found = events.filter((event) => (before === null || event.id < before) && (!kinds || kinds.includes(event.kind)));
    return { events: found.slice(-limit).reverse(), more: found.length > limit };
  },
};
