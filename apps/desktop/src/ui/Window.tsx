import { type ReactNode, type Ref, useEffect, useId, useRef } from "react";
import styled, { css } from "styled-components";

import { t } from "../i18n";
import { usePhone } from "../theme";
import { Button } from "./Button";
import { chestFace, media, opening, scroll, windowFace } from "./styles";

// ---------------------------------------------------------------- 窗口

const Frame = styled.section`
  position: relative;
  min-width: 0;
  padding: 14px 18px 18px;
  ${windowFace}
  animation: ${opening} 200ms var(--back);

  &[data-look="chest"] {
    ${chestFace}
    padding: 18px 20px 20px;
  }

  &[data-tight] {
    padding: 0;
  }

  /* 撑满给的高度，标题不动，里面自己滚。 */
  &[data-fill] {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }

  & > header {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 12px;
    margin-bottom: 10px;
  }

  &[data-tight] > header {
    margin: 0;
    padding: 14px 18px 10px;
  }

  & > header > :first-child {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  ${media.phone} {
    padding: 12px 12px 16px;
    &[data-look="chest"] {
      padding: 14px 12px 16px;
    }
    &[data-tight] > header {
      padding: 12px 12px 8px;
    }
  }
`;

const Inside = styled.div`
  flex: 1;
  min-height: 0;
  ${scroll}
`;

export interface WindowProps {
  title?: ReactNode;
  /** 标题那一行靠右的：数量、一个按钮。 */
  aside?: ReactNode;
  /** `dark`（缺省）深色窗口；`chest` 灰底的箱子界面：背包、要抓住视线的一块。 */
  look?: "dark" | "chest";
  /** 撑满高度，内容自己滚。外面要给定高（网格的 `minmax(0, 1fr)`）。 */
  fill?: boolean;
  /** 里面不留边：放 `Rows` 这种自己带边的。 */
  tight?: boolean;
  /** 没有标题时读屏念的名字。 */
  label?: string;
  children?: ReactNode;
  className?: string;
  ref?: Ref<HTMLElement>;
}

/** 一块窗口。页面就是几块它摆在世界上。 */
export function Window({ title, aside, look = "dark", fill, tight, label, children, className, ref }: WindowProps) {
  const id = useId();
  const Heading = look === "chest" ? "h2" : "h3";
  return (
    <Frame
      ref={ref}
      data-look={look}
      data-fill={fill ? "" : undefined}
      data-tight={tight ? "" : undefined}
      aria-labelledby={title ? id : undefined}
      aria-label={title ? undefined : label}
      className={className}
    >
      {(title || aside) && (
        <header>
          <Heading id={id}>{title}</Heading>
          {aside}
        </header>
      )}
      {fill && !tight ? <Inside>{children}</Inside> : children}
    </Frame>
  );
}

// ---------------------------------------------------------------- 窗口里的一节

const Section = styled.section`
  & + & {
    margin-top: 18px;
  }

  & > header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 12px;
    margin-bottom: 8px;
  }

  & > header > h3 {
    flex: 1;
    min-width: 0;
  }
`;

export interface BlockProps {
  title: ReactNode;
  aside?: ReactNode;
  children: ReactNode;
  className?: string;
}

/** 窗口里的一节：金色小标题，底下是内容。 */
export function Block({ title, aside, children, className }: BlockProps) {
  const id = useId();
  return (
    <Section aria-labelledby={id} className={className}>
      <header>
        <h3 id={id}>{title}</h3>
        {aside}
      </header>
      {children}
    </Section>
  );
}

// ---------------------------------------------------------------- 摆放

/** 竖着摞。`$gap` 缺省 14。 */
export const Stack = styled.div<{ $gap?: number }>`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  align-content: start;
  gap: ${({ $gap = 14 }) => $gap}px;
  min-width: 0;
`;

/** 横着排，放不下就换行。`$end` 靠右。 */
export const Line = styled.div<{ $gap?: number; $end?: boolean; $nowrap?: boolean }>`
  display: flex;
  flex-wrap: ${({ $nowrap }) => ($nowrap ? "nowrap" : "wrap")};
  align-items: center;
  ${({ $end }) => $end && "justify-content: flex-end;"}
  gap: ${({ $gap = 10 }) => $gap}px;
  min-width: 0;
`;

/** 占掉剩下的宽。 */
export const Grow = styled.div`
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
`;

/** 次要的字，灰一点。 */
export const Dim = styled.span`
  color: var(--dim);
`;

const taken = css`
  ${media.phone} {
    &[data-open] > :first-child,
    &:not([data-open]) > [data-side] {
      display: none;
    }
  }
`;

const Grid = styled.div<{ $side: number }>`
  display: grid;
  grid-template-columns: minmax(0, 1fr) ${({ $side }) => $side}px;
  gap: 18px;
  height: 100%;
  max-width: 1240px;
  margin: 0 auto;

  & > * {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }

  & > [data-side] {
    ${scroll}
    /* 窗口的硬影子和弹跳不能被裁掉。 */
    margin: -8px -12px -12px -8px;
    padding: 8px 12px 12px 8px;
  }

  ${media.narrow} {
    grid-template-columns: minmax(0, 1fr);
    height: auto;

    & > [data-side] {
      margin: 0;
      padding: 0;
      overflow: visible;
    }
  }

  ${media.phone} {
    gap: 12px;
  }

  &[data-cover] {
    ${taken}
  }
`;

const Back = styled(Button)`
  display: none;
  align-self: flex-start;
  margin-bottom: 10px;

  ${media.phone} {
    display: inline-flex;
  }
`;

export interface SplitProps {
  /** 左边一大块：名单、地图。 */
  children: ReactNode;
  /** 右边一栏。 */
  side: ReactNode;
  /** 右栏读屏念的名字。 */
  sideLabel?: string;
  /** 右栏多宽，缺省 440。 */
  sideWidth?: number;
  /**
   * 给了它，右栏就是「点开的那一个」：手机上平时不出现，`open` 时换成它，顶上有返回。不给的话手机上右栏接在
   * 左边的下面。
   *
   * Makes the side the opened item: on phones it replaces the list, with a way back on top.
   */
  onBack?: () => void;
  open?: boolean;
  /** 返回按钮写什么：「所有人」。 */
  backLabel?: string;
  className?: string;
}

/** 左边一大块、右边一栏，窄了就上下摞。 */
export function Split({ children, side, sideLabel, sideWidth = 440, onBack, open, backLabel, className }: SplitProps) {
  const phone = usePhone();
  const own = useRef<HTMLElement>(null);
  const cover = Boolean(onBack);
  const covers = phone && cover && open;
  useEffect(() => {
    if (!covers) return;
    // 手机上换成了另一页：焦点放到返回上，回来时还给刚才点的那一行。 / A new page on phones.
    const before = document.activeElement as HTMLElement | null;
    own.current?.querySelector("button")?.focus();
    return () => before?.focus({ preventScroll: true });
  }, [covers]);
  return (
    <Grid $side={sideWidth} data-cover={cover ? "" : undefined} data-open={cover && open ? "" : undefined} className={className}>
      <div>{children}</div>
      <aside ref={own} aria-label={sideLabel} data-side="">
        {onBack && (
          <Back size="small" icon="back" onClick={onBack}>
            {backLabel ?? t("返回", "Back")}
          </Back>
        )}
        {side}
      </aside>
    </Grid>
  );
}
