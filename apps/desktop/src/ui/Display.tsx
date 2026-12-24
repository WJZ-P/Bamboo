import { type CSSProperties, Fragment, type HTMLAttributes, type ReactNode } from "react";
import styled, { keyframes } from "styled-components";

import { t } from "../i18n";
import { clickSound } from "./effects";
import { Icon, type IconName } from "./Icon";
import { cut, media, nudge, unseen, windowFace } from "./styles";

/** 只给读屏听的字。 / For screen readers only. */
export const Unseen = styled.span`
  ${unseen}
`;

// ---------------------------------------------------------------- 标签和提示条

const Label = styled.span`
  display: inline-block;
  padding: 0 8px 2px;
  border: 2px solid #000000;
  background: #3a3e4c;
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.2);
  color: #ffffff;
  text-shadow: 2px 2px 0 rgb(0 0 0 / 0.75);
  white-space: nowrap;

  &[data-tone="good"] {
    background: #2a5c14;
  }

  &[data-tone="wait"] {
    background: #5c4508;
    color: #ffe98a;
  }

  &[data-tone="bad"] {
    background: #8f1f16;
  }
`;

export interface TagProps extends HTMLAttributes<HTMLSpanElement> {
  /** `good` 好着；`wait` 要重启才生效这类等着的；`bad` 出了事。 */
  tone?: "plain" | "good" | "wait" | "bad";
}

/** 名字旁边的小木牌：慢、停用着、管理员。颜色之外一定有字。 */
export function Tag({ tone = "plain", ...rest }: TagProps) {
  return <Label data-tone={tone} {...rest} />;
}

const Strip = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 14px;
  padding: 8px 14px 10px;
  ${windowFace}

  & > div {
    flex: 1 1 200px;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  &[data-tone="bad"] {
    background-color: rgb(74 18 14 / 0.95);
  }

  &[data-tone="wait"] {
    background-color: rgb(66 50 8 / 0.95);
  }
`;

export interface NoticeProps extends HTMLAttributes<HTMLDivElement> {
  tone?: "plain" | "wait" | "bad";
  icon?: IconName;
  /** 靠右的按钮。 */
  action?: ReactNode;
}

/** 横着的一条提示，一直在，直到事情变了：断线、有几项等重启。 */
export function Notice({ tone = "plain", icon = tone === "bad" ? "warning" : undefined, action, children, ...rest }: NoticeProps) {
  return (
    <Strip role={tone === "bad" ? "alert" : "status"} data-tone={tone} {...rest}>
      {icon && <Icon name={icon} />}
      <div>{children}</div>
      {action}
    </Strip>
  );
}

// ---------------------------------------------------------------- 名字和值

const Pairs = styled.dl`
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 4px 20px;

  & > dt {
    color: var(--dim);
  }

  & > dd {
    min-width: 0;
    overflow-wrap: anywhere;
  }
`;

export interface FactsProps {
  /** 是假的就跳过，方便按情况列。 */
  items: readonly (readonly [name: ReactNode, value: ReactNode] | false | null | undefined)[];
  className?: string;
}

/** 一列「名字　值」：在哪、坐标、玩了多久。 */
export function Facts({ items, className }: FactsProps) {
  return (
    <Pairs className={className}>
      {items.map(
        (item, index) =>
          item && (
            <Fragment key={index}>
              <dt>{item[0]}</dt>
              <dd>{item[1]}</dd>
            </Fragment>
          ),
      )}
    </Pairs>
  );
}

// ---------------------------------------------------------------- 点开看详情的一行

const Folded = styled.div`
  border: 2px solid transparent;
  background: rgb(0 0 0 / 0.34);

  & + & {
    margin-top: 4px;
  }

  &[data-open] {
    border-color: rgb(255 255 255 / 0.3);
  }

  ${media.mouse} {
    &:hover {
      border-color: var(--edge);
      background: rgb(255 255 255 / 0.12);
      & > button > svg:first-child {
        animation: ${nudge} 300ms var(--back);
      }
    }
  }

  & > button {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 48px;
    padding: 4px 10px;
    text-align: start;
  }

  & > button:active {
    transform: translateY(2px);
  }

  & > button > span {
    ${cut}
    flex: 1;
  }

  & > button > small {
    flex: none;
    color: var(--dim);
    font-size: inherit;
  }

  & > button > svg:last-child {
    transition: transform 160ms steps(4);
  }

  &[data-open] > button > svg:last-child {
    transform: rotate(180deg);
  }

  &[data-open] > button > span {
    overflow: visible;
    white-space: normal;
    overflow-wrap: anywhere;
  }

  &[data-tone="bad"] > button > span {
    color: var(--bad);
  }

  & > div {
    display: grid;
    gap: 12px;
    padding: 4px 10px 14px;
    overflow-wrap: anywhere;
  }
`;

export interface FoldProps {
  title: ReactNode;
  icon?: IconName;
  /** 靠右的灰字：多久、多大、几点。 */
  end?: ReactNode;
  open: boolean;
  onToggle: () => void;
  tone?: "bad";
  children: ReactNode;
}

/** 点一下在原地展开的一行：卡过的几次、一份备份。 */
export function Fold({ title, icon, end, open, onToggle, tone, children }: FoldProps) {
  return (
    <Folded data-open={open ? "" : undefined} data-tone={tone}>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => {
          clickSound(open ? 0.8 : 1.1);
          onToggle();
        }}
      >
        {icon && <Icon name={icon} />}
        <span>{title}</span>
        {end !== undefined && <small>{end}</small>}
        <Icon name="chevronDown" />
      </button>
      {open && <div>{children}</div>}
    </Folded>
  );
}

// ---------------------------------------------------------------- 空的、还没到的

const Blank = styled.div`
  display: grid;
  justify-items: center;
  gap: 12px;
  padding: 32px 16px;
  text-align: center;
  overflow-wrap: anywhere;

  & > p + p {
    color: var(--dim);
  }

  & > div {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 10px;
  }

  &[data-tone="bad"] > p:first-of-type {
    color: var(--bad);
  }
`;

export interface EmptyProps {
  /** 画什么，缺省不画；没读到时是警告牌。 */
  icon?: IconName;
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
export function Empty({ icon, title, note, children, bad, className }: EmptyProps) {
  const drawn = icon ?? (bad ? "warning" : undefined);
  return (
    <Blank role={bad ? "alert" : undefined} data-tone={bad ? "bad" : undefined} className={className}>
      {drawn && <Icon name={drawn} dots={2} />}
      <p>{title}</p>
      {note && <p>{note}</p>}
      {children && <div>{children}</div>}
    </Blank>
  );
}

const show = keyframes`
  from { opacity: 0; }
`;

/* 一眨眼就到的数据不闪这一下，等 200 毫秒还没到才出来。 / Data that arrives at once never flashes it. */
const Ghost = styled.div`
  animation: ${show} 1ms 200ms backwards;

  & > div {
    display: flex;
    align-items: center;
    gap: 12px;
    height: var(--row);
    margin-bottom: 4px;
    padding: 0 10px;
    background: rgb(0 0 0 / 0.34);
  }

  & > div > i {
    height: 14px;
    background: rgb(255 255 255 / 0.12);
  }

  & > div > i[data-face] {
    flex: none;
    width: 40px;
    height: 40px;
  }
`;

export interface SkeletonProps {
  /** 几行。 */
  rows?: number;
  /** 一行多高，和要来的内容一样，数据到了不会跳。缺省和 `Rows` 一样。 */
  rowHeight?: number;
  className?: string;
}

const WIDTHS = [38, 52, 30, 46, 34, 58, 42, 28];

/** 内容还没到时占着位置。 */
export function Skeleton({ rows = 6, rowHeight = 60, className }: SkeletonProps) {
  return (
    <Ghost
      className={className}
      role="status"
      aria-label={t("正在读取", "Loading")}
      style={{ "--row": `${rowHeight - 4}px` } as CSSProperties}
    >
      {Array.from({ length: rows }, (_, index) => (
        <div key={index}>
          {rowHeight >= 52 && <i data-face />}
          <i style={{ width: `${WIDTHS[index % WIDTHS.length]}%`, height: 14 }} />
        </div>
      ))}
    </Ghost>
  );
}
