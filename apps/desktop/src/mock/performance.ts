import type { History, HistoryRange, MetricsSample } from "../api";
import { demoLag } from "./lag";
import { crowd } from "./players";
import { running } from "./server";
import { DAY_MS, GIB, HOUR, MIB, MINUTE, params, SECOND } from "./stage";

let cpu = 6;
let memory = params.state === "running" ? 900 * MIB : 96 * MIB;
export const recent: MetricsSample[] = [];

const TPS: Record<string, number> = { mobs: 20, machines: 20, cpu: 13.2, stuck: 20 };
const MSPT: Record<string, number> = { mobs: 9.4, machines: 9, cpu: 78, stuck: 9 };

export function sample(timestampMs: number): MetricsSample {
  const on = running();
  const people = crowd().length;
  const goal = on ? 5 + people * 0.4 : 0.3;
  cpu = Math.max(0.1, cpu + (goal - cpu) * 0.25 + (Math.random() - 0.5) * (on ? 2 : 0.2));
  memory += ((on ? (700 + people * 24) * MIB : 96 * MIB) - memory) * 0.1 + (Math.random() - 0.4) * 5 * MIB;
  const busy = params.lag === "cpu";
  const mspt = (params.lag && MSPT[params.lag]) || 3 + cpu * 0.3 + people * 0.03;
  const slow = params.lag === "mobs" || params.lag === "machines" || params.lag === "stuck";
  return {
    timestampMs,
    processCpu: Math.min(100, cpu),
    systemCpu: busy ? 97 : Math.min(100, cpu + 11 + Math.random() * 5),
    processMemory: Math.max(64 * MIB, memory),
    systemMemoryUsed: 18.4 * GIB + memory,
    systemMemoryTotal: 32 * GIB,
    cpuCount: 14,
    tick: on
      ? {
          phase: people ? "running" : "emptyPaused",
          targetTps: 20,
          stale: false,
          window: people
            ? {
                ticks: 20,
                tps: (params.lag && TPS[params.lag]) || 20,
                meanMspt: mspt,
                peakMspt: mspt * 1.9,
                overBudget: busy ? 12 : 0,
                islands: {
                  hybrid: true, total: Math.ceil(people / 3), occupied: Math.ceil(people / 3), inFlight: 3,
                  behind: slow ? 1 : 0, maxDebt: slow ? 14 : 0,
                },
              }
            : null,
        }
      : null,
  };
}

export const lagNow = (now = Date.now()) => (running() ? demoLag(params.lag ?? null, now) : null);

/** 一天的样子：晚上人多，后半夜关着，偶尔卡一下。时刻定了数就定了，放大缩小看到的是同一条线。 */
function moment(at: number) {
  const hour = new Date(at).getHours() + new Date(at).getMinutes() / 60;
  const ago = Date.now() - at;
  const closed = params.first || (ago > 3.4 * HOUR && ago < 7 * HOUR) || (ago > 16 * HOUR && ago < 25 * HOUR);
  if (closed || (!running() && ago < 3.4 * HOUR)) return null;
  const wave = Math.sin(at / 700_000) * 0.5 + Math.sin(at / 190_000) * 0.3;
  const people = Math.max(0, Math.round(5 + 4 * Math.cos(((hour - 21) / 24) * Math.PI * 2) + wave * 2));
  const spike = Math.floor(at / (47 * MINUTE)) % 5 === 0 && at % (47 * MINUTE) < 4 * MINUTE;
  const mspt = 2.4 + people * 0.9 + wave + (spike ? 46 : 0);
  return { people, spike, mspt };
}

function history(range: HistoryRange, points: number): History {
  const span = { "10m": 10 * MINUTE, "1h": HOUR, "24h": DAY_MS, "7d": 7 * DAY_MS }[range];
  const finest = { "10m": SECOND, "1h": 10 * SECOND, "24h": 10 * SECOND, "7d": MINUTE }[range];
  const stepMs = Math.max(finest, Math.ceil(span / points / finest) * finest);
  const fromMs = Math.floor((Date.now() - span) / stepMs) * stepMs;
  const cells = Array.from({ length: Math.ceil(span / stepMs) }, (_, i) => moment(fromMs + i * stepMs));
  const column = (of: (cell: NonNullable<ReturnType<typeof moment>>) => number) =>
    cells.map((cell) => (cell ? Math.round(of(cell) * 100) / 100 : null));
  return {
    fromMs,
    stepMs,
    tps: column(({ mspt }) => Math.min(20, 1000 / Math.max(50, mspt))),
    tpsMin: column(({ spike }) => (spike ? 11.2 : 19.6)),
    mspt: column(({ mspt }) => mspt),
    msptPeak: column(({ mspt }) => mspt * 1.8),
    islandPeak: column(({ mspt }) => mspt * 1.5),
    players: column(({ people }) => people),
    islands: column(({ people }) => Math.ceil(people / 3)),
    cpu: column(({ people, spike }) => 4 + people * 0.7 + (spike ? 22 : 0)),
    systemCpu: column(({ people, spike }) => 13 + people * 0.7 + (spike ? 30 : 0)),
    memory: column(({ people }) => (640 + people * 30) * MIB),
    systemMemory: column(({ people }) => 18.4 * GIB + (640 + people * 30) * MIB),
  };
}

export const performance = {
  recent_metrics: () => [...recent],
  lag_report: () => lagNow(),
  history: ({ range, points }: { range: HistoryRange; points: number }) => history(range, points),
};
