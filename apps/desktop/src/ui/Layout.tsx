import { type ReactNode, useEffect, useId, useRef } from "react";
import styled, { css } from "styled-components";

import { t } from "../i18n";
import { usePhone } from "../theme";
import { Button } from "./Button";
import { media, scroll } from "./styles";

// ---------------------------------------------------------------- 左边一大块，右边一栏

const Grid = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) var(--side);
  gap: 2px;
  height: 100%;

  &[data-alone] {
    grid-template-columns: minmax(0, 1fr);
  }

  ${media.phone} {
    display: block;
    ${scroll}

    &[data-open] > section {
      display: none;
    }
    &[data-cover]:not([data-open]) > aside {
      display: none;
    }
    /* 列表自己滚时，标签和找名字的框留在上面不动。 */
    &[data-cover]:not([data-open]) {
      display: grid;
      grid-template: minmax(0, 1fr) / minmax(0, 1fr);
      overflow: hidden;
    }
  }
`;

const Main = styled.section`
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  background: var(--panel);
`;

const Side = styled.aside`
  min-width: 0;
  min-height: 0;
  background: var(--panel);
  ${scroll}

  ${media.phone} {
    min-height: 100%;
    overflow: visible;
  }
`;

const Back = styled(Button)`
  display: none;
  margin: 0 calc(var(--edge) - 14px);

  ${media.phone} {
    display: inline-flex;
  }
`;

export interface SplitProps {
  /** 左边一大块：列表、曲线、日志。 */
  children: ReactNode;
  /** 右边一栏。没有就整块给左边。 */
  side?: ReactNode;
  /** 右栏读屏念的名字。 */
  sideLabel?: string;
  /**
   * 给了它，右栏就是「点开的那一个」：手机上平时不出现，`open` 时盖住左边占一整页，顶上有返回。
   * 不给的话手机上右栏接在左边的下面。
   *
   * Makes the side the opened item: on phones it takes over the page, with a way back on top.
   */
  onBack?: () => void;
  open?: boolean;
  /** 返回按钮写什么：「所有人」。 */
  backLabel?: string;
  className?: string;
}

/** 左边一大块、右边一栏。玩家、世界、性能、控制台、插件都用它。 */
export function Split({ children, side, sideLabel, onBack, open, backLabel, className }: SplitProps) {
  const phone = usePhone();
  const aside = useRef<HTMLElement>(null);
  const cover = Boolean(onBack);
  const taken = phone && cover && open;
  useEffect(() => {
    if (!taken) return;
    // 手机上换成了另一页：焦点放到返回上，回来时还给刚才点的那一行。 / A new page on phones.
    const before = document.activeElement as HTMLElement | null;
    aside.current?.querySelector("button")?.focus({ preventScroll: true });
    aside.current?.parentElement?.scrollTo(0, 0);
    return () => before?.focus({ preventScroll: true });
  }, [taken]);
  return (
    <Grid
      data-alone={side ? undefined : ""}
      data-cover={cover ? "" : undefined}
      data-open={cover && open ? "" : undefined}
      className={className}
    >
      <Main>{children}</Main>
      {side && (
        <Side ref={aside} aria-label={sideLabel}>
          {onBack && (
            <Back kind="bare" icon="back" onClick={onBack}>
              {backLabel ?? t("返回", "Back")}
            </Back>
          )}
          {side}
        </Side>
      )}
    </Grid>
  );
}

// ---------------------------------------------------------------- 一节

const Section = styled.section`
  padding: 16px var(--edge) 20px;

  & + & {
    padding-top: 0;
  }

  & > header {
    display: flex;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 8px;
  }

  & > header > :last-child:not(h2, h3) {
    margin-left: auto;
    color: var(--dim);
    font-size: 13px;
    line-height: 20px;
  }
`;

export interface BlockProps {
  title?: ReactNode;
  /** 标题那一行靠右的：数量、一个链接。 */
  aside?: ReactNode;
  children: ReactNode;
  className?: string;
}

/** 面板里的一节：标题一行，底下是内容。所有的左边线都对齐。 */
export function Block({ title, aside, children, className }: BlockProps) {
  const id = useId();
  return (
    <Section aria-labelledby={title ? id : undefined} className={className}>
      {title && (
        <header>
          <h2 id={id}>{title}</h2>
          {aside && <span>{aside}</span>}
        </header>
      )}
      {children}
    </Section>
  );
}

// ---------------------------------------------------------------- 名字和值

const Pairs = styled.dl`
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 6px 20px;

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

/** 一列「名字　值」：在哪、坐标、血量。 */
export function Facts({ items, className }: FactsProps) {
  return (
    <Pairs className={className}>
      {items.flatMap((item, index) =>
        item ? [<dt key={`${index}-name`}>{item[0]}</dt>, <dd key={`${index}-value`}>{item[1]}</dd>] : [],
      )}
    </Pairs>
  );
}

// ---------------------------------------------------------------- 点开看详情的一行

const Folded = styled.div<{ $tone?: "bad" }>`
  margin: 0 -12px;
  padding: 0 12px;

  & + & {
    margin-top: 2px;
  }

  &[data-open] {
    background: color-mix(in srgb, var(--raise), transparent 45%);
  }

  ${media.mouse} {
    &:not([data-open]):hover {
      background: var(--raise);
    }
  }

  & > button {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    min-height: 40px;
    text-align: left;
    ${({ $tone }) =>
      $tone === "bad" &&
      css`
        color: var(--coral);
        font-weight: 600;
      `}

    & > :first-child:not(:last-child) {
      flex: none;
      min-width: 32px;
      color: var(--dim);
      font-size: 13px;
      font-weight: 400;
    }

    & > strong {
      flex: 1;
      min-width: 0;
      overflow: hidden;
      font-weight: inherit;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    & > :nth-child(3) {
      flex: none;
      color: ${({ $tone }) => ($tone === "bad" ? "inherit" : "var(--dim)")};
      font-size: 13px;
      font-weight: 400;
    }
  }

  &[data-open] > button > strong {
    font-weight: 600;
  }

  & > div {
    display: grid;
    gap: 12px;
    padding: 4px 0 16px;
  }

  ${media.touch} {
    & > button {
      min-height: 48px;
    }
  }
`;

export interface FoldProps {
  title: ReactNode;
  /** 最前面小一号的：几点。 */
  lead?: ReactNode;
  /** 最后面小一号的：多久、多大。 */
  end?: ReactNode;
  open: boolean;
  onToggle: () => void;
  tone?: "bad";
  children: ReactNode;
}

/** 点一下在原地展开的一行：卡过的几次、一份备份。 */
export function Fold({ title, lead, end, open, onToggle, tone, children }: FoldProps) {
  return (
    <Folded data-open={open ? "" : undefined} $tone={tone}>
      <button type="button" aria-expanded={open} onClick={onToggle}>
        <span>{lead}</span>
        <strong>{title}</strong>
        {end !== undefined && <span>{end}</span>}
      </button>
      {open && <div>{children}</div>}
    </Folded>
  );
}
