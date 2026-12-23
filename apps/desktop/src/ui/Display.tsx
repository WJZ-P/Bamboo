import type { CSSProperties, HTMLAttributes, ReactNode } from "react";
import styled, { keyframes } from "styled-components";

import { t } from "../i18n";
import { media, unseen } from "./styles";

/** 只给读屏听的字。 / For screen readers only. */
export const Unseen = styled.span`
  ${unseen}
`;

// ---------------------------------------------------------------- 像素字

const Dots = styled.span`
  font-family: var(--pixel);
  font-size: calc(var(--dot) * 12);
  font-weight: 400;
  line-height: 32px;
  -webkit-font-smoothing: none;

  &[data-small] {
    font-size: calc(var(--dot) * 6);
    line-height: 16px;
  }
`;

interface PixelProps extends HTMLAttributes<HTMLElement> {
  as?: "span" | "p" | "b" | "h1" | "div";
  /** 地图图框、刻度这种小的，12 像素；缺省 24。 */
  small?: boolean;
}

/**
 * 像素字，只有 12 和 24 两档：顶栏那一句状态，和画在地图上的东西。字体里只有 `i18n/pixel.ts` 用到的字，
 * 句子要写在那里。
 *
 * The pixel face, for the status line and what is drawn on the map. The font only carries the
 * characters of `i18n/pixel.ts`, so its sentences live there.
 */
export function Pixel({ small, ...rest }: PixelProps) {
  return <Dots data-pixel data-small={small ? "" : undefined} {...rest} />;
}

// ---------------------------------------------------------------- 标签和提示条

const Label = styled.span`
  display: inline-block;
  padding: 1px 8px;
  background: var(--raise);
  font-size: 13px;
  line-height: 20px;
  white-space: nowrap;

  &[data-tone="bad"] {
    background: var(--coral);
    color: var(--on-coral);
    font-weight: 600;
  }

  &[data-tone="quiet"] {
    padding: 1px 0;
    background: none;
    color: var(--dim);
  }
`;

interface TagProps extends HTMLAttributes<HTMLSpanElement> {
  /** `bad` 是出了事，平时一处都不该有；`quiet` 只是小一号的次要字。 */
  tone?: "plain" | "bad" | "quiet";
}

/** 状态标签：慢、已停用、管理员。颜色之外一定有字。 */
export function Tag({ tone = "plain", ...rest }: TagProps) {
  return <Label data-tone={tone} {...rest} />;
}

const Strip = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
  padding: 10px var(--edge);
  background: var(--raise);

  & > div {
    flex: 1 1 200px;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  &[data-tone="bad"] {
    box-shadow: inset 4px 0 0 var(--coral);
    & b {
      color: var(--coral);
    }
  }
`;

interface NoticeProps extends HTMLAttributes<HTMLDivElement> {
  tone?: "plain" | "bad";
  /** 靠右的按钮。 */
  action?: ReactNode;
}

/** 提示条：横在一块的顶上，一直在，直到事情变了。断线、有几项等重启。 */
export function Notice({ tone = "plain", action, children, ...rest }: NoticeProps) {
  return (
    <Strip role={tone === "bad" ? "alert" : "status"} data-tone={tone} {...rest}>
      <div>{children}</div>
      {action}
    </Strip>
  );
}

// ---------------------------------------------------------------- 计量

const Rod = styled.span`
  position: relative;
  display: block;
  flex: 1;
  min-width: 24px;
  height: var(--thick, 6px);
  background: color-mix(in srgb, var(--tone), transparent 76%);
  --tone: var(--wave);

  &[data-bad] {
    --tone: var(--coral);
  }

  & > i {
    position: absolute;
    inset: 0 auto 0 0;
    width: max(2px, calc(var(--value) * 100%));
    background: var(--tone);
  }

  & > b {
    position: absolute;
    top: -3px;
    bottom: -3px;
    left: calc(var(--at) * 100% - 1px);
    width: 2px;
    background: var(--text);
  }
`;

interface MeterProps {
  value: number;
  max: number;
  /** 上限在哪，画一道竖线。 */
  limit?: number;
  /** 超了，换成警示色。 */
  bad?: boolean;
  /** 一句话说清，读屏念它：「最忙的岛一刻 11.6 毫秒，上限 50」。旁边已经写了就给空的。 */
  label: string;
  /** 多粗，缺省 6。 */
  thick?: number;
  className?: string;
  style?: CSSProperties;
}

const part = (value: number, max: number) => (max > 0 ? Math.min(1, Math.max(0, value / max)) : 0);

/** 一根细条：用了多少、上限在哪。 */
export function Meter({ value, max, limit, bad, label, thick, className, style }: MeterProps) {
  const vars = {
    "--value": part(value, max),
    "--at": limit === undefined ? undefined : part(limit, max),
    "--thick": thick && `${thick}px`,
    ...style,
  };
  return (
    <Rod
      role={label ? "img" : undefined}
      aria-hidden={label ? undefined : true}
      aria-label={label || undefined}
      data-bad={bad ? "" : undefined}
      className={className}
      style={vars as CSSProperties}
    >
      <i />
      {limit !== undefined && limit < max && <b />}
    </Rod>
  );
}

const Cells = styled.span`
  display: inline-flex;
  gap: 2px;

  & > i {
    width: 8px;
    height: 10px;
    background: linear-gradient(
      90deg,
      var(--wave) calc(var(--full) * 100%),
      color-mix(in srgb, var(--wave), transparent 76%) 0
    );
  }
`;

interface PipsProps {
  value: number;
  max: number;
  /** 读屏念的名字：血量、饥饿。 */
  label: string;
  /** 几格，缺省 10。 */
  cells?: number;
  className?: string;
}

/** 血量、饥饿那样的一排小格。 */
export function Pips({ value, max, label, cells = 10, className }: PipsProps) {
  const full = part(value, max) * cells;
  return (
    <Cells
      role="img"
      aria-label={t(`${label} ${value}，满 ${max}`, `${label} ${value} of ${max}`)}
      className={className}
    >
      {Array.from({ length: cells }, (_, index) => (
        <i key={index} style={{ "--full": Math.min(1, Math.max(0, full - index)) } as CSSProperties} />
      ))}
    </Cells>
  );
}

// ---------------------------------------------------------------- 空的、还没到的

const Blank = styled.div`
  display: grid;
  justify-items: start;
  gap: 12px;
  padding: 48px var(--edge);
  color: var(--dim);
  overflow-wrap: anywhere;

  & > div {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  &[data-tone="bad"] > p:first-child {
    color: var(--coral);
  }
`;

interface EmptyProps {
  /** 一句话：这里为什么是空的。 */
  title: ReactNode;
  /** 再补一句怎么办。 */
  note?: ReactNode;
  /** 接下来能做的，一两个按钮。 */
  children?: ReactNode;
  /** 没读到。 */
  bad?: boolean;
  className?: string;
}

/** 空状态：为什么空、接下来点哪。读不到数据时也用它。 */
export function Empty({ title, note, children, bad, className }: EmptyProps) {
  return (
    <Blank role={bad ? "alert" : undefined} data-tone={bad ? "bad" : undefined} className={className}>
      <p>{title}</p>
      {note && <p>{note}</p>}
      {children && <div>{children}</div>}
    </Blank>
  );
}

const show = keyframes`
  from { opacity: 0; }
  to { opacity: 1; }
`;

/* 一眨眼就到的数据不闪这一下，等 200 毫秒还没到才出来。 / Data that arrives at once never flashes it. */
const Ghost = styled.div`
  display: grid;
  animation: ${show} 1ms 200ms backwards;

  & > i {
    display: block;
    width: var(--wide);
    height: 14px;
    background: color-mix(in srgb, var(--line), transparent 55%);
  }

  & > div {
    display: flex;
    align-items: center;
    height: var(--row);
    padding: 0 var(--edge);
    border-top: 1px solid color-mix(in srgb, var(--line), transparent 70%);
  }

  & > div:first-child {
    border-top: 0;
  }

  & > div > i {
    width: var(--wide);
    height: 14px;
    background: color-mix(in srgb, var(--line), transparent 55%);
  }

  ${media.phone} {
    min-width: 0;
  }
`;

interface SkeletonProps {
  /** 几行。 */
  rows?: number;
  /** 一行多高，和要来的内容一样，数据到了不会跳。 */
  rowHeight?: number;
  className?: string;
}

const WIDTHS = [38, 52, 30, 46, 34, 58, 42, 28];

/** 内容还没到时占着位置。 */
export function Skeleton({ rows = 6, rowHeight = 44, className }: SkeletonProps) {
  return (
    <Ghost className={className} role="status" aria-label={t("正在读取", "Loading")} style={{ "--row": `${rowHeight}px` } as CSSProperties}>
      {Array.from({ length: rows }, (_, index) => (
        <div key={index}>
          <i style={{ "--wide": `${WIDTHS[index % WIDTHS.length]}%` } as CSSProperties} />
        </div>
      ))}
    </Ghost>
  );
}
