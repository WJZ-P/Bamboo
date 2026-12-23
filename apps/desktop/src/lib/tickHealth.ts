import type { LagReport, TickMetrics } from "../api/bamboo";

type Tone = "green" | "gold" | "red" | "textDim";

/** Never show the rate for a previous run or turn a missing sample into a zero. */
export function tickHealth(tick: TickMetrics | null, lag: LagReport | null = null): { label: string; tone: Tone; note: string } {
  if (!tick) return { label: "等待首刻", tone: "textDim", note: "正在等这一轮服务器的首个主控刻。" };
  if (tick.stale) return { label: "采样延迟", tone: "red", note: "主控已超过 2.5 秒没有更新统计。请查看最近的日志。" };
  if (tick.phase === "emptyPaused") return { label: "空服暂停", tone: "textDim", note: "没有玩家在线，世界已自动暂停。新玩家加入后会继续。" };
  if (tick.phase === "frozen") return { label: "世界冻结", tone: "gold", note: "世界已冻结。可在控制台用 tick unfreeze 继续模拟。" };
  if (tick.phase === "sprinting") return { label: "正在快进", tone: "gold", note: "正在执行 tick sprint，暂时不按平常的目标刻率运行。" };
  if (!tick.window) return { label: "采样中…", tone: "textDim", note: "开服或调整刻率后，需要约一秒才能测到新的刻率。" };
  const { tps, meanMspt, islands } = tick.window;
  if (lag?.now) {
    return {
      label: "有点卡 · 看原因",
      tone: "red",
      // 岛各跑各的：只有一片地方卡时，下面的主控 TPS 可以是满的。
      note: lag.now.place.kind === "area" ? "慢的是这一片，别处各跑各的，所以下面全服的 TPS 可能仍然正常。" : "",
    };
  }
  const ratio = tps / tick.targetTps;
  const behind = islands?.hybrid && islands.behind > 0;
  return {
    label: `${tps.toFixed(1)} TPS · ${meanMspt.toFixed(1)} ms`,
    tone: ratio < 0.8 ? "red" : ratio < 0.95 || behind ? "gold" : "green",
    note: ratio < 0.95
      ? "当前主控刻率低于目标的 95%。查看耗时峰值，分辨偶发的长刻和持续变慢。"
      : behind
        ? `主控刻率接近目标，但有 ${islands.behind} 个岛还在追赶，最多落后 ${islands.maxDebt} 刻。`
        : "主控刻率接近或超过目标。不同岛独立推进，局部掉刻未必会反映在这里。",
  };
}
