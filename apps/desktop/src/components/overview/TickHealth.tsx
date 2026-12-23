import { useState, useSyncExternalStore } from "react";
import styled from "styled-components";

import { Glyph } from "../../art/Pix";
import { tickHealth } from "../../lib/tickHealth";
import { HISTORY_LENGTH, metricsStore } from "../../state/metricsStore";
import { focusRing, wellSurface } from "../../theme/mixins";
import { Button, Modal } from "../ui";
import { LagReason } from "./LagReason";

const Readout = styled.button<{ $tone: ReturnType<typeof tickHealth>["tone"] }>`
  ${wellSurface}
  ${focusRing}
  display: inline-flex;
  gap: 8px;
  align-items: center;
  min-height: 32px;
  padding: 4px 10px;
  color: ${({ theme, $tone }) => theme.color[$tone]};
  background: ${({ theme }) => theme.color.screenSolid};
  font: inherit;
  white-space: nowrap;
  &:hover { border-color: currentColor; }
`;

const Body = styled.div`
  display: grid;
  gap: 12px;
  min-height: 0;
  overflow-y: auto;
  line-height: 1.45;
  h2 { font-size: 22px; }
  p { margin: 0; }
  button { width: 100%; }
`;

const Dashboard = styled.section`
  ${wellSurface}
  padding: 12px;
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
  display: grid;
  gap: 12px;
  dl {
    margin: 0;
    display: grid;
    gap: 8px;
    grid-template-columns: repeat(auto-fit, minmax(108px, 1fr));
  }
  dt, footer { color: ${({ theme }) => theme.color.textDim}; font-size: 14px; }
  h3 { font-size: 16px; margin: 0; }
  small { font-size: 14px; color: ${({ theme }) => theme.color.textDim}; }
  dd { margin: 4px 0 0; font-size: 20px; }
  footer { display: flex; flex-wrap: wrap; gap: 4px 14px; }
  svg { width: 100%; height: 96px; display: block; }
  .mean { color: ${({ theme }) => theme.color.green}; }
  .peak { color: ${({ theme }) => theme.color.gold}; }
  .budget { color: ${({ theme }) => theme.color.textFaint}; }
`;

function ms(value?: number) {
  return value === undefined ? "—" : `${value.toFixed(1)} ms`;
}

export function TickHealth({ startedAtMs }: { startedAtMs: number }) {
  const [open, setOpen] = useState(false);
  const history = useSyncExternalStore(metricsStore.subscribe, metricsStore.getSnapshot);
  const ticks = history.filter(s => s.timestampMs >= startedAtMs).map(s => s.tick);
  const current = ticks.at(-1) ?? null;
  const lag = history.at(-1)?.lag ?? null;
  const view = tickHealth(current, lag);
  const snapshot = current?.stale ? null : current?.window;
  const islands = snapshot?.islands;
  const limit = current?.phase === "running" && !current.stale ? 1000 / current.targetTps : null;
  const peak = Math.max(0, ...ticks.map(t => t?.window?.peakMspt ?? 0));
  // A quiet world can be below 1 ms per tick. Keep those bars visible, and
  // show the budget line only when the current vertical scale includes it.
  const scale = [2, 5, 10, 25, 50, 100, 250, 500, 1000].find(n => n >= peak) ?? Math.ceil(peak);
  const budgetVisible = limit !== null && limit <= scale;
  const y = (value: number) => 99 - (value / scale) * 95;
  return (
    <>
      <Readout type="button" $tone={view.tone} onClick={() => setOpen(true)}
        aria-haspopup="dialog" aria-label={`服务器卡不卡：${view.label}`} title="看服务器卡不卡、为什么卡">
        {view.label}<Glyph name="chevronRight" scale={1} />
      </Readout>
      {open && (
        <Modal labelledBy="tick-heading" onClose={() => setOpen(false)}>
          <Body>
            <h2 id="tick-heading">服务器卡不卡</h2>
            {current?.phase === "running" && !current.stale && lag && <LagReason report={lag} />}
            {view.note && <p>{view.note}</p>}
            <Dashboard>
              <dl>
                <div><dt>实际 TPS</dt><dd>{snapshot?.tps.toFixed(2) ?? "—"}</dd></div>
                <div><dt>目标 TPS</dt><dd>{current?.targetTps ?? "—"}</dd></div>
                <div><dt>平均 MSPT</dt><dd className="mean">{ms(snapshot?.meanMspt)}</dd></div>
                <div><dt>单刻峰值</dt><dd className="peak">{ms(snapshot?.peakMspt)}</dd></div>
              </dl>
              <svg viewBox="0 0 600 100" preserveAspectRatio="none" role="img" aria-label="最近 60 秒每刻平均耗时与峰值">
                {budgetVisible && <line x1="0" y1={y(limit)} x2="600" y2={y(limit)} className="budget"
                  stroke="currentColor" strokeWidth="2" strokeDasharray="5 5" />}
                {ticks.map((t, i) => {
                  if (!t?.window) return null;
                  const x = (HISTORY_LENGTH - ticks.length + i) * 10;
                  const top = y(t.window.meanMspt);
                  return (
                    <g key={x}>
                      <title>{`平均 ${ms(t.window.meanMspt)} · 峰值 ${ms(t.window.peakMspt)} · ${t.window.ticks} 刻`}</title>
                      <rect x={x} y={top} width="8" height={100 - top} fill="currentColor" className="mean" />
                      <rect x={x} y={y(t.window.peakMspt) - 1} width="8" height="2" fill="currentColor" className="peak" />
                    </g>
                  );
                })}
              </svg>
              <footer>
                <span>最近 60 秒 · 0–{scale} ms</span><span className="mean">■ 平均</span><span className="peak">━ 峰值</span>
                {limit !== null && <span>{budgetVisible && "┄ "}当前预算 {ms(limit)}</span>}
                {snapshot?.overBudget != null && <span>本次超预算 {snapshot.overBudget} / {snapshot.ticks} 刻</span>}
              </footer>
            </Dashboard>
            {islands && <Dashboard>
              <h3>模拟岛 · 采样时刻</h3>
              <dl>
                <div><dt>有玩家 / 全部</dt><dd>{islands.occupied} / {islands.total}</dd></div>
                {islands.hybrid && <>
                  <div><dt>尚未返回</dt><dd>{islands.inFlight}</dd></div>
                  <div><dt>需要追赶</dt><dd className={islands.behind ? "peak" : ""}>{islands.behind}</dd></div>
                  <div><dt>最多欠刻</dt><dd>{islands.maxDebt} 刻</dd></div>
                </>}
              </dl>
              <small>{islands.hybrid
                ? "尚未返回的岛不一定落后。需要追赶表示采样时还有没补完的刻。"
                : "当前调度方式不单独统计岛的欠刻。"}</small>
            </Dashboard>}
            <p>TPS 是每秒完成的主控刻数。MSPT 是每刻花的毫秒数，包括等待各岛的时间，不含刻间休眠。按实际时间约每秒统计一次，暂停或缺少数据时留空。</p>
            <Button type="button" onClick={() => setOpen(false)}>关闭</Button>
          </Body>
        </Modal>
      )}
    </>
  );
}
