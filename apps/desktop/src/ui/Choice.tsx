import type { InputHTMLAttributes, KeyboardEvent, ReactNode } from "react";
import { useId } from "react";
import styled from "styled-components";

import { Face } from "./Icon";
import { useField } from "./Field";
import { media } from "./styles";

// ---------------------------------------------------------------- 几选一

export interface Option<T extends string> {
  value: T;
  label: ReactNode;
  disabled?: boolean;
}

const Bar = styled.div`
  display: inline-flex;
  flex: none;
  max-width: 100%;
  background: var(--field);

  &[data-fill] {
    display: flex;
    flex: 1 1 auto;
    & > button {
      flex: 1;
      padding: 0 4px;
    }
  }

  &[data-wrap] {
    flex-wrap: wrap;
  }

  &[aria-invalid="true"] {
    box-shadow: 0 0 0 2px var(--coral);
  }
`;

const Segment = styled.button`
  height: 32px;
  padding: 0 14px;
  color: var(--dim);
  white-space: nowrap;

  ${media.mouse} {
    &:hover:not(:disabled) {
      color: var(--text);
    }
  }

  &[aria-checked="true"] {
    background: var(--raise);
    box-shadow: inset 0 calc(var(--dot) * -1) 0 var(--sand);
    color: var(--text);
    font-weight: 500;
  }

  &:disabled {
    opacity: 0.55;
  }

  ${media.touch} {
    height: 44px;
  }
`;

export interface SegmentedProps<T extends string> {
  /** 读屏念的名字，例如「难度」。 */
  label: string;
  value: T;
  options: readonly Option<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
  /** 撑满一行，每格一样宽。 */
  fill?: boolean;
  /** 放不下时换行；不给就是一行。 */
  wrap?: boolean;
  className?: string;
}

/**
 * 几个选项并排，选中的底下一道沙色。和原生单选一样：Tab 只停一次，方向键换。
 *
 * A row of options. Like native radios, it is one Tab stop and the arrows choose.
 */
export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
  disabled,
  fill,
  wrap,
  className,
}: SegmentedProps<T>) {
  const field = useField({});
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const way = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[event.key];
    if (!way) return;
    event.preventDefault();
    event.stopPropagation();
    const count = options.length;
    let next = options.findIndex((option) => option.value === value);
    do next = (next + way + count) % count;
    while (options[next].disabled && options[next].value !== value);
    (event.currentTarget.children[next] as HTMLElement).focus();
    if (options[next].value !== value) onChange(options[next].value);
  };
  const chosen = options.some((option) => option.value === value);
  return (
    <Bar
      {...field}
      role="radiogroup"
      aria-label={label}
      data-fill={fill ? "" : undefined}
      data-wrap={wrap ? "" : undefined}
      className={className}
      onKeyDown={keys}
    >
      {options.map((option, index) => {
        const on = option.value === value;
        return (
          <Segment
            key={option.value}
            type="button"
            role="radio"
            aria-checked={on}
            tabIndex={on || (!chosen && index === 0) ? 0 : -1}
            disabled={disabled || option.disabled}
            onClick={() => !on && onChange(option.value)}
          >
            {option.label}
          </Segment>
        );
      })}
    </Bar>
  );
}

// ---------------------------------------------------------------- 开关

const Rail = styled.button`
  position: relative;
  flex: none;
  width: 40px;
  height: 22px;
  padding: 3px;
  background: var(--field);
  box-shadow: inset 0 0 0 1px var(--rim);

  & > i {
    display: block;
    width: 16px;
    height: 16px;
    background: var(--rim);
    transition: transform 90ms steps(4);
  }

  &[aria-checked="true"] {
    background: var(--wave);
    box-shadow: none;
    & > i {
      background: var(--panel);
      transform: translateX(18px);
    }
  }

  &:disabled,
  &[aria-disabled="true"] {
    opacity: 0.55;
    cursor: default;
  }

  &[aria-invalid="true"] {
    box-shadow: 0 0 0 2px var(--coral);
  }

  /* 看着小，能点的地方有 44 像素高。 */
  ${media.touch} {
    &::after {
      content: "";
      position: absolute;
      inset: -11px -8px;
    }
  }
`;

export interface SwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  /** 开的是什么。放在 `Field` 里时用它的名字，不用给。 */
  label?: string;
  disabled?: boolean;
  /** 已经按了，正在等结果：先不让再按。 */
  busy?: boolean;
  className?: string;
}

export function Switch({ checked, onChange, label, disabled, busy, className }: SwitchProps) {
  const field = useField({});
  return (
    <Rail
      {...field}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-busy={busy || undefined}
      aria-disabled={busy || undefined}
      disabled={disabled}
      className={className}
      onClick={() => !busy && onChange(!checked)}
    >
      <i />
    </Rail>
  );
}

// ---------------------------------------------------------------- 勾选

const Tick = styled.label`
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 32px;
  cursor: pointer;

  & > input {
    flex: none;
    width: 18px;
    height: 18px;
    accent-color: var(--wave);
    cursor: inherit;
  }

  &:has(:disabled) {
    color: var(--dim);
    cursor: default;
  }

  ${media.touch} {
    min-height: 44px;
  }
`;

export interface CheckboxProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "checked" | "type" | "children"> {
  checked: boolean;
  onChange: (checked: boolean) => void;
  /** 选了一部分。 */
  mixed?: boolean;
  children: ReactNode;
}

export function Checkbox({ checked, onChange, mixed = false, children, className, ...rest }: CheckboxProps) {
  return (
    <Tick className={className}>
      <input
        {...rest}
        type="checkbox"
        ref={(input) => {
          if (input) input.indeterminate = mixed;
        }}
        checked={checked}
        onChange={(event) => onChange(event.target.checked)}
      />
      <span>{children}</span>
    </Tick>
  );
}

// ---------------------------------------------------------------- 从一串里挑一个

const List = styled.div`
  display: grid;
  max-height: 300px;
  overflow-y: auto;
  scrollbar-width: thin;
  scrollbar-color: var(--line) transparent;
`;

const Line = styled.label`
  display: flex;
  align-items: center;
  gap: 12px;
  height: 44px;
  padding: 0 4px;
  cursor: pointer;

  ${media.mouse} {
    &:hover {
      background: var(--raise);
    }
  }

  & > input {
    flex: none;
    width: 16px;
    height: 16px;
    margin: 0 2px;
    accent-color: var(--wave);
    cursor: inherit;
  }

  & > span:nth-of-type(1) {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  & > span:nth-of-type(2) {
    color: var(--dim);
    font-size: 13px;
    white-space: nowrap;
  }
`;

export interface PickListProps<T extends string> {
  /** 读屏念的名字，例如「到谁身边」。 */
  label: string;
  value: T | null;
  options: readonly (Option<T> & {
    /** 前面画谁的头像。 */
    face?: string;
    /** 靠右的一小句，例如人在哪。 */
    note?: ReactNode;
  })[];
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
            onChange={() => onChange(option.value)}
          />
          {option.face !== undefined && <Face id={option.face} />}
          <span>{option.label}</span>
          {option.note !== undefined && <span>{option.note}</span>}
        </Line>
      ))}
    </List>
  );
}
