import styled from "styled-components";

import type { LagDetail, LagReport } from "../../api/bamboo";
import { formatClock } from "../../lib/format";
import {
  costName,
  dimensionName,
  explain,
  formatLasted,
  isWork,
  placeName,
  sideNotes,
  spotContents,
  topCosts,
} from "../../lib/lag";
import { wellSurface } from "../../theme/mixins";

const Box = styled.section<{ $lagging: boolean }>`
  ${wellSurface}
  padding: 12px;
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  overflow-wrap: anywhere;
  > h3 {
    font-size: 18px;
    margin: 0;
    color: ${({ theme, $lagging }) => ($lagging ? theme.color.red : theme.color.green)};
  }
  h4 { font-size: 16px; margin: 0 0 6px; }
  ul { margin: 0; padding: 0; list-style: none; display: grid; gap: 6px; }
  small { font-size: 14px; color: ${({ theme }) => theme.color.textDim}; }
`;

const Cause = styled.div`
  display: grid;
  gap: 4px;
  strong { color: ${({ theme }) => theme.color.gold}; }
`;

const Cost = styled.li`
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 2px 8px;
  i {
    grid-column: 1 / -1;
    height: 6px;
    background: ${({ theme }) => theme.color.rule};
  }
  i::before {
    content: "";
    display: block;
    width: var(--share);
    height: 100%;
    background: ${({ theme }) => theme.color.gold};
  }
`;

const Spot = styled.li`
  display: grid;
  gap: 2px;
  user-select: text;
`;

function Lagging({ detail }: { detail: LagDetail }) {
  const work = isWork(detail);
  const costs = work ? topCosts(detail) : [];
  const spots = work ? detail.spots : [];
  return (
    <>
      <span>
        {placeName(detail.place)}{detail.place.kind === "area" && "，"}一秒只跑得完 {detail.tps.toFixed(1)} 刻，正常是 {Math.round(detail.targetTps)} 刻。
      </span>
      {detail.causes.map((cause, index) => {
        const { title, advice } = explain(cause);
        return (
          <Cause key={index}>
            <strong>{index > 0 && "另外，"}{title}</strong>
            <span>{advice}</span>
          </Cause>
        );
      })}
      {spots.length > 0 && (
        <div>
          <h4>最重的地方</h4>
          <ul>
            {spots.map((spot) => (
              <Spot key={`${spot.x},${spot.y},${spot.z}`}>
                <span>{dimensionName(spot.dimension)} {spot.x} {spot.y} {spot.z} 附近</span>
                {spotContents(spot).map((line) => <small key={line}>{line}</small>)}
              </Spot>
            ))}
          </ul>
        </div>
      )}
      {costs.length > 0 && (
        <div>
          <h4>时间花在哪</h4>
          <ul>
            {costs.map((cost) => (
              <Cost key={cost.name}>
                <span>{cost.name}</span><span>{Math.round(cost.percent)}%</span>
                <i aria-hidden style={{ "--share": `${cost.percent}%` } as React.CSSProperties} />
              </Cost>
            ))}
          </ul>
        </div>
      )}
    </>
  );
}

/** 上一次卡是什么时候、为什么；和现在这一段分开，免得把过去的事当成现在的。 */
function past({ last, hitch }: LagReport): string | null {
  const spell = last?.untilMs ?? 0;
  if (hitch && hitch.atMs > spell) {
    return `上次顿了一下：${formatClock(hitch.atMs)}，停了 ${(hitch.ms / 1000).toFixed(1)} 秒，${
      hitch.costs.length > 0 ? `主要在忙${costName(hitch.costs[0].kind)}。` : "当时电脑没让服务器运行。"
    }`;
  }
  return last?.untilMs
    ? `上次卡：${formatClock(last.sinceMs)}，持续 ${formatLasted(last.untilMs - last.sinceMs)}。${explain(last.causes[0]).title}。`
    : null;
}

/** 服务器为什么卡；不卡就一句「运行正常」。 */
export function LagReason({ report }: { report: LagReport }) {
  const before = report.now ? null : past(report);
  return (
    <Box $lagging={report.now !== null} role="status">
      <h3>{report.now ? "服务器有点卡" : "运行正常"}</h3>
      {report.now && <Lagging detail={report.now} />}
      {before && <small>{before}</small>}
      {sideNotes(report).map((note) => <span key={note}>{note}</span>)}
    </Box>
  );
}
