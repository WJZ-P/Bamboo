import { type ReactNode, useMemo, useState, useSyncExternalStore } from "react";
import styled from "styled-components";

import type { LogLevel, MetricsSample } from "../api/bamboo";
import { Glyph, Item, type ItemName } from "../art/Pix";
import { PixelChart, type Series } from "../components/console/charts";
import { CommandBar } from "../components/console/CommandBar";
import { LogView } from "../components/console/LogView";
import { Button, Panel, SearchBox, Split, Switch } from "../components/ui";
import { formatBytes, formatPercent, formatSystemMemory, memoryScale } from "../lib/format";
import { logStore } from "../state/logStore";
import { metricsStore } from "../state/metricsStore";
import { enter, textShadow, wellSurface } from "../theme/mixins";
import { theme } from "../theme/theme";

type LevelFilter = "ALL" | "TRACE" | "DEBUG" | "INFO" | "WARN" | "ERROR";

interface FilterTier {
  id: LevelFilter;
  label: string;
  /** 这一档留下哪些级别；null 是全部。 / The levels this tier keeps; null keeps all. */
  levels: LogLevel[] | null;
  /**
   * 只有服务端实际输出过这些级别之一时才显示这一档；不写就一直显示。
   * Shown only once the server has actually emitted one of these levels; always shown when absent.
   */
  onlyWith?: LogLevel[];
}

// 「仅 TRACE」「仅 DEBUG」和「信息及以上」三档只在服务端真的输出过 debug / trace 时才出现
// （日志级别在「设置 → 日志」里调）；缺省 info 下筛选栏和原来一样。
// The "TRACE only", "DEBUG only" and "INFO and above" tiers appear only once the
// server has really emitted debug / trace lines (the level is under Settings →
// Logging); at the default info level the toolbar is what it used to be.
const FILTERS: FilterTier[] = [
  { id: "ALL", label: "全部", levels: null },
  { id: "TRACE", label: "仅 TRACE", levels: ["TRACE"], onlyWith: ["TRACE"] },
  { id: "DEBUG", label: "仅 DEBUG", levels: ["DEBUG"], onlyWith: ["DEBUG"] },
  {
    id: "INFO",
    label: "信息及以上",
    levels: ["INFO", "WARN", "ERROR"],
    onlyWith: ["DEBUG", "TRACE"],
  },
  { id: "WARN", label: "警告及以上", levels: ["WARN", "ERROR"] },
  { id: "ERROR", label: "仅错误", levels: ["ERROR"] },
];

// ---------------------------------------------------------------- 资源监控

const Strip = styled.div`
  display: grid;
  flex: 1;
  min-height: 0;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  /* 一行占满上栏高度，可以压到比内容矮。One row filling the pane, allowed to shrink. */
  grid-template-rows: minmax(0, 1fr);
  gap: 12px;
  ${enter(0)}
`;

const Card = styled(Panel)`
  gap: 6px;
  padding: 10px 14px 12px;
  overflow: hidden;
`;

const CardHeader = styled.div`
  display: flex;
  flex: none;
  align-items: center;
  gap: 10px;
`;

const CardName = styled.span`
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow()}
`;

const CardValue = styled.span<{ $color: string }>`
  margin-left: auto;
  color: ${({ $color }) => $color};
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow()}
  white-space: nowrap;
`;

const AxisRow = styled.div`
  display: flex;
  flex: none;
  justify-content: space-between;
  gap: 8px;
  color: ${({ theme }) => theme.color.textDim};
  line-height: 20px;
  white-space: nowrap;
`;

const Legend = styled.span`
  overflow: hidden;
  text-overflow: ellipsis;
`;

const Swatch = styled.span<{ $color: string }>`
  display: inline-block;
  width: 8px;
  height: 8px;
  margin-right: 6px;
  background: ${({ $color }) => $color};
  box-shadow: 2px 2px 0 0 rgba(0, 0, 0, 0.6);
`;

const LegendItem = styled.span`
  & + & {
    margin-left: 14px;
  }
`;

/** 跟着上栏高度伸缩，最矮 36px。Grows with the top pane, at least 36px. */
const ChartWell = styled.div`
  ${wellSurface}
  display: flex;
  flex: 1;
  min-height: 36px;
  padding: 2px;
`;

function MetricCard(props: {
  name: string;
  icon: ItemName;
  value: string;
  color: string;
  legend: ReactNode;
  scale: string;
  series: Series[];
  max: number;
}) {
  return (
    <Card role="group" aria-label={`${props.name}：${props.value}`}>
      <CardHeader>
        <Item name={props.icon} />
        <CardName>{props.name}</CardName>
        <CardValue $color={props.color}>{props.value}</CardValue>
      </CardHeader>
      <AxisRow>
        <Legend>{props.legend}</Legend>
        <span>{props.scale}</span>
      </AxisRow>
      <ChartWell>
        <PixelChart series={props.series} max={props.max} grid={theme.chart.grid} />
      </ChartWell>
      <AxisRow>
        <span>60 秒前</span>
        <span>现在</span>
      </AxisRow>
    </Card>
  );
}

/** 控制台顶部的 CPU 和内存监控。数据来自 Rust 每秒一次的采样，只算 Bamboo 所在的这个进程。 */
function PerformanceStrip() {
  const samples = useSyncExternalStore(metricsStore.subscribe, metricsStore.getSnapshot);
  const latest: MetricsSample | undefined = samples.at(-1);
  const charts = useMemo(() => {
    const processMemory = samples.map((sample) => sample.processMemory);
    const memoryMax = memoryScale(processMemory);
    // CPU 平时只有几个百分点，按 100% 画就是贴底的一条线；量程跟着最近 60 秒的峰值换档。
    const peak = Math.max(0, ...samples.map((sample) => Math.max(sample.processCpu, sample.systemCpu)));
    const cpuMax = [10, 25, 50, 100].find((step) => step >= peak * 1.15) ?? 100;
    return {
      memoryMax,
      cpuMax,
      cpu: [
        {
          values: samples.map((sample) => sample.processCpu),
          stroke: theme.chart.cpu,
          fill: theme.chart.cpuFill,
        },
        { values: samples.map((sample) => sample.systemCpu), stroke: theme.chart.system, dashed: true },
      ] satisfies Series[],
      memory: [
        { values: processMemory, stroke: theme.chart.memory, fill: theme.chart.memoryFill },
      ] satisfies Series[],
    };
  }, [samples]);

  return (
    <Strip>
      <MetricCard
        name="CPU"
        icon="chip"
        value={latest ? formatPercent(latest.processCpu) : "--"}
        color={theme.chart.cpu}
        legend={
          <>
            <LegendItem>
              <Swatch $color={theme.chart.cpu} />
              Bamboo 进程
            </LegendItem>
            <LegendItem>
              <Swatch $color={theme.chart.system} />
              整机 {latest ? formatPercent(latest.systemCpu) : "--"}
              {latest ? ` · ${latest.cpuCount} 核` : ""}
            </LegendItem>
          </>
        }
        scale={`${charts.cpuMax}%`}
        max={charts.cpuMax}
        series={charts.cpu}
      />
      <MetricCard
        name="内存"
        icon="memory"
        value={latest ? formatBytes(latest.processMemory) : "--"}
        color={theme.chart.memory}
        legend={
          <>
            <LegendItem>
              <Swatch $color={theme.chart.memory} />
              Bamboo 工作集
            </LegendItem>
            <LegendItem>
              整机 {latest ? formatSystemMemory(latest.systemMemoryUsed, latest.systemMemoryTotal) : "--"}
            </LegendItem>
          </>
        }
        scale={formatBytes(charts.memoryMax)}
        max={charts.memoryMax}
        series={charts.memory}
      />
    </Strip>
  );
}

// ---------------------------------------------------------------- 日志

const LogPanel = styled(Panel)`
  flex: 1;
  padding: 10px 12px 12px;
  ${enter(1)}
`;

const Toolbar = styled.div`
  display: flex;
  flex: none;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
  container-type: inline-size;

  /* 工具栏上的按钮和搜索框一样高。 */
  & > button {
    height: 36px;
    padding: 0 12px 2px;
  }

  & > button[aria-label] {
    width: 36px;
    padding: 0 0 2px;
  }
`;

const Spacer = styled.div`
  flex: 1;
  min-width: 0;
`;

/** 搜索框能伸缩：工具栏挤的时候它先让地方。 */
const SearchSlot = styled.div`
  flex: 1 1 140px;
  max-width: 220px;
`;

/** 行数是锦上添花的信息，工具栏窄的时候不显示。 */
const Count = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  white-space: nowrap;

  @container (max-width: 1040px) {
    display: none;
  }
`;

function LogConsole() {
  const lines = useSyncExternalStore(logStore.subscribe, logStore.getSnapshot);
  const [filter, setFilter] = useState<LevelFilter>("ALL");
  const [search, setSearch] = useState("");
  const [followTail, setFollowTail] = useState(true);
  const query = search.trim().toLowerCase();

  const visibleLines = useMemo(() => {
    const levels = FILTERS.find(({ id }) => id === filter)?.levels;
    if (!levels && query.length === 0) {
      return lines;
    }
    return lines.filter(
      (line) =>
        (!levels || levels.includes(line.level)) &&
        (query.length === 0 || line.message.toLowerCase().includes(query)),
    );
  }, [lines, filter, query]);

  // 正选着的那一档一直留着，免得日志滚走之后按钮自己消失。
  // The selected tier always stays, so its button does not vanish when the
  // lines scroll away.
  const shownFilters = useMemo(() => {
    const present = new Set(lines.map((line) => line.level));
    return FILTERS.filter(
      ({ id, onlyWith }) =>
        id === filter || !onlyWith || onlyWith.some((level) => present.has(level)),
    );
  }, [lines, filter]);

  const filtered = filter !== "ALL" || query.length > 0;
  return (
    <LogPanel>
      <Toolbar>
        {shownFilters.map(({ id, label }) => (
          <Button
            key={id}
            type="button"
            $variant={id === filter ? "bamboo" : "stone"}
            aria-pressed={id === filter}
            onClick={() => setFilter(id)}
          >
            {label}
          </Button>
        ))}
        <SearchSlot>
          <SearchBox value={search} label="搜索日志" placeholder="搜索日志" onChange={setSearch} />
        </SearchSlot>
        <Spacer />
        <Count>{filtered ? `${visibleLines.length} / ${lines.length} 行` : `${lines.length} 行`}</Count>
        <Switch checked={followTail} label="跟随最新" onChange={setFollowTail} />
        <Button type="button" $square aria-label="清空日志" title="清空界面上的日志" onClick={logStore.clear}>
          <Glyph name="trash" />
        </Button>
      </Toolbar>
      <LogView
        lines={visibleLines}
        query={query}
        follow={followTail}
        onFollowChange={setFollowTail}
        emptyText={
          lines.length === 0
            ? "还没有日志。启动服务器后，这里会显示运行记录。"
            : "没有符合筛选条件的日志。"
        }
      />
      <CommandBar />
    </LogPanel>
  );
}

export function ConsolePage() {
  return (
    <Split
      storageKey="bamboo.console.split"
      defaultRatio={0.3}
      minTop={128}
      minBottom={200}
      label="调整资源监控和控制台的高度"
      top={<PerformanceStrip />}
      bottom={<LogConsole />}
    />
  );
}
