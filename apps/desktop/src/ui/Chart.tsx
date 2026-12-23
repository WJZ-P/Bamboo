import {
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import styled from "styled-components";

import { formatClock, formatDay, formatWhen, t } from "../i18n";
import { cssColor, useColorMode, usePhone } from "../theme";
import { Pixel, Tag, Unseen } from "./Display";

/**
 * 一根时间轴，几条线对齐挂在下面。画布上画形状，字都是真的字；没有动画循环，来了新数据才画一次。
 *
 * - 每条线是一级一级的台阶，第 i 格是 `from + i * step` 起的那一段；`null` 是断档，线断开。
 * - 有上限的那条画一道虚线，超过的那一截换成珊瑚色。
 * - 鼠标停在哪、左右键走到哪，旁边写出那一格的几个数。读屏先听到一句摘要，再一格一格听。
 *
 * One time axis with aligned lanes under it. Shapes are on a canvas, words are real text, and it
 * paints only when data arrives. Gaps break the line, whatever passes the limit turns coral, and the
 * pointer or the arrow keys read any point.
 */
export interface ChartLane {
  id: string;
  /** 「每刻耗时」「人数」。 */
  name: string;
  values: readonly (number | null)[];
  /** 同一格里最高的，画成淡的一层，读数里跟在后面。 */
  peaks?: readonly (number | null)[];
  /** 读数和摘要里怎么写：11.6 毫秒。 */
  format: (value: number) => string;
  /** 名字底下写的现在值；不给就用最后一格，那时没开着就不写。 */
  now?: string | null;
  /** 左边的刻度写什么，缺省只写数。 */
  tick?: (value: number) => string;
  /** 竖着最高到多少；不给就按数据挑个整的。 */
  max?: number;
  limit?: { value: number; label: string };
  /** 多高。缺省第一条占大头，别的 56。 */
  height?: number;
}

export interface ChartSpan {
  id: string;
  fromMs: number;
  /** 还没结束就是空的。 */
  toMs: number | null;
  /** 读屏念的，也是悬停提示：「21:05 卡了 2 分钟，在生成新区块」。 */
  label: string;
  /** 选中时顶上那块牌子写什么：「卡了 2 分钟」。 */
  flag: string;
  /** 指到这一段时，读数最下面多写一句：「在生成新区块」。 */
  reason?: string;
}

export interface ChartProps {
  /** 这张图是什么：「过去 24 小时的每刻耗时、人数和内存」。 */
  label: string;
  from: number;
  step: number;
  lanes: readonly ChartLane[];
  /** 轴上标出来的几段：卡过的几次。点得到。 */
  spans?: readonly ChartSpan[];
  selected?: string | null;
  onSelect?: (id: string | null) => void;
  /** 断档的地方写什么：「没开服」。 */
  gap?: string;
  /** 读屏听到的一句；不给就从数据里算。 */
  summary?: string;
  /** 第一条多高，缺省 200。 */
  height?: number;
  className?: string;
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
/** 隔多久写一个时间，和底下一格深一格浅的多长。 */
const SCALES = [
  [MINUTE, MINUTE / 2],
  [2 * MINUTE, MINUTE],
  [5 * MINUTE, 2.5 * MINUTE],
  [10 * MINUTE, 5 * MINUTE],
  [20 * MINUTE, 10 * MINUTE],
  [30 * MINUTE, 15 * MINUTE],
  [HOUR, HOUR / 2],
  [2 * HOUR, HOUR],
  [3 * HOUR, HOUR],
  [6 * HOUR, 3 * HOUR],
  [12 * HOUR, 6 * HOUR],
  [DAY, DAY / 2],
  [2 * DAY, DAY],
] as const;

const TOP = 64;
const RULER = 30;
const GUTTER = 132;

const Frame = styled.div`
  position: relative;
  min-width: 0;
`;

const Plot = styled.div`
  position: relative;
  height: 100%;
  margin-left: var(--gutter);
  touch-action: pan-y;

  &:focus-visible {
    outline-offset: 4px;
  }

  & > canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
`;

const Name = styled.div`
  position: absolute;
  left: 0;
  display: grid;
  line-height: 20px;
  pointer-events: none;

  & > b {
    font-weight: 500;
  }

  & > span {
    color: var(--dim);
    font-size: 13px;
  }

  &[data-flat] {
    display: flex;
    gap: 12px;
  }
`;

const Mark = styled.span`
  position: absolute;
  left: 0;
  color: var(--dim);
  font-size: 12px;
  line-height: 18px;
  text-align: right;
  white-space: nowrap;
  pointer-events: none;
`;

const Hour = styled(Pixel)`
  position: absolute;
  top: 40px;
  color: var(--dim);
  white-space: nowrap;
  pointer-events: none;
`;

const Limit = styled.span`
  position: absolute;
  color: var(--dim);
  font-size: 12px;
  line-height: 16px;
  white-space: nowrap;
  pointer-events: none;
`;

const Gone = styled.span`
  position: absolute;
  overflow: hidden;
  color: var(--dim);
  text-overflow: ellipsis;
  white-space: nowrap;
  pointer-events: none;
`;

const Segment = styled.button`
  position: absolute;
  top: 26px;
  height: 12px;
  background: var(--coral);

  /* 看着细，上下左右多出一圈能点。 */
  &::after {
    content: "";
    position: absolute;
    inset: -14px -10px -12px;
  }

  &:hover,
  &[aria-pressed="true"] {
    top: 24px;
    height: 16px;
  }
`;

const Flag = styled(Tag)`
  position: absolute;
  top: 0;
  left: 0;
  pointer-events: none;
`;

const Cross = styled.i`
  position: absolute;
  top: 34px;
  bottom: 0;
  width: 1px;
  background: var(--text);
  pointer-events: none;
`;

const Dot = styled.i`
  position: absolute;
  width: 8px;
  height: 8px;
  margin: -4px;
  background: var(--wave);
  outline: 2px solid var(--panel);
  pointer-events: none;

  &[data-over] {
    background: var(--coral);
  }
`;

const Tip = styled.div`
  position: absolute;
  top: 76px;
  z-index: 2;
  min-width: 148px;
  padding: 8px 12px;
  background: var(--deep);
  outline: 2px solid var(--line);
  font-size: 13px;
  line-height: 20px;
  white-space: nowrap;
  pointer-events: none;

  & > p {
    color: var(--dim);
  }

  & > p:last-child:not(:first-child) {
    color: var(--coral);
  }

  & > dl {
    display: grid;
    grid-template-columns: auto auto;
    justify-content: start;
    gap: 0 12px;
  }

  dt {
    font-weight: 600;
  }

  dd {
    color: var(--dim);
  }
`;

interface Laid {
  lane: ChartLane;
  top: number;
  height: number;
  max: number;
  ticks: readonly number[];
  y: (value: number) => number;
}

const known = (values: readonly (number | null)[]) => values.filter((value) => value !== null);

/** 挑一个比它大的整数：1、2、5 乘上十的几次方。 */
function nice(value: number) {
  if (value <= 0) return 1;
  const unit = 10 ** Math.floor(Math.log10(value));
  return ([1, 2, 5, 10].find((k) => k * unit >= value) ?? 10) * unit;
}

/** 竖着到多高、刻度写在哪。有上限的总让上限看得见，偶尔冒出来的尖顶到头就行，不把别的压扁。 */
function scaleOf({ values, peaks, max, limit }: ChartLane): { max: number; ticks: readonly number[] } {
  const top = Math.max(0, ...known(values), ...(limit ? [] : known(peaks ?? [])));
  if (limit) {
    const room = max ?? Math.min(limit.value * 4.4, Math.max(limit.value * 1.32, top * 1.15));
    const unit = room > limit.value * 1.5 ? Math.ceil(room / limit.value / 2.5) * limit.value : limit.value / 2;
    const ticks = [];
    for (let at = 0; at <= room; at += unit) ticks.push(at);
    return { max: room, ticks: ticks.includes(limit.value) ? ticks : [...ticks, limit.value] };
  }
  const round = max ?? nice(top);
  return { max: max ?? Math.max(round, top * 1.05), ticks: [0, round] };
}

/** 从当地的零点起，每隔一段一个。按钟点走，换夏令时那天也还是整点。 */
function hours(from: number, to: number, every: number) {
  const list: number[] = [];
  const day = new Date(from);
  day.setHours(0, 0, 0, 0);
  if (every >= HOUR) {
    for (let h = 0; ; h += every / HOUR) {
      const at = new Date(day.getFullYear(), day.getMonth(), day.getDate(), h).getTime();
      if (at > to) return list;
      if (at >= from - every) list.push(at);
    }
  }
  for (let at = day.getTime() + Math.floor((from - day.getTime()) / every) * every; at <= to; at += every) list.push(at);
  return list;
}

function summarize(lanes: readonly ChartLane[]) {
  return lanes
    .map((lane) => {
      const values = known(lane.values);
      if (values.length === 0) return t(`${lane.name}没有数据`, `No data for ${lane.name}`);
      const low = lane.format(Math.min(...values));
      const high = lane.format(Math.max(...values, ...known(lane.peaks ?? [])));
      const over = lane.limit && values.filter((value) => value > lane.limit!.value).length / values.length;
      return (
        t(`${lane.name}最低 ${low}，最高 ${high}`, `${lane.name}: lowest ${low}, highest ${high}`) +
        (over ? t(`，有 ${Math.ceil(over * 100)}% 的时间超过上限`, `, over the limit ${Math.ceil(over * 100)}% of the time`) : "")
      );
    })
    .join(t("；", "; "));
}

export function Chart({
  label,
  from,
  step,
  lanes,
  spans = [],
  selected = null,
  onSelect,
  gap,
  summary,
  height = 200,
  className,
}: ChartProps) {
  const id = useId();
  const phone = usePhone();
  const mode = useColorMode();
  const frame = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [width, setWidth] = useState(0);
  const count = Math.max(0, ...lanes.map((lane) => lane.values.length));
  const to = from + count * step;
  const gutter = phone ? 0 : GUTTER;

  useLayoutEffect(() => {
    if (!frame.current) return;
    const watch = new ResizeObserver(([entry]) => setWidth(Math.floor(entry.contentRect.width) - gutter));
    watch.observe(frame.current);
    return () => watch.disconnect();
  }, [gutter]);

  const { laid, tall } = useMemo(() => {
    let y = TOP;
    const laid = lanes.map((lane, index): Laid => {
      const own = lane.height ?? (index === 0 ? height : 56);
      const top = y + (phone ? 24 : 0);
      const { max, ticks } = scaleOf(lane);
      y = top + own + (phone ? 12 : 20);
      return { lane, top, height: own, max, ticks, y: (value) => Math.round(own - (Math.min(value, max) / max) * own) };
    });
    return { laid, tall: y - (phone ? 12 : 20) + 2 };
  }, [lanes, height, phone]);

  const x = (at: number) => Math.round(((at - from) / (to - from || 1)) * width);
  const [every, stripe] = SCALES.find(([every]) => (every / (to - from || 1)) * width >= 84) ?? SCALES[SCALES.length - 1];
  const edges = (span: ChartSpan) => {
    const left = Math.max(0, x(span.fromMs));
    const right = Math.min(width, x(span.toMs ?? to));
    const wide = Math.max(8, right - left);
    return left + wide > width ? [width - wide, width] : [left, left + wide];
  };
  const seen = spans.filter((span) => (span.toMs ?? to) > from && span.fromMs < to);

  useEffect(() => {
    const surface = canvas.current;
    const pen = surface?.getContext("2d");
    if (!surface || !pen || width <= 0) return;
    const ratio = window.devicePixelRatio || 1;
    surface.width = Math.round(width * ratio);
    surface.height = Math.round(tall * ratio);
    pen.scale(ratio, ratio);
    const [wave, coral, line, tick, dim] = (["--wave", "--coral", "--line", "--tick", "--dim"] as const).map(cssColor);
    const box = (color: string, alpha: number, left: number, top: number, wide: number, high: number) => {
      pen.globalAlpha = alpha;
      pen.fillStyle = color;
      pen.fillRect(left, top, wide, high);
    };
    // 卡的那一段从轴上一直透到最底下。
    for (const span of seen) {
      const [left, right] = edges(span);
      box(coral, span.id === selected ? 0.26 : 0.12, left, RULER, right - left, tall - RULER);
    }
    // 刻度一格有一格没有，和地图的图框一样。
    hours(from, to, stripe).forEach((at, index) => {
      if (Math.round(at / stripe) % 2 === 0 || index < 0) {
        const left = Math.max(0, x(at));
        const right = Math.min(width, x(at + stripe));
        if (right > left) box(tick, 1, left, RULER, right - left, 4);
      }
    });
    for (const { lane, top, height, ticks, y } of laid) {
      for (const at of ticks) if (at !== lane.limit?.value) box(line, 0.55, 0, top + y(at), width, 1);
      /** 一段一段的台阶。`each` 拿到每一格的左右边和高度，断开时 `lift` 叫一次。 */
      const walk = (values: readonly (number | null)[], each: (left: number, right: number, y: number, fresh: boolean) => void) => {
        let fresh = true;
        values.forEach((value, index) => {
          if (value === null) fresh = true;
          else {
            each(x(from + index * step), x(from + (index + 1) * step), top + y(value), fresh);
            fresh = false;
          }
        });
      };
      if (lane.peaks) walk(lane.peaks, (left, right, at) => box(wave, 0.22, left, at, right - left, top + height - at));
      walk(lane.values, (left, right, at) => box(wave, 0.12, left, at, right - left, top + height - at));
      if (lane.limit) {
        pen.globalAlpha = 1;
        pen.strokeStyle = dim;
        pen.lineWidth = 1.5;
        pen.setLineDash([6, 4]);
        pen.beginPath();
        pen.moveTo(0, top + y(lane.limit.value));
        pen.lineTo(width, top + y(lane.limit.value));
        pen.stroke();
        pen.setLineDash([]);
      }
      const path = new Path2D();
      walk(lane.values, (left, right, at, fresh) => {
        if (fresh) path.moveTo(left, at);
        else path.lineTo(left, at);
        path.lineTo(right, at);
      });
      const stroke = (color: string, above: number, below: number) => {
        pen.save();
        pen.beginPath();
        pen.rect(0, above, width, below - above);
        pen.clip();
        pen.globalAlpha = 1;
        pen.lineWidth = 2;
        pen.strokeStyle = color;
        pen.stroke(path);
        pen.restore();
      };
      const cut = lane.limit ? top + y(lane.limit.value) : top - 2;
      stroke(wave, cut, top + height + 2);
      if (lane.limit) stroke(coral, top - 2, cut);
    }
    pen.globalAlpha = 1;
    // 颜色从变量里取，明暗换了要重画。 / Repaint on a mode change: the colours are read here.
  });

  const gaps = useMemo(() => {
    const list: [number, number][] = [];
    const values = lanes[0]?.values ?? [];
    let start = -1;
    for (let index = 0; index <= values.length; index += 1) {
      const empty = index < values.length && values[index] === null;
      if (empty && start < 0) start = index;
      if (!empty && start >= 0) {
        list.push([start, index]);
        start = -1;
      }
    }
    return list;
  }, [lanes]);

  const chosen = seen.find((span) => span.id === selected);
  return (
    <Frame ref={frame} className={className} style={{ height: tall, "--gutter": `${gutter}px` } as CSSProperties} data-mode={mode}>
      <Unseen id={`${id}-summary`}>{summary ?? summarize(lanes)}</Unseen>
      {laid.map(({ lane, top, ticks, y }) => {
        const last = lane.values.at(-1);
        const now = lane.now === undefined ? (last == null ? null : lane.format(last)) : lane.now;
        return (
          <div key={lane.id} aria-hidden>
            <Name data-flat={phone ? "" : undefined} style={{ top: phone ? top - 24 : top - 4 }}>
              <b>{lane.name}</b>
              {now && <span>{now}</span>}
            </Name>
            {!phone &&
              ticks.map((at) => (
                <Mark key={at} style={{ top: top + y(at) - 9, width: gutter - 10 }}>
                  {lane.tick?.(at) ?? String(at)}
                </Mark>
              ))}
          </div>
        );
      })}
      <Overlay
        label={label}
        describedBy={`${id}-summary`}
        count={count}
        from={from}
        step={step}
        width={width}
        laid={laid}
        spans={seen}
        onSelect={onSelect}
      >
        <canvas ref={canvas} aria-hidden />
        {width > 0 &&
          hours(from, to, every).map((at) => {
            const left = x(at);
            if (left < 0 || left > width - 34) return null;
            const midnight = new Date(at).getHours() === 0 && new Date(at).getMinutes() === 0;
            return (
              <Hour key={at} small aria-hidden style={{ left }}>
                {every >= DAY ? formatDay(at) : `${formatClock(at).replace(/^0/, "")}${midnight ? ` ${formatDay(at)}` : ""}`}
              </Hour>
            );
          })}
        {laid.map(
          ({ lane, top, y }) =>
            lane.limit && (
              <Limit key={lane.id} aria-hidden style={{ left: phone ? 0 : 8, top: top + y(lane.limit.value) - 20 }}>
                {lane.limit.label}
              </Limit>
            ),
        )}
        {gap &&
          laid[0] &&
          gaps.map(([start, end]) => {
            const left = x(from + start * step);
            const wide = x(from + end * step) - left;
            return (
              wide > 72 && (
                <Gone key={start} style={{ left: left + 16, top: laid[0].top + 12, maxWidth: wide - 24 }}>
                  {gap}
                </Gone>
              )
            );
          })}
        {seen.map((span) => {
          const [left, right] = edges(span);
          return (
            <Segment
              key={span.id}
              type="button"
              tabIndex={-1}
              aria-label={span.label}
              title={span.label}
              aria-pressed={span.id === selected}
              style={{ left, width: right - left }}
              onClick={() => onSelect?.(span.id === selected ? null : span.id)}
            />
          );
        })}
        {chosen && <Placed at={edges(chosen)} width={width}>{chosen.flag}</Placed>}
      </Overlay>
    </Frame>
  );
}

/** 选中那一段顶上的牌子，居中，但不出左右两边。 */
function Placed({ at: [left, right], width, children }: { at: number[]; width: number; children: ReactNode }) {
  const own = useRef<HTMLSpanElement>(null);
  const [wide, setWide] = useState(0);
  useLayoutEffect(() => setWide(own.current?.offsetWidth ?? 0), [children]);
  const at = Math.max(0, Math.min(width - wide, Math.round((left + right - wide) / 2)));
  return (
    <span ref={own} style={{ position: "absolute", top: 0, left: at }}>
      <Flag tone="bad" style={{ position: "static" }}>
        {children}
      </Flag>
    </span>
  );
}

interface OverlayProps {
  label: string;
  describedBy: string;
  count: number;
  from: number;
  step: number;
  width: number;
  laid: readonly Laid[];
  spans: readonly ChartSpan[];
  onSelect?: (id: string | null) => void;
  children: ReactNode;
}

/** 读数单独一层，指针移动时底下的图不重画。 / Its own layer, so moving the pointer repaints nothing. */
function Overlay({ label, describedBy, count, from, step, width, laid, spans, onSelect, children }: OverlayProps) {
  const plot = useRef<HTMLDivElement>(null);
  const tip = useRef<HTMLDivElement>(null);
  const [at, setAt] = useState(-1);
  const [tipWidth, setTipWidth] = useState(160);
  const start = from + at * step;
  const span = spans.find((span) => start + step > span.fromMs && start < (span.toMs ?? Infinity));
  const points = at < 0 ? [] : laid.map(({ lane }) => ({ lane, value: lane.values[at] ?? null, peak: lane.peaks?.[at] ?? null }));
  const some = points.some((point) => point.value !== null);
  const time = step >= MINUTE ? `${formatWhen(start)} – ${formatClock(start + step)}` : formatWhen(start);
  const read = ({ lane, value, peak }: (typeof points)[number]) =>
    value === null ? "" : lane.format(value) + (peak !== null && peak > value ? t(`，最高 ${lane.format(peak)}`, `, up to ${lane.format(peak)}`) : "");

  useLayoutEffect(() => {
    if (tip.current) setTipWidth(tip.current.offsetWidth);
  }, [at]);

  const point = (event: PointerEvent) => {
    const box = plot.current?.getBoundingClientRect();
    if (box) setAt(Math.max(0, Math.min(count - 1, Math.floor(((event.clientX - box.left) / box.width) * count))));
  };
  const keys = (event: KeyboardEvent) => {
    if (event.target !== event.currentTarget) return;
    const far = Math.max(1, Math.round(count / 24));
    const now = at < 0 ? count - 1 : at;
    const next = {
      ArrowLeft: at < 0 ? now : now - (event.shiftKey ? far : 1),
      ArrowRight: now + (event.shiftKey ? far : 1),
      PageUp: now - far,
      PageDown: now + far,
      Home: 0,
      End: count - 1,
    }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      setAt(Math.max(0, Math.min(count - 1, next)));
    } else if (event.key === "Enter" && span) {
      onSelect?.(span.id);
    } else if (event.key === "Escape" && at >= 0) {
      event.stopPropagation();
      setAt(-1);
    }
  };
  const left = Math.round(((at + 0.5) / (count || 1)) * width);
  return (
    <Plot
      ref={plot}
      role="slider"
      tabIndex={0}
      aria-label={label}
      aria-describedby={describedBy}
      aria-orientation="horizontal"
      aria-valuemin={0}
      aria-valuemax={Math.max(0, count - 1)}
      aria-valuenow={at < 0 ? count - 1 : at}
      aria-valuetext={
        at < 0
          ? t("左右键一格一格看", "Use the arrow keys to read it")
          : [time, ...(some ? points.map((p) => p.value !== null && `${p.lane.name} ${read(p)}`) : [t("没有数据", "no data")]), span?.reason]
              .filter(Boolean)
              .join(t("，", ", "))
      }
      onPointerMove={(event) => event.pointerType === "mouse" && point(event)}
      onPointerDown={point}
      onPointerLeave={(event) => event.pointerType === "mouse" && setAt(-1)}
      onBlur={() => setAt(-1)}
      onKeyDown={keys}
    >
      {children}
      {some && (
        <>
          <Cross style={{ left }} />
          {laid.map(({ lane, top, y }, index) => {
            const value = points[index].value;
            return (
              value !== null && (
                <Dot
                  key={lane.id}
                  data-over={lane.limit && value > lane.limit.value ? "" : undefined}
                  style={{ left, top: top + y(value) }}
                />
              )
            );
          })}
          <Tip ref={tip} aria-hidden style={{ left: left + 16 + tipWidth > width ? Math.max(0, left - 16 - tipWidth) : left + 16 }}>
            <p>{time}</p>
            <dl>
              {points.map(
                (point) =>
                  point.value !== null && (
                    <div key={point.lane.id} style={{ display: "contents" }}>
                      <dt>{read(point)}</dt>
                      <dd>{point.lane.name}</dd>
                    </div>
                  ),
              )}
            </dl>
            {span?.reason && <p>{span.reason}</p>}
          </Tip>
        </>
      )}
    </Plot>
  );
}
