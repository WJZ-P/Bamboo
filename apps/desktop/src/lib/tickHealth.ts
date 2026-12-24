import type { LagReport, TickMetrics } from "../api/bamboo";

type Tone = "green" | "gold" | "red" | "textDim";

/** Never show the rate for a previous run or turn a missing sample into a zero. */
export function tickHealth(tick: TickMetrics | null, lag: LagReport | null = null): { label: string; tone: Tone; note: string } {
  if (!tick) return { label: "刚启动", tone: "textDim", note: "正在等服务器跑完第一刻。" };
  if (tick.stale) return { label: "没有新数据", tone: "red", note: "服务器超过 2.5 秒没有更新统计，可能正卡着。请看控制台里最近的日志。" };
  if (tick.phase === "emptyPaused") return { label: "空服暂停", tone: "textDim", note: "没有玩家在线，世界自动停住了，有人进来就接着跑。" };
  if (tick.phase === "frozen") return { label: "世界冻结", tone: "gold", note: "有人用 tick freeze 停住了世界。在控制台输入 tick unfreeze 接着跑。" };
  if (tick.phase === "sprinting") return { label: "正在快进", tone: "gold", note: "正在执行 tick sprint，跑得比平常快，跑完自己恢复。" };
  if (!tick.window) return { label: "测量中…", tone: "textDim", note: "刚开服或刚调过速度，大约一秒后有数字。" };
  const { tps, meanMspt, islands } = tick.window;
  if (lag?.now) {
    return {
      label: "有点卡 · 看原因",
      tone: "red",
      // 岛各跑各的：只有一片地方卡时，下面的主控 TPS 可以是满的。
      note: lag.now.place.kind === "area" ? "慢的只是这一片，别处不受影响，所以下面全服的 TPS 可能仍然正常。" : "",
    };
  }
  const ratio = tps / tick.targetTps;
  const behind = islands?.hybrid && islands.behind > 0;
  return {
    label: `${tps.toFixed(1)} TPS · ${meanMspt.toFixed(1)} ms`,
    tone: ratio < 0.8 ? "red" : ratio < 0.95 || behind ? "gold" : "green",
    note: ratio < 0.95
      ? "现在的 TPS 低于目标的 95%。偶尔一下没关系，一直这样玩家会觉得卡。"
      : behind
        ? `整体正常，但有 ${islands.behind} 个岛还没跟上，最多落后 ${islands.maxDebt} 刻，那里的玩家可能觉得卡。`
        : "",
  };
}
