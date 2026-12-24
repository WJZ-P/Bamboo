import { type ReactNode, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import styled, { useTheme } from "styled-components";

import type { LogLevel, LogLine, MetricsSample } from "../api/bamboo";
import { isPanel } from "../api/panel";
import { Glyph, Item, type ItemName } from "../art/Pix";
import { PixelChart, type Series } from "../components/console/charts";
import { CommandAnswer } from "../components/console/CommandAnswer";
import { CommandBar } from "../components/console/CommandBar";
import { LogView } from "../components/console/LogView";
import { logReader, logText } from "../components/console/logSelection";
import { days, findDay, useDay } from "../components/console/useDay";
import { Button, Panel, SearchBox, Select, Split, Switch } from "../components/ui";
import { copyText } from "../lib/copy";
import { formatBytes, formatDay, formatNumber, formatPercent, formatSize, formatSystemMemory, memoryScale } from "../lib/format";
import { useNav } from "../state/nav";
import { useServer } from "../state/ServerContext";
import { logStore } from "../state/logStore";
import { metricsStore } from "../state/metricsStore";
import { errorText, toastStore } from "../state/toastStore";
import { enter, focusRing, springy, textShadow, wellSurface } from "../theme/mixins";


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
  onlyWith?: ("TRACE" | "DEBUG")[];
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
  gap: var(--gap);
  ${enter(0)}
`;

const Card = styled(Panel)`
  container-type: inline-size;
  gap: 8px;
  padding-bottom: var(--gap);
  overflow: hidden;
  @media (max-width: 670px) {
    gap: 4px;
    padding: 6px;
  }
`;

const CardHeader = styled.div`
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--gap);
  @media (max-width: 670px) {
    gap: 6px;
    & > svg { width: 16px; height: 16px; }
    & > span { font-size: 16px; line-height: 22px; white-space: nowrap; }
    & > span:nth-child(3) { font-size: 12px; }
  }
  @media (max-width: 435px) {
    & > svg { width: 0; margin-right: -6px; }
    & > span { font-size: 14px; }
  }
`;

const CardName = styled.span`
  font-size: ${({ theme }) => theme.font.title};
  line-height: 32px;
  ${textShadow()}
`;

const CardValue = styled.span<{ $color: string }>`
  margin-left: auto;
  text-align: right;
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
  @container (max-width: 390px) {
    font-size: 14px;
  }
  @media (max-width: 670px) {
    display: block;
    line-height: 16px;
    font-size: 12px;
    & > span, & > span > span { display: block; margin: 0; }
  }
`;

const Legend = styled.span`
  overflow: hidden;
  color: ${({ theme }) => theme.color.textDim};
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
    margin-left: 12px;
    @media (max-width: 670px) { margin-left: 0; }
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
  const theme = useTheme();
  return (
    <Card role="group" aria-label={`${props.name}：${props.value}`}>
      <CardHeader>
        <Item name={props.icon} />
        <CardName>{props.name}</CardName>
        <Legend>近 60 秒</Legend>
        <CardValue $color={props.color}>{props.value}</CardValue>
      </CardHeader>
      <AxisRow>
        <Legend>{props.legend}</Legend>
        <span title="图表纵轴范围">0 – {props.scale}</span>
      </AxisRow>
      <ChartWell>
        <PixelChart series={props.series} max={props.max} grid={theme.chart.grid} />
      </ChartWell>
    </Card>
  );
}

/** 控制台顶部的 CPU 和内存监控。数据来自 Rust 每秒一次的采样，只算 Bamboo 所在的这个进程。 */
function PerformanceStrip() {
  const theme = useTheme();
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
  }, [samples, theme]);

  return (
    <Strip>
      <MetricCard
        name="CPU"
        icon="chip"
        value={latest ? formatPercent(latest.processCpu) : "等待采样"}
        color={theme.chart.cpu}
        legend={
          <>
            <LegendItem>
              <Swatch $color={theme.chart.cpu} />
              进程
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
        value={latest ? formatBytes(latest.processMemory) : "等待采样"}
        color={theme.chart.memory}
        legend={
          <>
            <LegendItem>
              <Swatch $color={theme.chart.memory} />
              进程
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
  padding-bottom: var(--gap);
  ${enter(1)}
`;

/** 筛选、搜索、跟随和导出排一行，把高度留给日志；手机上才折成两行。 */
const Toolbar = styled.div`
  flex: none;
  margin-bottom: var(--gap);
  container-type: inline-size;
`;

const Tools = styled.div`
  display: flex;
  align-items: center;
  gap: var(--gap);
  white-space: nowrap;
  @container (max-width: 640px) { flex-wrap: wrap; }
`;

/** 筛选档多出来的时候，更早换成下拉框。 / More tiers switch to the dropdown sooner. */
const compactBelow = ({ $many }: { $many: boolean }) => ($many ? 1080 : 760);

const Filters = styled.div<{ $many: boolean }>`
  ${wellSurface}
  display: flex;
  flex: none;
  @container (max-width: ${compactBelow}px) { display: none; }
`;

const CompactFilters = styled.select<{ $many: boolean }>`
  display: none;
  @container (max-width: ${compactBelow}px) {
    display: block;
    flex: none;
    width: 118px;
    height: 36px;
    font: inherit;
    color: ${({ theme }) => theme.color.text};
    background: ${({ theme }) => theme.color.field};
    border: 2px solid ${({ theme }) => theme.color.fieldBorder};
    ${focusRing}
  }
`;

const Filter = styled.button`
  height: 32px;
  padding: 0 10px;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${focusRing}
  ${springy}

  &:hover {
    background: ${({ theme }) => theme.color.hover};
    color: ${({ theme }) => theme.color.text};
  }

  &[aria-pressed="true"] {
    background-color: ${({ theme }) => theme.color.bamboo.face};
    background-image: linear-gradient(rgba(0, 0, 0, 0.14), rgba(0, 0, 0, 0.14)), var(--tex-bamboo);
    background-size: 32px 32px;
    box-shadow: inset 0 2px rgba(255, 255, 255, 0.3), inset 0 -4px rgba(0, 0, 0, 0.32);
    color: white;
    ${textShadow()}
  }
`;

const SearchSlot = styled.div`
  flex: 1 1 0;
  min-width: 0;
  max-width: 320px;
  @container (max-width: 640px) {
    flex-basis: calc(100% - 140px);
    max-width: none;
  }
`;

const Count = styled.span`
  color: ${({ theme }) => theme.color.textDim};
  margin-right: auto;
  @container (max-width: 400px) { flex: 1; font-size: 0; }
`;

/** 看哪天、翻到几点。和搜索框一样高。 */
const DaySlot = styled.div<{ $width: number }>`
  flex: none;
  width: ${({ $width }) => $width}px;
  & > button { height: 36px; }
  @container (max-width: 400px) { width: ${({ $width }) => Math.min($width, 116)}px; }
`;

const Exports = styled.div`
  display: flex;
  gap: 6px;
  @container (max-width: 900px) {
    button { width: 36px; padding-inline: 0; }
    button > span { display: none; }
  }
`;

/** 手机上「跟随最新」只留前两个字。 */
const Optional = styled.span`
  @container (max-width: 400px) { display: none; }
`;

const Jump = styled(Button)`
  background-image: none;
`;

function downloadLogs(text: string) {
  const link = document.createElement("a");
  const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
  link.href = url;
  link.download = `bamboo-logs-${new Date().toISOString().replace(/[:.]/g, "-")}.txt`;
  try {
    link.click();
  } finally {
    window.setTimeout(() => URL.revokeObjectURL(url), 30_000);
  }
}

/** 停下打字一会儿才去翻文件，别打一个字就从头找一遍。 / Wait for a pause in typing. */
function useSettled(value: string) {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = window.setTimeout(() => setSettled(value), 300);
    return () => window.clearTimeout(timer);
  }, [value]);
  return settled;
}

const HOURS = [
  { value: "", label: "几点" },
  ...Array.from({ length: 24 }, (_, hour) => ({ value: String(hour), label: `${hour} 点` })),
  { value: "last", label: "最后" },
];

function LogConsole() {
  const { phase, settings } = useServer();
  const { go } = useNav();
  const [filter, setFilter] = useState<LevelFilter>("ALL");
  const [search, setSearch] = useState("");
  const [paused, setPaused] = useState<LogLine[] | null>(null);
  const followTail = paused === null;
  const typed = search.trim().toLowerCase();
  /** 在翻哪天的日志，空的是现在的。 / The day being read, or live when empty. */
  const [day, setDay] = useState("");
  const settled = useSettled(typed);
  const query = day ? settled : typed;
  const levels = FILTERS.find(item => item.id === filter)?.levels ?? null;
  const known = days.useAnswer().value;
  const old = useDay(day, query, levels);
  const [finding, setFinding] = useState(false);
  const goDay = (next: string) => {
    setDay(next);
    setPaused(null);
  };
  /** 从 `list` 里新的往旧的翻，停在头一个写着这个词的那天。 */
  const find = async (list: readonly { day: string }[]) => {
    setFinding(true);
    try {
      const found = await findDay(list, typed);
      if (found) goDay(found);
      else toastStore.push({ kind: "info", title: "都翻过了，没有", body: `更早的日志里也没有「${search.trim()}」。`, icon: "scroll" });
    } catch (reason) {
      toastStore.push({ kind: "error", title: "没找成", body: errorText(reason), icon: "warning" });
    }
    setFinding(false);
  };

  const getSelection = useMemo(
    () => logReader(logStore.getSnapshot, levels, typed, paused),
    [levels, typed, paused],
  );
  const { lines, visible, trace, debug, unread } = useSyncExternalStore(logStore.subscribe, getSelection);
  const visibleLines = day ? old.lines : visible;
  const setFollowTail = (follow: boolean) => setPaused(follow ? null : lines);

  // 正选着的那一档一直留着，免得日志滚走之后按钮自己消失。
  // The selected tier always stays, so its button does not vanish when the
  // lines scroll away.
  const shownFilters = FILTERS.filter(({ id, onlyWith }) =>
    id === filter || !onlyWith || onlyWith.some(level => level === "TRACE" ? trace : debug),
  );

  /** 比正在看的更早的那些天。 */
  const earlier = (known ?? []).slice(day ? (known ?? []).findIndex((each) => each.day === day) + 1 : 0);

  const filtered = filter !== "ALL" || query.length > 0;
  const resetFilters = () => {
    setSearch("");
    setFilter("ALL");
  };
  const containsPrivateValue = (text: string) =>
    !!settings?.forwardingSecret && text.includes(settings.forwardingSecret);
  const exportLogs = async (save: boolean) => {
    try {
      const text = logText(visibleLines, containsPrivateValue);
      if (save) downloadLogs(text);
      else if (!(await copyText(text))) throw new Error();
      toastStore.push({
        kind: "success",
        title: `${save ? "开始下载" : "已复制"} ${visibleLines.length} 条日志`,
        body: "分享前请检查玩家信息和聊天内容。",
        icon: "scroll",
      });
    } catch {
      toastStore.push({
        kind: "error",
        title: save ? "保存日志失败" : "复制日志失败",
        body: save ? "请检查浏览器下载设置。" : "系统不让写剪贴板，请缩小筛选范围重试，或在日志里选中后手动复制。",
        icon: "warning",
      });
    }
  };
  return (
    <LogPanel>
      <Toolbar>
        <Tools>
          <CompactFilters $many={shownFilters.length > 3} aria-label="日志级别" value={filter}
            onChange={event => setFilter(event.target.value as LevelFilter)}>
            {shownFilters.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
          </CompactFilters>
          <Filters $many={shownFilters.length > 3} role="group" aria-label="日志级别">
            {shownFilters.map(({ id, label }) => (
              <Filter key={id} type="button" aria-pressed={id === filter} onClick={() => setFilter(id)}>
                {label}
              </Filter>
            ))}
          </Filters>
          <SearchSlot>
            <SearchBox value={search} label="搜索日志" placeholder="搜索日志" onChange={setSearch} />
          </SearchSlot>
          {known && known.length > 0 && (
            <DaySlot $width={150}>
              <Select value={day} label="看哪天的日志" onChange={goDay} options={[
                { value: "", label: "现在" },
                ...known.map(({ day: each, bytes }) => ({ value: each, label: formatDay(each), note: formatSize(bytes) })),
              ]} />
            </DaySlot>
          )}
          {day && (
            <DaySlot $width={94}>
              <Select value="" label="翻到几点" options={HOURS} disabled={query !== "" || levels?.length === 1}
                onChange={(to) => { if (to) old.seek(to === "last" ? "last" : Number(to)); }} />
            </DaySlot>
          )}
          <Count title={day ? "已经读出来的条数，往下翻接着读" : filtered ? "命中条数 / 当前日志条数" : "当前日志条数"}>
            {day ? (old.loading ? (query ? "正在找…" : "正在读…") : `${formatNumber(old.lines.length)}${old.more ? "+" : ""} 条`)
              : filtered ? `${visibleLines.length} / ${lines.length} 条` : `${lines.length} 条`}
          </Count>
          {!day && <Switch checked={followTail} aria-label="跟随最新" onChange={setFollowTail}
            label={followTail ? <span>跟随<Optional>最新</Optional></span> : "已暂停"} />}
          <Exports>
            <Button type="button" $size="small" aria-label="复制筛选日志" title="复制所有匹配的日志，含未滚动到的内容"
              disabled={!visibleLines.length} onClick={() => void exportLogs(false)}>
              <Glyph name="copy" /><span>复制</span>
            </Button>
            {isPanel && (
              <Button type="button" $size="small" aria-label="保存筛选日志为 TXT" title="将所有匹配的日志保存为 TXT"
                disabled={!visibleLines.length} onClick={() => void exportLogs(true)}>
                <Glyph name="save" /><span>保存</span>
              </Button>
            )}
            {!day && <Button
              type="button"
              $size="small"
              aria-label="清空日志"
              title="只清空界面，保留磁盘日志"
              disabled={!lines.length}
              onClick={() => {
                logStore.clear();
                resetFilters();
                setFollowTail(true);
              }}
            >
              <Glyph name="trash" /><span>清空</span>
            </Button>}
          </Exports>
        </Tools>
      </Toolbar>
      <LogView
        lines={visibleLines}
        key={day}
        query={query}
        follow={!day && followTail}
        onFollowChange={setFollowTail}
        pages={day ? old : undefined}
        containsPrivateValue={containsPrivateValue}
        overlay={day ? old.error != null && (
          <Jump type="button" $size="small" $variant="redstone" title={errorText(old.error)} onClick={old.again}>
            <Glyph name="restart" />后面的没读出来，再试一次
          </Jump>
        ) : !followTail && (
          <Jump type="button" $size="small" $variant="bamboo" title="回到最新并恢复跟随"
            aria-label={`回到最新，${unread} 条未读`} onClick={() => setFollowTail(true)}>
            <Glyph name="toBottom" />
            回到最新{unread > 0 && ` · ${unread > 9999 ? "9999+" : unread} 条未读`}
          </Jump>
        )}
        empty={
          day && old.error != null ? (
            <>
              这天的日志没读出来：{errorText(old.error)}
              <Button type="button" $size="small" onClick={old.again}>再读一次</Button>
            </>
          ) : day && old.loading ? (query ? "正在找，日志大的话要几秒…" : "正在读这天的日志…") : filtered ? (
            <>
              {day ? `${formatDay(day)}没有匹配的日志` : "没有匹配的日志"}
              <Button type="button" $size="small" onClick={resetFilters}>清除筛选</Button>
              {typed && earlier.length > 0 && (
                <Button type="button" $size="small" $variant="bamboo" disabled={finding} onClick={() => void find(earlier)}>
                  {finding ? "正在翻…" : day ? "往前几天找" : "在旧日志里找"}
                </Button>
              )}
            </>
          ) : day ? "这天没有日志" : phase === "stopped" ? (
            <>
              启动服务器后可在这里查看日志、发送命令
              <Button type="button" $size="small" onClick={() => go("overview")}>前往总览</Button>
            </>
          ) : phase === "starting"
            ? "正在启动，等待服务器输出日志…"
            : "等待新的日志，以前的可以在上面按天翻。"
        }
      />
      <CommandAnswer />
      <CommandBar />
    </LogPanel>
  );
}

export function ConsolePage() {
  return (
    <Split
      storageKey="bamboo.console.split"
      defaultRatio={0.3}
      minTop={144}
      minBottom={200}
      label="调整资源监控和控制台的高度"
      top={<PerformanceStrip />}
      bottom={<LogConsole />}
    />
  );
}
