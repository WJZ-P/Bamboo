import { type KeyboardEvent, type ReactNode, useId } from "react";
import styled, { css } from "styled-components";

import { LAMP_OFF, LAMP_ON, LEVER } from "../art/things";
import { pictureOf } from "../art/Pix";
import { type Dust, clickSound, pressed } from "./effects";
import { blockLook } from "./Button";
import { useField } from "./Field";
import { Head, Icon, type IconName } from "./Icon";
import { bob, cut, media, nudge, onDark, refuse, scroll, wellFace } from "./styles";
import { tip } from "./Tip";

// ---------------------------------------------------------------- 拉杆

const Pull = styled.button`
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 4px;
  height: 44px;
  padding: 0 6px 0 2px;
  ${wellFace}

  /* 三帧排成一条，只露一帧。 */
  & > span {
    width: 40px;
    height: 36px;
    overflow: hidden;
  }

  & > span > img {
    width: 120px;
    height: 36px;
    transition: transform 140ms steps(2);
  }

  &[aria-checked="true"] > span > img {
    transform: translateX(-80px);
  }

  /* 亮的灯叠在灭的上面，只换透明度。 */
  & > i {
    position: relative;
    width: 24px;
    height: 24px;
  }

  & > i > img {
    position: absolute;
    inset: 0;
    width: 24px;
    height: 24px;
  }

  & > i > img + img {
    opacity: 0;
    box-shadow: 0 0 0 2px #7a3b10, 0 0 0 4px rgb(255 190 80 / 0.35);
    transition: opacity 160ms steps(2);
  }

  &[aria-checked="true"] > i > img + img {
    opacity: 1;
  }

  ${media.mouse} {
    &:hover:not(:disabled, [aria-disabled="true"]) {
      border-color: var(--edge);
      & > span {
        filter: brightness(1.3);
      }
    }
  }

  &:active:not(:disabled, [aria-disabled="true"]) > span {
    transform: translateY(2px);
  }

  &:disabled {
    filter: saturate(0.2) brightness(0.7);
  }

  &[aria-busy="true"] {
    cursor: progress;
    & > i {
      animation: ${bob} 300ms steps(2) infinite alternate;
    }
  }

  &[aria-invalid="true"] {
    border-color: #ff5a4a;
    animation: ${refuse} 300ms steps(6);
  }
`;

const Pulled = styled.label`
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  cursor: pointer;

  & > span {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  & small {
    display: block;
    color: var(--dim);
    font-size: inherit;
  }

  &:has(:disabled) {
    color: var(--dim);
    cursor: not-allowed;
  }
`;

export interface LeverProps {
  on: boolean;
  onChange: (on: boolean) => void;
  /** 开的是什么，写在右边，点它也算。放在 `Field` 里时不给，用 `Field` 的名字。 */
  children?: ReactNode;
  /** 底下一行灰字。 */
  note?: ReactNode;
  /** 右边不写字时读屏念的名字。 */
  label?: string;
  disabled?: boolean;
  /** 已经扳了，正在等结果：先不让再扳。 */
  busy?: boolean;
  invalid?: boolean;
  className?: string;
}

/** 开关：拉杆一扳，红石灯就亮。 / A switch: pull the lever and the lamp lights. */
export function Lever({ on, onChange, children, note, label, disabled, busy, invalid, className }: LeverProps) {
  const id = useId();
  const field = useField({ label, invalid });
  const lever = (
    <Pull
      {...field}
      aria-labelledby={children ? `${id}-name` : field["aria-labelledby"]}
      type="button"
      role="switch"
      aria-checked={on}
      aria-busy={busy || undefined}
      aria-disabled={busy || undefined}
      disabled={disabled}
      className={children ? undefined : className}
      onClick={(event) => {
        if (busy) return;
        clickSound(on ? 0.7 : 1.1);
        if (!on) pressed(event, "gold", { count: 6, force: 0.6, pitch: 1.1, from: event.currentTarget.lastElementChild });
        onChange(!on);
      }}
    >
      <span>
        <img src={pictureOf("lever", () => LEVER)} alt="" draggable={false} />
      </span>
      <i>
        <img src={pictureOf("lamp-off", () => LAMP_OFF)} alt="" draggable={false} />
        <img src={pictureOf("lamp-on", () => LAMP_ON)} alt="" draggable={false} />
      </i>
    </Pull>
  );
  if (!children) return lever;
  return (
    <Pulled className={className}>
      {lever}
      <span>
        <span id={`${id}-name`}>{children}</span>
        {note && <small>{note}</small>}
      </span>
    </Pulled>
  );
}

// ---------------------------------------------------------------- 勾选

const Ticked = styled.button`
  display: inline-flex;
  align-items: center;
  gap: 10px;
  min-height: 36px;
  padding: 4px 0;
  text-align: start;

  & > i {
    display: grid;
    flex: none;
    place-items: center;
    width: 28px;
    height: 28px;
    border: 2px solid #a0a0a0;
    background: #000000;
    color: #80ff20;
  }

  & > i > svg {
    transform: scale(0);
    transition: transform 200ms var(--back);
  }

  &[aria-checked="true"] > i > svg,
  &[aria-checked="mixed"] > i > svg {
    transform: none;
  }

  ${media.mouse} {
    &:hover:not(:disabled) > i {
      border-color: var(--edge);
    }
  }

  &:active:not(:disabled) > i {
    transform: scale(0.86);
  }

  &:disabled {
    color: var(--dim);
    & > i {
      border-color: #5a5a62;
      color: #8d8d8d;
    }
  }

  &[aria-invalid="true"] > i {
    border-color: #ff5a4a;
  }

  ${media.touch} {
    min-height: 44px;
  }
`;

export interface TickProps {
  on: boolean;
  onChange: (on: boolean) => void;
  /** 选了一部分。 */
  mixed?: boolean;
  disabled?: boolean;
  invalid?: boolean;
  children: ReactNode;
  className?: string;
}

/** 打勾。一次选几个人、「连 IP 一起封」这种顺带的用它；自己就是一件事的用 `Lever`。 */
export function Tick({ on, onChange, mixed, disabled, invalid, children, className }: TickProps) {
  return (
    <Ticked
      type="button"
      role="checkbox"
      aria-checked={mixed ? "mixed" : on}
      aria-invalid={invalid || undefined}
      disabled={disabled}
      className={className}
      onClick={() => {
        clickSound(on ? 0.8 : 1.2);
        onChange(!on);
      }}
    >
      <i>
        <Icon name={mixed ? "minimize" : "check"} />
      </i>
      <span>{children}</span>
    </Ticked>
  );
}

// ---------------------------------------------------------------- 并排几选一

export interface Choice<T extends string> {
  value: T;
  label: string;
  /** `block` 和 `icon` 两种样子要有。 */
  icon?: IconName;
  /** 悬停时的一句说明。 */
  note?: ReactNode;
  disabled?: boolean;
}

export interface ChoicesProps<T extends string> {
  /** 选的是什么，读屏会念，例如「难度」。放在 `Field` 里时用它的名字，不用给。 */
  label?: string;
  value: T | null;
  options: readonly Choice<T>[];
  onChange: (value: T) => void;
  /**
   * `button`（缺省）一排小按钮，选中的是竹子：主世界、下界、末地；`block` 大格子，图在上字在下：天气、难度；
   * `icon` 只有图，字在提示里：游戏模式。
   */
  look?: "button" | "block" | "icon";
  disabled?: boolean;
  /** 正在改哪一个：那一格在忙。 */
  busy?: T | null;
  invalid?: boolean;
  className?: string;
}

const Row = styled.div`
  display: flex;
  flex-wrap: wrap;
  gap: 8px;

  &[data-look="icon"] {
    gap: 4px;
  }
`;

const waiting = css`
  &[aria-busy="true"] > svg,
  &[aria-busy="true"] > img {
    animation: ${bob} 300ms steps(2) infinite alternate;
  }
`;

const Plain = styled.button`
  ${blockLook}
  min-height: 34px;
  padding: 0 10px 4px;
  box-shadow:
    inset 2px 2px 0 rgb(255 255 255 / 0.45),
    inset -2px -4px 0 rgb(0 0 0 / 0.45),
    0 2px 0 rgb(0 0 0 / 0.4);

  &[aria-checked="true"] {
    background-color: #3f8f27;
    background-image: var(--tex-bamboo);
  }

  &[aria-invalid="true"] {
    border-color: #ff5a4a;
  }

  ${media.touch} {
    min-height: 44px;
  }
`;

const Tile = styled.button`
  position: relative;
  display: grid;
  grid-template-rows: 1fr auto;
  place-items: center;
  min-width: 92px;
  height: 84px;
  padding: 8px 8px 4px;
  ${wellFace}
  ${onDark}
  transition: transform 120ms var(--out);

  &[data-look="icon"] {
    display: grid;
    grid-template-rows: none;
    width: 44px;
    min-width: 0;
    height: 44px;
    padding: 0;
    background-color: rgb(0 0 0 / 0.62);
  }

  & > svg,
  & > img {
    pointer-events: none;
  }

  ${media.mouse} {
    &:hover:not(:disabled) {
      background-color: rgb(80 80 92 / 0.8);
      & > svg,
      & > img {
        animation: ${nudge} 300ms var(--back);
      }
    }
  }

  &:active:not(:disabled) {
    transform: translateY(2px);
    & > svg,
    & > img {
      transform: scale(0.84);
    }
  }

  &[aria-checked="true"] {
    border-color: #80ff20;
    background-color: #2f5420;
  }

  /* 只有图的那种，选中的是快捷栏的白框。 */
  &[data-look="icon"][aria-checked="true"] {
    border-color: #000000;
    background-color: #55555f;
    box-shadow: 0 0 0 2px #ffffff;
  }

  &:focus-visible {
    outline-offset: 4px;
  }

  &:disabled {
    color: #b9bcc8;
    filter: saturate(0.2) brightness(0.7);
  }

  &[aria-invalid="true"] {
    border-color: #ff5a4a;
  }

  ${waiting}

  ${media.phone} {
    min-width: 72px;
  }
`;

/**
 * 几个选项并排，一眼全看得到。和原生单选一样：Tab 只停一次，方向键换。放不下就用 `Pick`。
 *
 * All options in sight. Like native radios, it is one Tab stop and the arrows choose.
 */
export function Choices<T extends string>({
  label,
  value,
  options,
  onChange,
  look = "button",
  disabled,
  busy = null,
  invalid,
  className,
}: ChoicesProps<T>) {
  const field = useField({ label, invalid });
  const { "aria-invalid": bad, ...group } = field;
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const way = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[event.key];
    if (!way || disabled) return;
    event.preventDefault();
    event.stopPropagation();
    const count = options.length;
    const from = Math.max(0, options.findIndex((option) => option.value === value));
    let next = from;
    do next = (next + way + count) % count;
    while (options[next].disabled && next !== from);
    (event.currentTarget.children[next] as HTMLElement).focus();
    if (options[next].value !== value) onChange(options[next].value);
  };
  const chosen = options.some((option) => option.value === value);
  const Cell = look === "button" ? Plain : Tile;
  const dust: Dust = look === "button" ? "bamboo" : "gold";
  return (
    <Row {...group} role="radiogroup" data-look={look} className={className} onKeyDown={keys}>
      {options.map((option, index) => {
        const on = option.value === value;
        return (
          <Cell
            key={option.value}
            {...(option.note || look === "icon" ? tip({ title: option.label, lore: option.note }) : null)}
            type="button"
            role="radio"
            data-look={look}
            aria-label={look === "icon" ? option.label : undefined}
            aria-checked={on}
            aria-invalid={bad}
            aria-busy={busy === option.value || undefined}
            tabIndex={on || (!chosen && index === 0) ? 0 : -1}
            disabled={disabled || option.disabled}
            onClick={(event) => {
              pressed(event, dust, { count: 7, force: 0.7, pitch: 1.1, from: event.currentTarget });
              if (!on) onChange(option.value);
            }}
          >
            {option.icon && <Icon name={option.icon} />}
            {look !== "icon" && <span>{option.label}</span>}
          </Cell>
        );
      })}
    </Row>
  );
}

// ---------------------------------------------------------------- 从一串人里挑一个

const List = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  max-height: 312px;
  ${scroll}
`;

const Line = styled.label`
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: 48px;
  padding: 0 10px;
  border: 2px solid transparent;
  cursor: pointer;

  ${media.mouse} {
    &:hover {
      border-color: var(--edge);
    }
  }

  &:active {
    background: rgb(0 0 0 / 0.2);
  }

  &:has(:checked) {
    border-color: #80ff20;
    background: rgb(70 130 40 / 0.45);
  }

  /* 焦点画在整行上，人在哪一行一眼看得到。 */
  &:has(:focus-visible) {
    outline: 2px solid var(--focus);
    outline-offset: -4px;
  }

  & > input {
    position: absolute;
    opacity: 0;
  }

  &:has(:disabled) {
    color: var(--dim);
    cursor: not-allowed;
  }
`;

const What = styled.span`
  ${cut}
  flex: 1;
`;

const Where = styled.span`
  color: var(--dim);
  white-space: nowrap;
`;

export interface PickListProps<T extends string> {
  /** 挑的是什么，读屏会念，例如「到谁身边」。 */
  label: string;
  value: T | null;
  options: readonly {
    value: T;
    label: ReactNode;
    disabled?: boolean;
    /** 前面画谁的头像：玩家的 UUID。 */
    head?: string;
    /** 靠右的一小句，例如人在哪。 */
    note?: ReactNode;
  }[];
  onChange: (value: T) => void;
  className?: string;
}

/** 选项多、要带头像和说明时用它，放在弹窗里。 */
export function PickList<T extends string>({ label, value, options, onChange, className }: PickListProps<T>) {
  const name = useId();
  return (
    <List role="radiogroup" aria-label={label} className={className}>
      {options.map((option) => (
        <Line key={option.value}>
          <input
            type="radio"
            name={name}
            checked={option.value === value}
            disabled={option.disabled}
            onChange={() => {
              clickSound(1.1);
              onChange(option.value);
            }}
          />
          {option.head !== undefined && <Head id={option.head} size={32} />}
          <What>{option.label}</What>
          {option.note !== undefined && <Where>{option.note}</Where>}
        </Line>
      ))}
    </List>
  );
}
