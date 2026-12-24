import {
  type ClipboardEvent,
  memo,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import styled, { useTheme } from "styled-components";

import type { LogLevel, LogLine } from "../../api/bamboo";
import { formatClock } from "../../lib/format";
import { appear } from "../../theme/mixins";
import { theme } from "../../theme/theme";
import { Well } from "../ui";
import { protectLog } from "./logSelection";

/**
 * 虚拟滚动的日志列表。
 *
 * 不量 DOM 的高度，而是自己折行：按字符宽度把每条日志切成若干「视觉行」，每个视觉行
 * 固定 24px 高，所以整个列表就是最简单的定高虚拟列表，一万行也只渲染看得见的那几十行，
 * 跟随最新时不会抖。时间和级别各占一列固定宽度，消息在自己的列里折行；续行开头塞一个
 * 看不见的 U+2060，复制时把「换行 + U+2060」去掉，贴出来还是完整的一行。
 *
 * A virtualised log list that wraps lines itself: each message is cut into fixed-height
 * visual rows from measured character widths, so the list is a plain fixed-row virtual
 * list. Continuation rows start with an invisible U+2060 that the copy handler strips,
 * so copied text keeps each message on one line.
 */
const ROW = theme.layout.row;
const OVERSCAN = 6;
// 虚拟折行和视觉列宽须使用同一份参数。
const WIDE = { time: 76, level: 56, padding: theme.layout.gap, indent: 76 + 56 };
/** 窄屏上续行只缩进一点，不对齐消息列，不然一行放不下几个字。 / Phones cannot afford a hanging column. */
const NARROW = { time: 58, level: 43, padding: 6, indent: 12 };
const FONT = `${theme.font.body} ${theme.font.family}`;
const JOINER = "⁠";

// ---------------------------------------------------------------- 量字符、折行

let measureContext: CanvasRenderingContext2D | null = null;
let widths = new Map<string, number>();

function charWidth(char: string) {
  let width = widths.get(char);
  if (width === undefined) {
    if (!measureContext) {
      measureContext = document.createElement("canvas").getContext("2d");
    }
    if (!measureContext) {
      return 8;
    }
    measureContext.font = FONT;
    width = char === "\t" ? measureContext.measureText("    ").width : measureContext.measureText(char).width;
    widths.set(char, width);
  }
  return width;
}

/** 一条日志折成的视觉行：每行在消息里的 [起, 止) 下标。 */
type Rows = readonly (readonly [start: number, end: number])[];

/** 首行和续行能用的宽度可以不一样。 / The first row and the ones after it may differ in width. */
function wrap(message: string, firstWidth: number, restWidth: number): Rows {
  const rows: [number, number][] = [];
  let start = 0;
  let width = 0;
  let lastSpace = -1;
  let index = 0;
  while (index < message.length) {
    const code = message.codePointAt(index) ?? 0;
    const char = String.fromCodePoint(code);
    if (char === "\n") {
      rows.push([start, index]);
      start = index + 1;
      width = 0;
      lastSpace = -1;
      index += 1;
      continue;
    }
    const step = charWidth(char);
    if (width + step > (rows.length === 0 ? firstWidth : restWidth) && index > start) {
      // 最近二十几个字符里有空格就在空格后面断，没有就硬断。
      const cut = lastSpace > start && index - lastSpace < 28 ? lastSpace + 1 : index;
      rows.push([start, cut]);
      start = cut;
      width = 0;
      for (let back = cut; back < index; back += 1) {
        width += charWidth(message[back]);
      }
      lastSpace = -1;
    }
    if (char === " ") {
      lastSpace = index;
    }
    width += step;
    index += char.length;
  }
  rows.push([start, message.length]);
  return rows;
}

// ---------------------------------------------------------------- 样式

const Frame = styled(Well)<{ $columns: typeof WIDE }>`
  --time-width: ${({ $columns }) => $columns.time}px;
  --level-width: ${({ $columns }) => $columns.level}px;
  --log-padding: ${({ $columns }) => $columns.padding}px;
  --log-indent: ${({ $columns }) => $columns.indent}px;
  --log-label: ${({ $columns, theme }) => $columns === NARROW ? theme.font.tiny : theme.font.body};
  position: relative;
  display: flex;
  flex: 1;
  min-height: 0;
`;

const Scroller = styled.div`
  flex: 1;
  min-width: 0;
  overflow-x: hidden;
  overflow-y: auto;
  scrollbar-gutter: stable;
  overflow-anchor: none;
  user-select: text;

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
    outline-offset: -2px;
  }
`;

const Spacer = styled.div`
  position: relative;
  overflow: hidden;
`;

const Window = styled.div`
  position: absolute;
  top: 0;
  right: 0;
  left: 0;
  will-change: transform;
`;

const TINT: Partial<Record<LogLevel, string>> = {
  ERROR: "rgba(255, 85, 85, 0.13)",
  WARN: "rgba(255, 170, 0, 0.09)",
};

const Row = styled.div`
  height: ${ROW}px;
  padding: 0 var(--log-padding);
  line-height: ${ROW}px;
  white-space: pre;
  tab-size: 4;
`;

const Time = styled.span`
  display: inline-block;
  width: var(--time-width);
  font-size: var(--log-label);
  color: ${({ theme }) => theme.color.textFaint};
`;

const Level = styled.span`
  display: inline-block;
  width: var(--level-width);
  font-size: var(--log-label);
`;

const Indent = styled.span`
  display: inline-block;
  width: var(--log-indent);
`;

const Mark = styled.mark`
  background: ${({ theme }) => theme.light ? "#ffe47d" : theme.color.gold};
  color: #1a1400;
`;

const Empty = styled.div`
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: var(--gap);
  padding: 0 24px;
  color: ${({ theme }) => theme.color.textDim};
  text-align: center;
  ${appear}
`;

const MESSAGE_COLOR: Partial<Record<LogLevel, string>> = { ERROR: "#ffc2bc", WARN: "#ffe4ad" };

// ---------------------------------------------------------------- 一个视觉行

interface VisualRowProps {
  line: LogLine;
  start: number;
  end: number;
  first: boolean;
  query: string;
}

/** 把一段文字里命中搜索词的部分标出来。命中跨了折行也没关系：按整条消息找，再和这一行求交。 */
function highlight(message: string, start: number, end: number, query: string): ReactNode {
  const text = message.slice(start, end);
  if (query.length === 0) {
    return text;
  }
  const haystack = message.toLowerCase();
  const parts: ReactNode[] = [];
  let cursor = start;
  let from = Math.max(0, start - query.length + 1);
  for (;;) {
    const found = haystack.indexOf(query, from);
    if (found < 0 || found >= end) {
      break;
    }
    const markStart = Math.max(found, start);
    const markEnd = Math.min(found + query.length, end);
    if (markEnd > markStart) {
      if (markStart > cursor) {
        parts.push(message.slice(cursor, markStart));
      }
      parts.push(<Mark key={markStart}>{message.slice(markStart, markEnd)}</Mark>);
      cursor = markEnd;
    }
    from = found + query.length;
  }
  if (parts.length === 0) {
    return text;
  }
  if (cursor < end) {
    parts.push(message.slice(cursor, end));
  }
  return parts;
}

const VisualRow = memo(function VisualRow({ line, start, end, first, query }: VisualRowProps) {
  const theme = useTheme();
  return (
    <Row style={{ background: TINT[line.level], color: theme.light ? theme.color.text : MESSAGE_COLOR[line.level] }}>
      {first ? (
        <>
          <Time>{formatClock(line.timestampMs)} </Time>
          <Level style={{ color: theme.log[line.level] }}>{line.level} </Level>
        </>
      ) : (
        <>
          {JOINER}
          <Indent />
        </>
      )}
      {highlight(line.message, start, end, query)}
    </Row>
  );
});

// ---------------------------------------------------------------- 列表

interface LogViewProps {
  lines: LogLine[];
  /** 搜索词，已经转成小写；空串表示不搜索。 */
  query: string;
  follow: boolean;
  onFollowChange?: (follow: boolean) => void;
  /** 翻旧日志：快到头、快到底时再取一页，取来的接上去也不动正在看的那几行。 / Paging through an old log. */
  pages?: { earlier: () => void; later: () => void; goTo: { id: number } | null };
  containsPrivateValue: (message: string) => boolean;
  empty: ReactNode;
  /** 浮在日志底部的按钮，不占一行，出现和消失都不会顶动日志。 */
  overlay?: ReactNode;
}

const Overlay = styled.div`
  position: absolute;
  right: 24px;
  bottom: 10px;
  z-index: 1;
`;

/** 头一条满足 `reached` 的在第几个；前面的都不满足，后面的都满足。没有就是总数。 */
function lineAt(lines: LogLine[], reached: (line: LogLine, index: number) => boolean) {
  let low = 0;
  let high = lines.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (reached(lines[middle], middle)) high = middle;
    else low = middle + 1;
  }
  return low;
}

// 同一窗口切回控制台时复用折行，淘汰的日志随对象回收。 / Reuse wrapping across page switches.
const cachedRows = new WeakMap<LogLine, { width: number; rows: Rows }>();

export function LogView({ lines, query, follow, onFollowChange, pages, containsPrivateValue, empty, overlay }: LogViewProps) {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [viewport, setViewport] = useState({ width: 0, height: 0 });
  const [scrollTop, setScrollTop] = useState(0);
  /** 字体就绪后再按真实字宽折行。 / Wait for the final font metrics. */
  const [fontReady, setFontReady] = useState(() => document.fonts.check(FONT));
  const followRef = useRef(follow);
  followRef.current = follow;

  useEffect(() => {
    if (fontReady) return;
    let disposed = false;
    void document.fonts.ready.then(() => {
      if (!disposed) {
        widths = new Map();
        setFontReady(true);
      }
    });
    return () => {
      disposed = true;
    };
  }, [fontReady]);

  // 列宽变了（窗口缩放、拖分隔条）要重新折行；拖动时一帧只算一次。
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) {
      return;
    }
    let frame = 0;
    const observer = new ResizeObserver(([entry]) => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() =>
        setViewport({
          width: Math.round(entry.contentRect.width),
          height: Math.round(entry.contentRect.height),
        }),
      );
    });
    observer.observe(scroller);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  }, []);

  const columns = viewport.width < 440 ? NARROW : WIDE;
  const rowWidth = viewport.width - columns.padding * 2;
  const firstWidth = rowWidth - columns.time - columns.level;
  const restWidth = rowWidth - columns.indent;

  const { offsets, total } = useMemo(() => {
    if (firstWidth <= 0 || !fontReady) {
      return { offsets: new Int32Array(1), total: 0 };
    }
    const result = new Int32Array(lines.length + 1);
    let sum = 0;
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index];
      let cached = cachedRows.get(line);
      if (cached?.width !== viewport.width) {
        cached = { width: viewport.width, rows: wrap(line.message, firstWidth, restWidth) };
        cachedRows.set(line, cached);
      }
      sum += cached.rows.length;
      result[index + 1] = sum;
    }
    return { offsets: result, total: sum };
  }, [lines, viewport.width, firstWidth, restWidth, fontReady]);

  // 暂停时父组件保留原始日志，实时缓存淘汰旧行也不会移走正在阅读的内容。
  const paging = pages !== undefined;
  const goTo = pages?.goTo ?? null;
  /** 旧日志里正看着的最上面一行，和它露出来多少。 / The line at the top of the view and its offset. */
  const anchor = useRef<{ id: number; past: number } | null>(null);
  const went = useRef<typeof goTo>(null);
  useLayoutEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    if (paging) {
      const jump = goTo && went.current !== goTo;
      const target = jump ? { id: goTo.id, past: 0 } : anchor.current;
      // 行号从小到大，被级别筛掉了就落在它后面那一条。 / Ids ascend; a filtered line gives way to the next.
      const index = target ? lineAt(lines, (line) => line.id >= target.id) : lines.length;
      if (target && total > 0) {
        went.current = goTo;
        if (index < lines.length) scroller.scrollTop = offsets[index] * ROW + target.past;
        else if (jump) scroller.scrollTop = scroller.scrollHeight;
      }
      setScrollTop(scroller.scrollTop);
      return;
    }
    if (follow) {
      scroller.scrollTop = scroller.scrollHeight;
    } else {
      setScrollTop(scroller.scrollTop);
    }
  }, [follow, offsets, viewport.height, paging, goTo, lines, total]);

  useEffect(() => {
    // 刚接上一页时位置已经挪好了，`scrollTop` 这个状态还没跟上，所以问滚动条本身。 / The state lags a prepend.
    const at = scrollerRef.current?.scrollTop ?? 0;
    if (!pages || !total || !viewport.height) return;
    if (at < viewport.height) pages.earlier();
    if (total * ROW - at - viewport.height < viewport.height * 2) pages.later();
  }, [pages, total, scrollTop, viewport.height]);

  const pause = useCallback(() => {
    if (followRef.current) {
      followRef.current = false;
      onFollowChange?.(false);
    }
  }, [onFollowChange]);

  const onScroll = () => {
    const scroller = scrollerRef.current;
    if (!scroller) {
      return;
    }
    if (!followRef.current) setScrollTop(scroller.scrollTop);
    if (paging) {
      const row = Math.floor(scroller.scrollTop / ROW);
      const index = lineAt(lines, (_, at) => offsets[at + 1] > row);
      anchor.current = index < lines.length ? { id: lines[index].id, past: scroller.scrollTop - offsets[index] * ROW } : null;
      return;
    }
    // 日志框刚变高变矮、还没重新贴到底，不是人在翻。 / The view was resized, nobody scrolled.
    if (followRef.current && scroller.clientHeight !== viewport.height) return;
    const atBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 1;
    // Filtering or resizing may clamp the offset. Resume only when scrolling down to the end.
    if (atBottom && !followRef.current && scroller.scrollTop > scrollTop) {
      followRef.current = true;
      onFollowChange?.(true);
    } else if (!atBottom && followRef.current && total * ROW > scroller.clientHeight) {
      // 用户自己往上翻了（拖滚动条、按键）：停下跟随，不和新日志抢滚动位置。
      pause();
    }
  };

  const onCopy = (event: ClipboardEvent<HTMLDivElement>) => {
    const text = window.getSelection()?.toString() ?? "";
    if (text.length === 0) {
      return;
    }
    event.preventDefault();
    const selected = text
      .replaceAll(`\n${JOINER}`, "")
      .replaceAll(JOINER, "")
      .replace(/[ \t]+$/gm, "");
    event.clipboardData.setData("text/plain", protectLog(selected, containsPrivateValue));
  };

  // 跟随时先画出新尾行，避免大批量追加时等滚动事件才补画。 / Paint the tail before the scroll event.
  const bottom = Math.max(0, total * ROW - viewport.height);
  const top = follow ? bottom : Math.min(scrollTop, bottom);
  const firstRow = Math.max(0, Math.floor(top / ROW) - OVERSCAN);
  const lastRow = Math.min(total, Math.ceil((top + viewport.height) / ROW) + OVERSCAN);
  const rows: ReactNode[] = [];
  if (total > 0) {
    // 二分找到第一条露出来的日志，再往后数。
    for (let index = lineAt(lines, (_, at) => offsets[at + 1] > firstRow); index < lines.length && offsets[index] < lastRow; index += 1) {
      const line = lines[index];
      const wrapped = cachedRows.get(line)?.rows ?? [[0, line.message.length] as const];
      for (let part = 0; part < wrapped.length; part += 1) {
        const row = offsets[index] + part;
        if (row < firstRow || row >= lastRow) {
          continue;
        }
        rows.push(
          <VisualRow
            key={`${line.id}:${part}`}
            line={line}
            start={wrapped[part][0]}
            end={wrapped[part][1]}
            first={part === 0}
            query={query}
          />,
        );
      }
    }
  }

  return (
    <Frame $columns={columns}>
      <Scroller
        ref={scrollerRef}
        role="log"
        aria-label="服务器日志"
        tabIndex={0}
        onScroll={onScroll}
        onWheel={(event) => {
          const scroller = event.currentTarget;
          if (event.deltaY < 0 && scroller.scrollHeight > scroller.clientHeight) {
            pause();
          }
        }}
        onCopy={onCopy}
      >
        <Spacer style={{ height: total * ROW }}>
          <Window style={{ transform: `translate3d(0, ${firstRow * ROW}px, 0)` }}>{rows}</Window>
        </Spacer>
      </Scroller>
      {lines.length === 0 ? <Empty>{empty}</Empty> : overlay && <Overlay>{overlay}</Overlay>}
    </Frame>
  );
}
