import { type ClipboardEvent, type KeyboardEvent, memo, type MouseEvent, type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import type { LogLine } from "../../api";
import { formatClock, formatDay, formatSeconds } from "../../i18n";
import { usePhone } from "../../theme";
import { media, onDark } from "../../ui";
import { type Cut, firstFrom, setFont, wrap } from "./wrap";

/** 一行画成什么颜色。 / What a line is. */
export type Tone = "chat" | "door" | "me" | "reply" | "warn" | "bad" | "info" | "faint";

const ROW = 26;
const SPARE = 6;
const PAD = 16;
/** 看不见的字，放在折出来的行开头，复制时连同换行去掉，贴出来还是一行。 / Marks a wrapped row for copying. */
const JOINER = "\u2060";
const DAY = 86_400_000;

const Box = styled.div`
  position: relative;
  min-width: 0;
  min-height: 0;
  border: 2px solid #000000;
  background: rgb(0 0 0 / 0.62);
  ${onDark}
`;

const Scroller = styled.div`
  position: absolute;
  inset: 0;
  overflow: hidden auto;
  overflow-anchor: none;
  overscroll-behavior: contain;
  scrollbar-gutter: stable;
  user-select: text;
  -webkit-user-select: text;
  /* 和量字宽时一样：不收紧、数字不另排。 / The way the widths are measured. */
  font-kerning: none;
  font-variant-numeric: normal;
  font-variant-ligatures: none;

  &:focus-visible {
    outline-offset: -4px;
  }
`;

const Space = styled.div`
  position: relative;
  overflow: hidden;
`;

const Sheet = styled.div`
  position: absolute;
  inset: 0 0 auto;
`;

const Row = styled.div`
  height: ${ROW}px;
  padding: 0 ${PAD}px;
  line-height: ${ROW}px;
  white-space: pre;
  tab-size: 4;
  color: #a8abb5;

  & > time,
  & > i {
    display: inline-block;
    width: var(--time);
    color: #9a9eaa;
    font-style: normal;
  }

  &[data-tone="chat"] { color: #ffffff; }
  &[data-tone="door"] { color: #ffff55; }
  &[data-tone="me"] { color: #7fd8ff; }
  &[data-tone="reply"] { color: #c9e6f5; }
  &[data-tone="warn"] { color: #ffc84a; background: rgb(255 170 0 / 0.08); }
  &[data-tone="bad"] { color: #ff8a7a; background: rgb(255 85 85 / 0.12); }
  &[data-tone="faint"] { color: #8d919d; }

  ${media.mouse} {
    [data-pick] &[data-line]:hover { background: rgb(255 255 255 / 0.1); }
  }

  &[data-on] {
    background: var(--chosen);
  }

  & > mark {
    background: #ffd83d;
    color: #1a1400;
    text-shadow: none;
  }

  &[data-day] {
    color: var(--gold);
    text-align: center;
  }
`;

const Hint = styled.div`
  position: absolute;
  inset: 0;
  display: grid;
  place-items: center;
  overflow: auto;
`;

const Over = styled.div`
  position: absolute;
  right: 26px;
  bottom: 12px;
  z-index: 1;
`;

/** 找到的字标出来。跨了折行也标得对：按整条找，再和这一行求交。 / Matches may span wrapped rows. */
function marked(text: string, from: number, to: number, query: string): ReactNode {
  if (!query) return text.slice(from, to);
  const low = text.toLowerCase();
  const parts: ReactNode[] = [];
  let done = from;
  for (let at = low.indexOf(query, Math.max(0, from - query.length + 1)); at >= 0 && at < to; at = low.indexOf(query, at + query.length)) {
    const start = Math.max(at, from);
    const end = Math.min(at + query.length, to);
    if (end <= start) continue;
    if (start > done) parts.push(text.slice(done, start));
    parts.push(<mark key={start}>{text.slice(start, end)}</mark>);
    done = end;
  }
  return parts.length ? [...parts, text.slice(done, to)] : text.slice(from, to);
}

interface PieceProps {
  line: LogLine;
  from: number;
  to: number;
  query: string;
  tone: Tone;
  on: boolean;
  short: boolean;
}
const Piece = memo(function Piece({ line, from, to, query, tone, on, short }: PieceProps) {
  return (
    <Row data-line={line.id} data-tone={tone} data-on={on ? "" : undefined}>
      {from === 0 ? <time>{(short ? formatClock : formatSeconds)(line.timestampMs)} </time> : <>{JOINER}<i /></>}
      {marked(line.message, from, to, query)}
    </Row>
  );
});

/** 第几行上的是第几条。 / Which line a row belongs to. */
function indexAt(rows: Int32Array, row: number) {
  let low = 0;
  let high = Math.max(0, rows.length - 2);
  while (low < high) {
    const middle = (low + high) >> 1;
    if (rows[middle + 1] > row) high = middle;
    else low = middle + 1;
  }
  return low;
}

const cuts = new WeakMap<LogLine, { width: number; font: number; cut: Cut }>();

export interface LinesProps {
  /** 读屏念的名字。 */
  label: string;
  /** 编号从小到大。 */
  lines: readonly LogLine[];
  toneOf: (line: LogLine) => Tone;
  /** 要标出来的字，已经转成小写。 */
  query: string;
  /** 跟着最新的走。不是实时的就给 false，也不给 `onFollow`。 */
  follow: boolean;
  onFollow?: (follow: boolean) => void;
  /** 选中的那一条。 */
  picked: number | null;
  onPick: (id: number | null) => void;
  /** 换一个值就跳到这一条，放在正中间。 / A new object scrolls to that line. */
  goTo?: { id: number } | null;
  /** 快到顶、快到底了，去取更多。 */
  onTop?: () => void;
  onEnd?: () => void;
  empty: ReactNode;
  /** 浮在右下角的按钮。 */
  over?: ReactNode;
  protect: (text: string) => string;
}

export function Lines({ label, lines, toneOf, query, follow, onFollow, picked, onPick, goTo, onTop, onEnd, empty, over, protect }: LinesProps) {
  const own = useRef<HTMLDivElement>(null);
  const phone = usePhone();
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [top, setTop] = useState(0);
  /** 字体来了几次，来一次重折一次。 */
  const [fonts, setFonts] = useState(0);
  const following = useRef(follow);
  following.current = follow;
  /** 不跟随时，最上面露出来的是哪一条、滚过了它多少。前面多了、少了几条，画面都不动。 */
  const anchor = useRef<{ id: number; past: number } | null>(null);

  useLayoutEffect(() => {
    const box = own.current!;
    const look = () => setSize((old) => (old.width === box.clientWidth && old.height === box.clientHeight ? old : { width: box.clientWidth, height: box.clientHeight }));
    setFont(box);
    look();
    const watch = new ResizeObserver(look);
    watch.observe(box);
    // 整份字体按需才来，来了以后字宽可能不一样。 / The full font arrives on demand and may be wider.
    const arrived = () => {
      setFont(box, true);
      setFonts((count) => count + 1);
    };
    document.fonts.addEventListener("loadingdone", arrived);
    return () => {
      watch.disconnect();
      document.fonts.removeEventListener("loadingdone", arrived);
    };
  }, []);

  const time = phone ? 54 : 84;
  // 留两像素：浏览器把整行一起排，和一个个字加起来差一点点。 / Shaped text differs by a hair from the sum.
  const room = size.width - PAD * 2 - time - 2;

  /** 第 i 条从第几行开始；换了一天的那条前面多一行日期。 */
  const { rows, days } = useMemo(() => {
    const rows = new Int32Array(lines.length + 1);
    const days = new Set<number>();
    if (room <= 0) return { rows, days };
    let sum = 0;
    let from = 0;
    let to = 0;
    const today = new Date().setHours(0, 0, 0, 0);
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index];
      if (line.timestampMs < from || line.timestampMs >= to) {
        const first = to === 0;
        from = new Date(line.timestampMs).setHours(0, 0, 0, 0);
        to = new Date(from + DAY * 1.5).setHours(0, 0, 0, 0);
        if (!first || from !== today) {
          days.add(index);
          sum += 1;
          rows[index] = sum;
        }
      }
      let cached = cuts.get(line);
      if (cached?.width !== room || cached.font !== fonts) cuts.set(line, (cached = { width: room, font: fonts, cut: wrap(line.message, room) }));
      sum += cached.cut.length / 2;
      rows[index + 1] = sum;
    }
    return { rows, days };
  }, [lines, room, fonts]);
  const total = rows[lines.length] * ROW;
  const bottom = Math.max(0, total - size.height);

  const lineAt = (row: number) => indexAt(rows, row);
  /** 上一次画的是哪几条、滚到了哪。 */
  const drawn = useRef({ lines, rows, top: 0 });
  const hold = (at: number, by = { lines, rows }) => {
    const index = indexAt(by.rows, Math.floor(at / ROW));
    anchor.current = by.lines[index] ? { id: by.lines[index].id, past: at - by.rows[index] * ROW } : null;
    drawn.current = { lines, rows, top: at };
  };

  useLayoutEffect(() => {
    const box = own.current!;
    // 刚滚过、事件还没来就又添了几条：按添之前的样子认人滚到了哪，不然会被拽回去。
    // Scrolled, but the event has yet to come: read the position by the old rows, or it would jump back.
    const { top: before, ...old } = drawn.current;
    const clamped = before > box.scrollTop && box.scrollHeight - box.clientHeight - box.scrollTop < 1;
    if (!follow && anchor.current && Math.abs(box.scrollTop - before) >= 1 && !clamped) hold(box.scrollTop, old);
    if (follow) box.scrollTop = box.scrollHeight;
    else if (anchor.current) {
      const index = firstFrom(lines, anchor.current.id);
      const same = lines[index]?.id === anchor.current.id;
      const to = (rows[Math.min(index, lines.length)] ?? 0) * ROW + (same ? anchor.current.past : 0);
      if (Math.abs(box.scrollTop - to) >= 1) box.scrollTop = to;
    }
    if (follow) return;
    setTop(box.scrollTop);
    hold(box.scrollTop);
  }, [follow, rows, size.height]);

  // 要跳到的那条可能还没取来，来了再跳。 / The line may still be on its way.
  const gone = useRef<object | null>(null);
  useLayoutEffect(() => {
    if (!goTo || gone.current === goTo || !size.height || !lines.length) return;
    const index = firstFrom(lines, goTo.id);
    if (index >= lines.length) return;
    gone.current = goTo;
    const box = own.current!;
    box.scrollTop = Math.max(0, rows[index] * ROW - size.height / 3);
    setTop(box.scrollTop);
    hold(box.scrollTop);
  }, [goTo, rows, size.height]);

  const near = size.height * 2;
  useEffect(() => {
    if (!size.height || follow) return;
    if (top < near) onTop?.();
    if (top > bottom - near) onEnd?.();
  }, [top, bottom, lines, size.height, follow, onTop, onEnd]);

  const pause = () => {
    if (!following.current || !onFollow || !bottom) return;
    following.current = false;
    hold(own.current!.scrollTop);
    onFollow(false);
  };
  const scrolled = () => {
    const box = own.current!;
    const end = box.scrollHeight - box.clientHeight - box.scrollTop < 1;
    if (following.current) {
      // 是框刚被底下的结果挤矮了，不是人往上翻，量好新的高度会自己回到底。
      // The box has just been squeezed by the results below it and returns to the end once measured.
      if (end || box.clientHeight !== size.height) return;
      // 拖滚动条、按键往上翻了。 / Scrolled up by the bar or the keyboard.
      pause();
    }
    hold(box.scrollTop);
    if (end && box.scrollTop > top && onFollow) {
      following.current = true;
      onFollow(true);
    }
    setTop(box.scrollTop);
  };

  const at = follow ? bottom : Math.min(top, bottom);
  const from = Math.max(0, Math.floor(at / ROW) - SPARE);
  const to = Math.min(rows[lines.length], Math.ceil((at + size.height) / ROW) + SPARE);
  const shown: ReactNode[] = [];
  for (let index = lineAt(from); index < lines.length && rows[index] - 1 < to && total; index += 1) {
    const line = lines[index];
    if (days.has(index) && rows[index] - 1 >= from) shown.push(<Row key={`day-${line.id}`} data-day>{formatDay(line.timestampMs)}</Row>);
    const { cut } = cuts.get(line)!;
    for (let part = 0; part < cut.length; part += 2) {
      const row = rows[index] + part / 2;
      if (row < from || row >= to) continue;
      shown.push(
        <Piece key={`${line.id}:${part}`} line={line} from={cut[part]} to={cut[part + 1]} query={query} tone={toneOf(line)} on={line.id === picked} short={phone} />,
      );
    }
  }

  const click = (event: MouseEvent) => {
    // 在选字，不是在点。 / Selecting text is not picking a line.
    if (window.getSelection()?.toString()) return;
    const row = (event.target as Element).closest<HTMLElement>("[data-line]");
    if (!row) return onPick(null);
    const id = Number(row.dataset.line);
    pause();
    onPick(id === picked ? null : id);
  };
  /** 回车挑中看得见的最后一条，再用上下键走。没挑中时上下键照常滚。 */
  const keys = (event: KeyboardEvent) => {
    if (event.target !== event.currentTarget || event.ctrlKey || event.metaKey || event.altKey) return;
    const index = picked === null ? -1 : firstFrom(lines, picked);
    const next = picked === null
      ? event.key === "Enter" ? lineAt(Math.floor((at + size.height) / ROW) - 1) : -1
      : event.key === "ArrowUp" ? index - 1 : event.key === "ArrowDown" ? index + 1 : -1;
    if (event.key === "Escape" && picked !== null) {
      event.preventDefault();
      return onPick(null);
    }
    if (!lines[next]) return;
    event.preventDefault();
    pause();
    onPick(lines[next].id);
    const box = own.current!;
    const high = rows[next] * ROW;
    if (high < box.scrollTop) box.scrollTop = high;
    else if (rows[next + 1] * ROW > box.scrollTop + size.height) box.scrollTop = rows[next + 1] * ROW - size.height;
  };
  const copy = (event: ClipboardEvent) => {
    const text = window.getSelection()?.toString() ?? "";
    if (!text) return;
    event.preventDefault();
    event.clipboardData.setData("text/plain", protect(text.replaceAll(`\n${JOINER}`, "").replaceAll(JOINER, "").replace(/[ \t]+$/gm, "")));
  };

  return (
    <Box data-pick="">
      <Scroller
        ref={own}
        role="log"
        aria-live="off"
        aria-label={label}
        tabIndex={0}
        style={{ "--time": `${time}px` } as object}
        onScroll={scrolled}
        onWheel={(event) => event.deltaY < 0 && pause()}
        onClick={click}
        onKeyDown={keys}
        onCopy={copy}
      >
        <Space style={{ height: total }}>
          <Sheet style={{ transform: `translateY(${from * ROW}px)` }}>{shown}</Sheet>
        </Space>
      </Scroller>
      {lines.length === 0 ? <Hint>{empty}</Hint> : over && <Over>{over}</Over>}
    </Box>
  );
}
