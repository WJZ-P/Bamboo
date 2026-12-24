import type { ReactNode } from "react";
import styled from "styled-components";

import type { MetricsSample } from "../../api";
import { formatAgo, formatBytes, formatMs, formatNumber, formatTenth, n, t } from "../../i18n";
import { islands } from "../../state/live";
import { metrics } from "../../state/performance";
import { players } from "../../state/players";
import { type Phase, server } from "../../state/server";
import { world } from "../../state/world";
import { useNow } from "../../ui";
import type { Isle } from "./isles";

/** 按 F3 出来的那几行字，后面垫一条灰。 / The debug screen's lines. */
const Lines = styled.ul`
  display: grid;
  justify-items: start;
  gap: 2px;

  & > li {
    max-width: 100%;
    padding: 1px 6px 2px;
    background: rgb(60 60 60 / 0.62);
    color: #f0f0f0;
    text-shadow: none;
    overflow-wrap: anywhere;
  }

  & > li[data-bad] { color: #ff9a8a; }
`;

/** 刻走得怎么样，一句话。 */
function pace({ tick }: MetricsSample, isles: readonly Isle[]): [text: string, bad: boolean] | null {
  if (!tick) return null;
  if (tick.phase === "emptyPaused") return [t("没人在线，世界歇着", "Nobody is online, so the world rests"), false];
  if (tick.phase === "frozen") return [t("时间被 /tick freeze 冻住了", "Time is frozen by /tick freeze"), false];
  if (!tick.window) return null;
  const { tps, meanMspt } = tick.window;
  const limit = 1000 / tick.targetTps;
  if (tick.phase === "sprinting") return [t(`正在加速跑，${formatTenth(tps)} TPS`, `Sprinting at ${formatTenth(tps)} TPS`), false];
  const slow = isles.filter(({ state }) => state !== "ok");
  if (slow.length && slow.length < isles.length) {
    const [worst] = slow;
    const others = Math.min(...isles.filter(({ state }) => state === "ok").map((isle) => isle.tps));
    return [
      worst.state === "stuck"
        ? t(`${worst.name}卡住了，别处 ${formatTenth(others)} TPS`, `${worst.name}: stuck. Elsewhere ${formatTenth(others)} TPS`)
        : t(`${formatTenth(worst.tps)} TPS（${worst.name}），别处 ${formatTenth(others)}`, `${formatTenth(worst.tps)} TPS (${worst.name}), elsewhere ${formatTenth(others)}`),
      true,
    ];
  }
  const busiest = Math.max(meanMspt, ...isles.map(({ busyMs }) => busyMs));
  return [
    t(`${formatTenth(tps)} TPS，最忙处一刻 ${formatMs(busiest)}，满 ${formatNumber(limit)} 才会卡`, `${formatTenth(tps)} TPS, ${formatMs(busiest)} per tick at the busiest. It lags over ${formatNumber(limit)}`),
    busiest > limit || tps < tick.targetTps * 0.9,
  ];
}

export function Readout({ isles, phase }: { isles: readonly Isle[]; phase: Phase | null }) {
  const snapshot = server.use((view) => view.snapshot);
  const now = metrics.use((samples) => samples.at(-1));
  const threads = islands.use((view) => view.threads);
  const known = islands.use((view) => view.atMs > 0);
  const online = players.use((view) => view.list.length);
  const info = world.use((view) => view.info);
  useNow();
  const running = phase === "running";
  const rate = now && running ? pace(now, isles) : null;
  const count = (pick: (dim: NonNullable<typeof info>["dims"][number]) => number) => formatNumber(info!.dims.reduce((sum, dim) => sum + pick(dim), 0));
  const lines: [text: ReactNode, bad?: boolean][] = [];
  if (snapshot) lines.push([`Bamboo ${snapshot.bambooVersion}${t("，", ", ")}Minecraft ${snapshot.gameVersion}`]);
  if (phase && !running) {
    lines.push([{
      stopped: t("没开服", "The server is stopped"), starting: t("正在开服", "Starting"), restarting: t("正在重启", "Restarting"), stopping: t("正在存盘停服", "Saving and stopping"),
    }[phase as Exclude<Phase, "running">]]);
  }
  if (rate) lines.push(rate);
  if (running) {
    lines.push([t(
      `在线 ${online} 人${known ? `，${isles.length} 个岛` : ""}${threads ? `，最多同时算 ${threads} 个` : ""}`,
      `${n(online, "player")} online${known ? `, ${n(isles.length, "island")}` : ""}${threads ? `, up to ${threads} at once` : ""}`,
    )]);
  }
  if (now) {
    const free = now.systemMemoryTotal - now.systemMemoryUsed;
    lines.push([
      (running ? t(`内存 ${formatBytes(now.processMemory)}，`, `Memory ${formatBytes(now.processMemory)}, `) : "") +
        t(`机器还剩 ${formatBytes(free)}（一共 ${formatBytes(now.systemMemoryTotal)}）`, `${formatBytes(free)} of ${formatBytes(now.systemMemoryTotal)} free`),
      free < now.systemMemoryTotal * 0.05,
    ]);
    const cores = (part: number) => formatTenth((part / 100) * now.cpuCount);
    lines.push([
      running
        ? t(`CPU ${cores(now.processCpu)} 核，整台机器 ${cores(now.systemCpu)} 核（一共 ${now.cpuCount} 核）`, `CPU ${cores(now.processCpu)} cores, whole machine ${cores(now.systemCpu)} of ${now.cpuCount}`)
        : t(`整台机器在用 CPU ${cores(now.systemCpu)} 核（一共 ${now.cpuCount} 核）`, `The machine uses ${cores(now.systemCpu)} of ${now.cpuCount} cores`),
      now.systemCpu > 95,
    ]);
  }
  if (running && info?.dims.length) lines.push([t(`实体 ${count((dim) => dim.entities)}，区块 ${count((dim) => dim.chunks)}`, `${count((dim) => dim.entities)} entities, ${count((dim) => dim.chunks)} chunks`)]);
  if (info?.lastSavedMs) lines.push([t(`上次存盘 ${formatAgo(info.lastSavedMs)}`, `Last saved ${formatAgo(info.lastSavedMs)}`)]);
  return <Lines aria-label={t("服务器的样子", "The server at a glance")}>{lines.map(([text, bad], index) => <li key={index} data-bad={bad ? "" : undefined}>{text}</li>)}</Lines>;
}
