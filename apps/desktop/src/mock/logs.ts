import type { CrashReport, LogLevel, LogLine } from "../api";
import { runCommand } from "./commands";
import { fileSettings } from "./settings";
import { DAY_MS, emit, HOUR, nameAt, params, pick, refuse, sleep } from "./stage";

const RECENT = 10_000;
let nextId = 1;
const recent: LogLine[] = [];
let pending: LogLine[] = [];

export function log(level: LogLevel, target: string, message: string, timestampMs = Date.now()) {
  const line: LogLine = { id: nextId++, timestampMs, level, target, message };
  recent.push(line);
  if (recent.length > RECENT) recent.shift();
  pending.push(line);
  return line;
}
/** 和真后端一样，攒 100 毫秒发一批。 */
export function flushLogs() {
  if (!pending.length) return;
  emit("bamboo://log", pending);
  pending = [];
}

const who = () => nameAt(Math.floor(Math.random() * 9));
const near = (from: number, span: number) => from + Math.floor(Math.random() * span);
const CHATTER: readonly (() => [LogLevel, string, string])[] = [
  () => ["INFO", "mc_bamboo_world::save", `World saved in ${near(30, 60)} ms`],
  () => [
    "INFO", "mc_bamboo_game::chat",
    `<${who()}> ${pick(["有人看到我的镐子吗", "gg", "下界门修好了", "谁家的牛跑出来了", "今晚打末影龙？", "竹子长得真快", "anyone near spawn?"])}`,
  ],
  () => ["INFO", "mc_bamboo_command", `[${who()}: Set the time to ${pick([1000, 6000, 13000])}]`],
  () => ["INFO", "mc_bamboo_game::chat", `System chat: ${who()} has made the advancement [Diamonds!]`],
  () => ["WARN", "mc_bamboo_server::tick", `Can't keep up! Is the server overloaded? Running ${near(2000, 900)}ms or ${near(40, 18)} ticks behind`],
  () => ["WARN", "mc_bamboo_server::connection", `${who()} moved too quickly! ${(Math.random() * 12).toFixed(2)},0.00,${(Math.random() * 12).toFixed(2)}`],
  () => ["DEBUG", "mc_bamboo_world::chunks", `loaded ${near(0, 40)} chunks, unloaded ${near(0, 40)}, ${near(800, 300)} in memory`],
  () => ["TRACE", "mc_bamboo_protocol::codec", `keep-alive round trip ${near(0, 60)} ms`],
  () => [
    "ERROR", "mc_bamboo_server::connection",
    `Connection from 203.0.113.${near(0, 250)}:${near(40000, 9000)} dropped: io error: connection reset by peer (os error 54) while reading packet 0x1d in state Play; the client had been sending movement packets for 18 seconds before the socket closed`,
  ],
];
const LEVELS: readonly LogLevel[] = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"];

export function chatter(at?: number) {
  const [level, target, message] = pick(CHATTER)();
  if (LEVELS.indexOf(level) <= LEVELS.indexOf(fileSettings().logLevel.toUpperCase() as LogLevel)) {
    log(level, target, message, at);
  }
}

/** 开场的日志：开着的有一段历史，停着的只有上次停下的几行。 */
export function seedLogs(names: readonly string[]) {
  if (params.first) return;
  const start = Date.now() - 3.4 * HOUR;
  log("INFO", "mc_bamboo_server", "Starting Bamboo for Minecraft 26.3 (protocol 777)", start);
  log("INFO", "mc_bamboo_world", 'Preparing level "world"', start + 200);
  log("INFO", "mc_bamboo_server", "Bamboo is listening on 0.0.0.0:25565", start + 1380);
  if (params.state === "running") {
    names.slice(0, 40).forEach((name, i) => log("INFO", "mc_bamboo_game::chat", `System chat: ${name} joined the game`, start + 60_000 * (i + 1)));
    for (let i = 60; i > 0; i -= 1) chatter(Date.now() - i * 47_000);
  }
  if (params.problem) log("ERROR", "mc_bamboo_game::world", "world thread panicked: index out of bounds: the len is 16 but the index is 16", Date.now() - 7 * HOUR);
  pending = [];
}

const dayName = (back: number) => {
  const date = new Date(Date.now() - back * DAY_MS);
  const two = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
};
const stamp = (at: number) => new Date(at - new Date(at).getTimezoneOffset() * 60_000).toISOString().slice(0, 23).replace("T", " ");
const DAYS = params.first ? [] : [0, 1, 2, 4, 5, 9].map((back) => ({ day: dayName(back), bytes: 90_000 + back * 41_000 }));
const oldDays = new Map<string, LogLine[]>();
function dayLines(day: string) {
  if (day === DAYS[0]?.day) return recent.map((line, id) => ({ ...line, id }));
  let lines = oldDays.get(day);
  if (!lines) {
    // 最早的那天特别长，看翻页撑不撑得住。 / The oldest day is a long one, to try the paging.
    const [length, step] = day === DAYS.at(-1)?.day ? [60_000, 900] : [2400, 21_000];
    const noon = new Date(`${day}T08:00:00`).getTime();
    lines = Array.from({ length }, (_, i) => {
      const [level, target, message] = pick(CHATTER)();
      return { id: i, timestampMs: noon + i * step, level, target, message };
    });
    oldDays.set(day, lines);
  }
  return lines;
}

const REPORTS: CrashReport[] = params.first
  ? []
  : [
      { name: "crash-2026-12-22_03.12.44-server.txt", atMs: Date.now() - 2 * DAY_MS, kind: "crash", bytes: 14_200 },
      { name: "island-2026-12-19_21.05.10.txt", atMs: Date.now() - 5 * DAY_MS, kind: "islandDead", bytes: 6_100 },
    ];

export const logs = {
  recent_logs: () => [...recent],
  async run_command({ line }: { line: string }) {
    await sleep(60);
    return runCommand(line);
  },
  log_days: () => DAYS,
  async read_log({ day, offset, limit, query }: { day: string; offset: number; limit: number; query: string }) {
    await sleep(query ? 500 : 80);
    // 真后端找的是文件里的整行原文，时间、级别、来源都算。 / The real one searches the raw line of the file.
    const all = dayLines(day).filter(({ level, target, message, timestampMs }) =>
      !query || `${stamp(timestampMs)} ${level.padStart(5)} ${target}: ${message}`.toLowerCase().includes(query.toLowerCase()));
    return { lines: all.slice(offset, offset + limit), more: offset + limit < all.length };
  },
  crash_reports: () => REPORTS,
  read_report({ name }: { name: string }) {
    if (!REPORTS.some((report) => report.name === name)) throw refuse("没有这份报告。", "There is no such report.");
    return `---- Bamboo Crash Report ----\n// ${name}\n\nTime: 2026-12-22 03:12:44\nDescription: Ticking the world\n\nthread 'world' panicked at crates/mc-bamboo-game/src/world.rs:1042:\nindex out of bounds: the len is 16 but the index is 16\n${"   at mc_bamboo_game::world::tick\n".repeat(40)}`;
  },
};
