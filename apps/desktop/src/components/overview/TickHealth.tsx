import { useState, useSyncExternalStore } from "react";
import styled from "styled-components";

import { Glyph } from "../../art/Pix";
import { tickHealth } from "../../lib/tickHealth";
import { HISTORY_LENGTH, metricsStore } from "../../state/metricsStore";
import { focusRing, wellSurface } from "../../theme/mixins";
import { Button, Modal } from "../ui";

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
  const view = tickHealth(current);
  const snapshot = current?.window;
  const limit = current ? 1000 / current.targetTps : null;
  const peak = Math.max(0, ...ticks.map(t => t?.window?.peakMspt ?? 0));
  // A quiet world can be below 1 ms per tick. Keep those bars visible, and
  // show the budget line only when the current vertical scale includes it.
  const scale = [2, 5, 10, 25, 50, 100, 250, 500, 1000].find(n => n >= peak) ?? Math.ceil(peak);
  const budgetVisible = limit !== null && limit <= scale;
  const y = (value: number) => 99 - (value / scale) * 95;
  return (
    <>
      <Readout type="button" $tone={view.tone} onClick={() => setOpen(true)}
        aria-haspopup="dialog" aria-label={`主控刻率与耗时：${view.label}`} title="查看主控 TPS 和最近 60 秒每刻耗时">
        {view.label}<Glyph name="chevronRight" scale={1} />
      </Readout>
      {open && (
        <Modal labelledBy="tick-heading" onClose={() => setOpen(false)}>
          <Body>
            <h2 id="tick-heading">主控刻率与耗时</h2>
            <p>{view.note}</p>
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
              </footer>
            </Dashboard>
            <p>TPS 是每秒完成的主控刻数。MSPT 是每刻花的毫秒数，包括等待各岛的时间，不含刻间休眠。按实际时间约每秒统计一次，暂停或缺少数据时留空。</p>
            <Button type="button" onClick={() => setOpen(false)}>关闭</Button>
          </Body>
        </Modal>
      )}
    </>
  );
}
