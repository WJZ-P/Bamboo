import type { KnownPlayer, LivePlayerRow, PlayerAction, PlayerDetail, PlayerInfo, PlayersFrame, RosterChange, Rosters } from "../api";
import { log } from "./logs";
import { requireRunning, left as serverLeft, running } from "./server";
import { DIMS, type Site, siteAt, SLOW } from "./sites";
import { eventsOf, remember } from "./timeline";
import {
  DAY_MS, emit, HOUR, MINUTE, nameAt, NAMES, number, params, pick, quiet, refuse, seeded, sleep, uuidOf,
} from "./stage";

interface Person extends PlayerInfo {
  site: Site;
  dx: number;
  dz: number;
  health: number;
  food: number;
  level: number;
  ping: number;
}

let rev = Date.now();
let nextN = 1;
let people: Person[] = [];

export const crowd = (): readonly PlayerInfo[] => people;
export const peopleAt = (site: Site) => people.filter((person) => person.site === site);

function arrive(name: string, joinedAtMs: number, place = people.length): Person {
  const random = seeded(place * 7919 + 13);
  return {
    n: nextN++,
    uuid: uuidOf(name),
    name,
    mode: name === "Bao_Zi" ? "creative" : "survival",
    opLevel: name === "Zhuzi" ? 4 : name === "PandaRoll" ? 2 : 0,
    joinedAtMs,
    site: siteAt(place),
    dx: Math.round((random() - 0.5) * 90),
    dz: Math.round((random() - 0.5) * 90),
    health: random() < 0.6 ? 20 : 3 + Math.floor(random() * 17),
    food: 8 + Math.floor(random() * 13),
    level: Math.floor(random() * 46),
    ping: name === "SkyBridge" ? 412 : 14 + Math.floor(random() * 90),
  };
}

if (params.state === "running") {
  const count = Math.min(1000, Math.max(0, Math.floor(number("players", 9))));
  const random = seeded(5);
  people = Array.from({ length: count }, (_, i) => arrive(nameAt(i), Date.now() - 6 * MINUTE - random() * 3 * HOUR, i));
}

export const frame = (): PlayersFrame => ({
  rev,
  players: people.map(({ n, uuid, name, mode, opLevel, joinedAtMs }) => ({ n, uuid, name, mode, opLevel, joinedAtMs })),
});
function changed() {
  rev += 1;
  emit("bamboo://players", frame());
}

export function join(name = pick(NAMES.filter((each) => people.every((person) => person.name !== each)))) {
  if (!running() || !name) return;
  const first = !known.some((person) => person.name === name);
  people = [...people, arrive(name, Date.now())];
  log("INFO", "mc_bamboo_game::chat", `System chat: ${name} joined the game`);
  remember({ kind: "joined", uuid: uuidOf(name), name, first });
  changed();
}

export function leave(uuid = pick(people)?.uuid, reason: "quit" | "kicked" | "timeout" = "quit", detail: string | null = null) {
  const person = people.find((each) => each.uuid === uuid);
  if (!person) return;
  people = people.filter((each) => each !== person);
  log("INFO", "mc_bamboo_game::chat", `System chat: ${person.name} left the game`);
  remember({ kind: "left", uuid: person.uuid, name: person.name, stayedMs: Date.now() - person.joinedAtMs, reason, detail });
  changed();
  serverLeft();
}
/** 关服：全走。 */
export function empty() {
  people = [];
  changed();
}

/** 把一个人挪到地图上的一处，算在那个维度的头一个岛里。 / Puts someone anywhere on the map. */
export function moveTo(uuid: string, dim: string, x: number, z: number) {
  const person = people.find((each) => each.uuid === uuid);
  if (!person) return;
  person.site = [0, 5, 8, 9].map(siteAt).find((site) => site.dim === dim) ?? person.site;
  person.dx = x - Math.round(person.site.x);
  person.dz = z - Math.round(person.site.z);
}

/** 每秒走几步、掉点血。 */
export function step() {
  if (quiet) return;
  for (const person of people) {
    if (Math.random() < 0.5) continue;
    person.dx = Math.max(-60, Math.min(60, person.dx + Math.round((Math.random() - 0.5) * 9)));
    person.dz = Math.max(-60, Math.min(60, person.dz + Math.round((Math.random() - 0.5) * 9)));
    if (Math.random() < 0.08) person.health = Math.max(1, person.health - 1 - Math.floor(Math.random() * 4));
    else if (person.health < 20) person.health += 1;
    person.ping = Math.max(8, person.ping + Math.round((Math.random() - 0.5) * 8));
  }
}

const placeOf = ({ site, dx, dz }: Person) => ({
  dim: site.dim, x: Math.round(site.x) + dx + 0.5, y: site.y, z: Math.round(site.z) + dz + 0.5,
});

export const rows = (): LivePlayerRow[] =>
  people.map((person) => {
    const { x, y, z } = placeOf(person);
    const { n, health, food, level, ping, site } = person;
    if (params.blind && site.id === SLOW) {
      return [n, DIMS.indexOf(site.dim), Math.floor(x / 16) * 16 + 8, null, Math.floor(z / 16) * 16 + 8, null, null, null, null, ping, site.id, 0];
    }
    return [n, DIMS.indexOf(site.dim), x, y, z, health, 20, food, level, ping, site.id, person.name === "Mooncake" ? 1 : 0];
  });
export const listRev = () => rev;
/** 每个维度几个人。 */
export const peopleAtDim = (dim: string) => people.filter(({ site }) => site.dim === dim).length;

// ---------------------------------------------------------------- 来过的人

interface Known {
  name: string;
  lastSeenMs: number | null;
}
const visitors = [
  "Steve", "Alex", "Old_Friend", "Griefer99", "Spammer", "Helper", "Notch_Fan", "BlueWool", "Tuna_Can", "CactusHug",
  "LavaLamp", "Pickle_Rick", "Birch_Boy", "SnowGolem", "Turtle_Egg", "Bee_Keeper",
];
const known: Known[] = params.first
  ? []
  : [...NAMES, ...visitors, ...Array.from({ length: Number(params.players) > 100 ? 1200 : 20 }, (_, i) => `Guest_${i + 1}`)].map(
      (name, i) => ({ name, lastSeenMs: Date.now() - (0.6 + i * 0.7) * 5 * HOUR }),
    );

const who = (name: string) => ({ id: uuidOf(name), name });
const lists: Rosters = params.first
  ? { whitelistOn: false, operators: [], whitelist: [], bans: [], ipBans: [] }
  : {
      whitelistOn: false,
      operators: [{ ...who("Zhuzi"), level: 4 }, { ...who("PandaRoll"), level: 2 }, { ...who("Helper"), level: 2 }],
      whitelist: ["Steve", "Alex", "Old_Friend", "Zhuzi"].map(who),
      bans: [
        { ...who("Griefer99"), reason: "拆别人的房子", expiresAtMs: null, source: "Zhuzi" },
        { ...who("Spammer"), reason: null, expiresAtMs: Date.now() + DAY_MS * 3, source: "Server" },
      ],
      ipBans: [{ ip: "203.0.113.7", reason: "机器人", expiresAtMs: null, source: "Server" }],
    };
export const whitelistOn = (on: boolean) => {
  lists.whitelistOn = on;
};

function about({ name, lastSeenMs }: Known): KnownPlayer {
  const uuid = uuidOf(name);
  const online = people.find((person) => person.uuid === uuid);
  return {
    uuid,
    name,
    online: Boolean(online),
    lastSeenMs: online ? Date.now() : lastSeenMs,
    firstSeenMs: lastSeenMs && name.length % 3 ? lastSeenMs - DAY_MS * (3 + (name.length % 40)) : null,
    opLevel: lists.operators.find((each) => each.id === uuid)?.level ?? 0,
    whitelisted: lists.whitelist.some((each) => each.id === uuid),
    banned: lists.bans.some((each) => each.id === uuid),
  };
}
export const everyone = () => {
  const names = new Set(people.map((person) => person.name));
  return [
    ...people.map(({ name, joinedAtMs }) => about({ name, lastSeenMs: joinedAtMs })),
    ...known.filter(({ name }) => !names.has(name)).map(about),
  ];
};

function detail(uuid: string): PlayerDetail {
  const player = everyone().find((each) => each.uuid === uuid);
  if (!player) throw refuse("没有这个人的存档。", "There is no save of this player.");
  const random = seeded(Number.parseInt(uuid.slice(0, 7), 16));
  const online = people.find((person) => person.uuid === uuid);
  const ban = lists.bans.find((each) => each.id === uuid);
  return {
    ...player,
    playedMs: Math.round((1 + random() * 90) * HOUR),
    deaths: Math.floor(random() * 40),
    mobKills: Math.floor(random() * 2400),
    playerKills: Math.floor(random() * 4),
    advancements: { done: Math.floor(random() * 90), total: 125 },
    lastPlace: online ? placeOf(online) : { dim: DIMS[0], x: Math.round((random() - 0.5) * 900) + 0.5, y: 68, z: 211.5 },
    respawn: random() < 0.8 ? { dim: DIMS[0], x: -31, y: 71, z: 40 } : null,
    ban: ban ? { reason: ban.reason, expiresAtMs: ban.expiresAtMs, source: ban.source } : null,
    recent: eventsOf(uuid).slice(0, 10),
  };
}

async function change(edit: RosterChange | null): Promise<Rosters> {
  if (!edit) return structuredClone(lists);
  if (!running()) {
    throw refuse("服务器没有在运行，启动之后才能改名单。", "The server is not running. Start it to change the lists.");
  }
  await sleep(120);
  if ("enabled" in edit) {
    lists.whitelistOn = edit.enabled;
    return structuredClone(lists);
  }
  const { list, add } = edit;
  const name = edit.name ?? edit.ip ?? everyone().find((each) => each.uuid === edit.id)?.name ?? "";
  if (name === "Nobody") {
    throw refuse(
      "找不到叫「Nobody」的正版玩家。请检查拼写；拼写没错的话，可能是现在连不上 Mojang。",
      'There is no player called "Nobody". Check the spelling; if it is right, Mojang may be out of reach.',
    );
  }
  const ban = { reason: edit.reason ?? null, expiresAtMs: edit.untilMs ?? null, source: "Server" };
  if (list === "ipBans") {
    lists.ipBans = lists.ipBans.filter((each) => each.ip !== edit.ip);
    if (add && edit.ip) lists.ipBans.push({ ip: edit.ip, ...ban });
  } else {
    const entry = { id: edit.id ?? uuidOf(name), name };
    const others = <T extends { id: string }>(all: T[]) => all.filter((each) => each.id !== entry.id);
    if (list === "operators") lists.operators = [...others(lists.operators), ...(add ? [{ ...entry, level: 4 }] : [])];
    else if (list === "whitelist") lists.whitelist = [...others(lists.whitelist), ...(add ? [entry] : [])];
    else lists.bans = [...others(lists.bans), ...(add ? [{ ...entry, ...ban }] : [])];
    if (list === "bans" && add) leave(entry.id, "kicked", ban.reason);
    if (list === "operators") {
      people = people.map((person) => (person.uuid === entry.id ? { ...person, opLevel: add ? 4 : 0 } : person));
      changed();
    }
  }
  remember({ kind: "roster", by: { kind: "app" }, list, add, name });
  return structuredClone(lists);
}

async function act(uuids: string[], action: PlayerAction) {
  requireRunning();
  await sleep(100);
  const done: string[] = [];
  const failed: { uuid: string; why: "offline" | "protected" }[] = [];
  for (const uuid of uuids) {
    const person = people.find((each) => each.uuid === uuid);
    if (!person) {
      failed.push({ uuid, why: "offline" });
      continue;
    }
    // 有个插件不让传送他，看「一部分没做成」的样子。 / A plugin guards this one.
    if (action.kind === "teleport" && person.name === "OakLog42") {
      failed.push({ uuid, why: "protected" });
      continue;
    }
    done.push(uuid);
    if (action.kind === "kick") leave(uuid, "kicked", action.reason || null);
    else if (action.kind === "ban") {
      await change({ list: "bans", add: true, id: uuid, name: person.name, reason: action.reason, untilMs: action.untilMs ?? undefined });
    } else if (action.kind === "mode") {
      person.mode = action.to;
      changed();
    } else if (action.kind === "teleport") {
      const { to } = action;
      const goal = to !== "spawn" && "player" in to ? people.find((each) => each.uuid === to.player) : null;
      person.site = goal?.site ?? siteAt(0);
      person.dx = goal?.dx ?? 0;
      person.dz = goal?.dz ?? 0;
    } else remember({ kind: "said", by: { kind: "app" }, text: `→ ${person.name}: ${action.text}` });
  }
  return { done, failed };
}

export const players = {
  players: frame,
  known_players({ query, cursor, limit }: { query: string; cursor: string | null; limit: number }) {
    const found = everyone().filter(
      ({ name, uuid }) => name.toLowerCase().includes(query.trim().toLowerCase()) || uuid === query.trim(),
    );
    const from = Number(cursor ?? 0);
    const next = from + limit;
    return { players: found.slice(from, next), next: next < found.length ? String(next) : null, total: found.length };
  },
  player_detail: ({ uuid }: { uuid: string }) => detail(uuid),
  player_action: ({ uuids, action }: { uuids: string[]; action: PlayerAction }) => act(uuids, action),
  rosters: ({ change: edit }: { change: RosterChange | null }) => change(edit),
};
