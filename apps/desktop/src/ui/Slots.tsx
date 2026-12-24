import {
  createContext, type FocusEvent, type KeyboardEvent, type ReactNode, type Ref, useContext, useImperativeHandle, useLayoutEffect, useRef,
} from "react";
import styled, { css } from "styled-components";

import { formatNumber, t } from "../i18n";
import { pressed } from "./effects";
import { Icon, type IconName } from "./Icon";
import { bob, onDark, refuse, unseen, wellFace } from "./styles";
import { tip } from "./Tip";

type Look = "dark" | "bag";
const LookContext = createContext<Look>("dark");

const Grid = styled.div<{ $columns?: number }>`
  display: grid;
  align-content: start;

  &[data-look="dark"] {
    grid-template-columns: ${({ $columns }) => `repeat(${$columns ?? "auto-fill"}, 60px)`};
    gap: 4px;
  }

  /* 背包里的格子一格挨一格，窄了一起变窄，不换行。 */
  &[data-look="bag"] {
    grid-template-columns: ${({ $columns = 9 }) => `repeat(${$columns}, minmax(0, 44px))`};
  }
`;

export interface SlotsProps {
  /** 读屏念的名字：「背包」「常用命令」。 */
  label: string;
  /** `dark`（缺省）60 像素的深色大格；`bag` 背包里 44 像素的灰格，放在箱子界面上。 */
  look?: Look;
  /** 一行几格。`dark` 不给就有多宽放几格，`bag` 缺省 9。 */
  columns?: number;
  /** 一串 `Slot`。 */
  children: ReactNode;
  className?: string;
  ref?: Ref<HTMLDivElement>;
}

/** 一片物品格。整片只占一个 Tab 位置，方向键一格一格走。 / One Tab stop; the arrows walk the cells. */
export function Slots({ label, look = "dark", columns, children, className, ref }: SlotsProps) {
  const grid = useRef<HTMLDivElement>(null);
  useImperativeHandle(ref, () => grid.current as HTMLDivElement);
  /** 停在哪一格，Tab 回来还在那。 */
  const at = useRef<Element | null>(null);
  const cells = () => [...(grid.current?.children ?? [])].filter((cell) => cell.hasAttribute("data-stop")) as HTMLElement[];
  const settle = () => {
    const all = cells();
    if (!at.current || !all.includes(at.current as HTMLElement)) at.current = all[0] ?? null;
    all.forEach((cell) => (cell.tabIndex = cell === at.current ? 0 : -1));
  };
  useLayoutEffect(settle);
  const keys = (event: KeyboardEvent) => {
    const all = cells();
    const from = all.indexOf(document.activeElement as HTMLElement);
    if (from < 0) return;
    const here = all[from].getBoundingClientRect();
    /** 上一行、下一行里横着离得最近的那格。 */
    const row = (way: 1 | -1) => {
      const boxes = all.map((cell) => ({ cell, box: cell.getBoundingClientRect() }))
        .filter(({ box }) => (box.top - here.top) * way > 4);
      const near = Math.min(...boxes.map(({ box }) => Math.abs(box.top - here.top)));
      return boxes
        .filter(({ box }) => Math.abs(box.top - here.top) < near + 4)
        .sort((a, b) => Math.abs(a.box.left - here.left) - Math.abs(b.box.left - here.left))[0]?.cell;
    };
    const find: Record<string, () => HTMLElement | undefined> = {
      ArrowLeft: () => all[from - 1], ArrowRight: () => all[from + 1], ArrowUp: () => row(-1), ArrowDown: () => row(1),
      Home: () => all[0], End: () => all.at(-1),
    };
    if (!find[event.key]) return;
    event.preventDefault();
    event.stopPropagation();
    find[event.key]()?.focus();
  };
  return (
    <LookContext value={look}>
      <Grid
        ref={grid}
        role="group"
        aria-label={label}
        data-look={look}
        $columns={columns}
        className={className}
        onKeyDown={keys}
        onFocus={(event: FocusEvent) => {
          at.current = (event.target as Element).closest("[data-stop]");
          settle();
        }}
      >
        {children}
      </Grid>
    </LookContext>
  );
}

const cell = css`
  position: relative;
  display: grid;
  place-items: center;
  min-width: 0;
  padding: 0;
  ${onDark}

  & > svg,
  & > img {
    max-width: 90%;
    height: auto;
    pointer-events: none;
  }

  /* 悬停时整格发白，和游戏里一样。 */
  &::before {
    content: "";
    position: absolute;
    inset: 2px;
    background: rgb(255 255 255 / 0.36);
    opacity: 0;
  }

  &[data-stop]:hover::before,
  &[data-stop]:focus-visible::before {
    opacity: 1;
  }

  &[data-stop]:hover > svg,
  &[data-stop]:hover > img,
  &[data-stop]:focus-visible > svg,
  &[data-stop]:focus-visible > img,
  &[aria-busy="true"] > svg,
  &[aria-busy="true"] > img {
    position: relative;
    animation: ${bob} 500ms steps(3) infinite alternate;
  }

  &:is(button):active:not(:disabled) > svg,
  &:is(button):active:not(:disabled) > img {
    transform: scale(0.86);
    animation: none;
  }

  &:focus-visible {
    z-index: 1;
  }

  &:disabled {
    & > svg,
    & > img {
      filter: grayscale(1) brightness(0.6);
    }
  }

  &[data-look="dark"] {
    width: 60px;
    height: 60px;
    ${wellFace}
  }

  &[data-look="bag"] {
    aspect-ratio: 1;
    background: #8b8b8b;
    box-shadow: inset 2px 2px 0 #373737, inset -2px -2px 0 #ffffff;
  }

  /* 选中是快捷栏的白框。 */
  &[data-chosen] {
    z-index: 1;
    box-shadow: 0 0 0 2px #000000, 0 0 0 6px #ffffff, 0 0 0 8px #000000;
  }

  &[data-invalid] {
    box-shadow: inset 0 0 0 2px #ff5a4a;
    animation: ${refuse} 300ms steps(6);
  }

  & > b {
    position: absolute;
    right: 2px;
    bottom: 0;
    line-height: 18px;
    text-shadow: 2px 2px 0 #1c1c1c;
    pointer-events: none;
  }
`;

const Button = styled.button`
  ${cell}
`;

const Still = styled.span`
  ${cell}
`;

const Hidden = styled.span`
  ${unseen}
`;

export interface SlotProps {
  /** 画什么：图标的名字，或者自己画的（`<Head>`、`<img>`）。不给就是空格子。 */
  icon?: IconName | ReactNode;
  /** 叫什么。提示的标题，读屏也念它。 */
  name?: string;
  /** 名字的颜色。 */
  hue?: string;
  /** 提示里的灰字和蓝字。 */
  lore?: ReactNode;
  note?: ReactNode;
  /** 右下角的数字，1 不写。 */
  count?: number;
  /** 图标画成几个美术像素大，缺省 1。 */
  dots?: number;
  onClick?: () => void;
  selected?: boolean;
  disabled?: boolean;
  busy?: boolean;
  invalid?: boolean;
  className?: string;
}

/** 一个物品格。放在 `Slots` 里。不能点的也走得到、看得到说明。 */
export function Slot({
  icon, name, hue, lore, note, count, dots = 1, onClick, selected, disabled, busy, invalid, className,
}: SlotProps) {
  const look = useContext(LookContext);
  if (!name) return <Still data-look={look} aria-hidden className={className} />;
  const picture = typeof icon === "string" ? <Icon name={icon as IconName} dots={dots} /> : icon;
  const many = count !== undefined && count !== 1;
  const inside = (
    <>
      {picture}
      {many && <b aria-hidden>{formatNumber(count)}</b>}
    </>
  );
  const shared = {
    "data-look": look,
    "data-chosen": selected ? "" : undefined,
    "data-invalid": invalid ? "" : undefined,
    "aria-label": many ? t(`${name}，${formatNumber(count)} 个`, `${name}, ${formatNumber(count)}`) : name,
    className,
  };
  const hint = tip({ title: name, hue, lore, note }, { tap: !onClick });
  if (!onClick) {
    return (
      <Still {...hint} {...shared} role="img" tabIndex={-1} data-stop="">
        {inside}
      </Still>
    );
  }
  return (
    <Button
      {...hint}
      {...shared}
      type="button"
      data-stop={disabled ? undefined : ""}
      disabled={disabled}
      aria-pressed={selected}
      aria-busy={busy || undefined}
      onClick={(event) => {
        if (busy) return;
        pressed(event, "xp", { count: 8, force: 0.7, pitch: 1.3, from: event.currentTarget });
        onClick();
      }}
    >
      {inside}
      {busy && <Hidden>{t("正在做", "Working")}</Hidden>}
    </Button>
  );
}
