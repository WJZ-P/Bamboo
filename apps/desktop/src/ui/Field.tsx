import {
  createContext,
  type CSSProperties,
  type InputHTMLAttributes,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  type Ref,
  type TextareaHTMLAttributes,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import styled, { css } from "styled-components";

import { formatNumber, t } from "../i18n";
import { clickSound } from "./effects";
import { Icon, type IconName } from "./Icon";
import { media, nudge, onDark, refuse } from "./styles";

// ---------------------------------------------------------------- 一项：名字、控件、说明、错误

interface FieldLink {
  id: string;
  /** 名字那几个字，几选一这种一组按钮靠它认名字。 */
  labelId: string;
  describedBy: string | undefined;
  invalid: boolean;
}

const FieldContext = createContext<FieldLink | null>(null);

/**
 * 所有控件都接这个，放进 `Field` 就连好了名字、说明和错误；自己给了的以自己的为准。
 *
 * Lets a control pick up the label, note and error of the `Field` around it.
 */
export function useField(own: { id?: string; label?: string; invalid?: boolean; "aria-describedby"?: string }) {
  const field = useContext(FieldContext);
  return {
    id: own.id ?? field?.id,
    "aria-label": own.label,
    "aria-labelledby": own.label ? undefined : field?.labelId,
    "aria-invalid": own.invalid || field?.invalid || undefined,
    "aria-describedby": own["aria-describedby"] ?? field?.describedBy,
  };
}

const Item = styled.div<{ $inline?: boolean }>`
  display: grid;
  gap: 6px;
  min-width: 0;

  ${({ $inline }) =>
    $inline &&
    css`
      grid-template-columns: minmax(0, 1fr) auto;
      align-items: center;
      gap: 4px 16px;
      min-height: 44px;
    `}
`;

const Name = styled.label`
  display: block;
`;

const Note = styled.p`
  color: var(--dim);
`;

const Wrong = styled(Note)`
  grid-column: 1 / -1;
  color: var(--bad);
`;

export interface FieldProps {
  label: ReactNode;
  /** 名字底下灰色的说明。 */
  note?: ReactNode;
  /** 哪里不对、怎么改。有它控件就是红的。 / What is wrong and how to fix it. */
  error?: ReactNode;
  /** 名字在左、控件在右，设置页一行一项用；不给就是名字在上。 */
  inline?: boolean;
  children: ReactNode;
  className?: string;
}

/** 一项要填的东西。里面放一个控件，标签、说明、错误自己连好。 */
export function Field({ label, note, error, inline, children, className }: FieldProps) {
  const id = useId();
  const described = [note && `${id}-note`, error && `${id}-error`].filter(Boolean).join(" ") || undefined;
  return (
    <Item $inline={inline} className={className}>
      <div>
        <Name id={`${id}-label`} htmlFor={id}>
          {label}
        </Name>
        {note && <Note id={`${id}-note`}>{note}</Note>}
      </div>
      <FieldContext value={{ id, labelId: `${id}-label`, describedBy: described, invalid: Boolean(error) }}>
        {children}
      </FieldContext>
      {error && (
        <Wrong id={`${id}-error`} role="alert">
          {error}
        </Wrong>
      )}
    </Item>
  );
}

// ---------------------------------------------------------------- 输入

/** 黑底灰边的输入框。填的时候边变白，底下长出一道经验条。 */
const Box = styled.span`
  position: relative;
  display: flex;
  align-items: center;
  width: 100%;
  min-width: 0;
  min-height: 44px;
  border: 2px solid #a0a0a0;
  background: #000000;
  ${onDark}
  --shadow: 2px 2px 0 #383838;
  box-shadow: inset 2px 2px 0 #1a1a1a;
  cursor: text;
  transition: border-color 100ms;

  & > svg {
    flex: none;
    margin-left: 12px;
    pointer-events: none;
  }

  &::after {
    content: "";
    position: absolute;
    right: -2px;
    bottom: -6px;
    left: -2px;
    height: 4px;
    background: #80ff20;
    box-shadow: inset 0 -2px 0 #4f9a10;
    transform: scaleX(0);
    transform-origin: 0 0;
    transition: transform 300ms steps(12);
    pointer-events: none;
  }

  ${media.mouse} {
    &:hover {
      border-color: #d8d8d8;
      & > svg {
        animation: ${nudge} 300ms var(--back);
      }
    }
  }

  &:focus-within {
    border-color: #ffffff;
    &::after {
      transform: none;
    }
  }

  &[data-invalid] {
    border-color: #ff5a4a;
    animation: ${refuse} 300ms steps(6);
    &::after {
      background: #ff5a4a;
      box-shadow: inset 0 -2px 0 #8f1511;
    }
  }

  &:has(:disabled) {
    border-color: #55555c;
    background: #1c1c20;
    cursor: not-allowed;
  }
`;

const typing = css`
  flex: 1;
  width: 100%;
  min-width: 0;
  color: #f0f0f0;
  caret-color: #ffffff;
  user-select: text;

  &:focus-visible {
    outline: none;
  }

  &:disabled {
    color: #a0a0aa;
    cursor: not-allowed;
  }

  &[data-mono] {
    font-family: var(--mono);
    font-size: 14px;
    text-shadow: none;
    -webkit-font-smoothing: antialiased;
  }

  /* 小于 16 像素的输入框，iPhone 一点进去就把整页放大。 */
  ${media.phone} {
    &[data-mono] {
      font-size: 16px;
    }
  }
`;

const Typed = styled.input`
  ${typing}
  height: 40px;
  padding: 0 12px;
  appearance: none;

  &::-webkit-search-cancel-button {
    display: none;
  }
`;

type Base = Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "value" | "defaultValue" | "size">;

export interface InputProps extends Base {
  value?: string;
  defaultValue?: string;
  /** 每改一个字叫一次。 */
  onChange?: (value: string) => void;
  icon?: IconName;
  /** 地址、命令、种子这类要逐字核对的，用等宽字。 */
  mono?: boolean;
  /** 不在 `Field` 里时自己标出错。 */
  invalid?: boolean;
  ref?: Ref<HTMLInputElement>;
}

/** 单行输入。`className`、`style` 给的是外面那个框。 */
export function Input({ onChange, icon, mono, invalid, id, type = "text", className, style, ...rest }: InputProps) {
  const field = useField({ id, invalid, label: rest["aria-label"], "aria-describedby": rest["aria-describedby"] });
  return (
    <Box className={className} style={style} data-invalid={field["aria-invalid"] && ""} onPointerDown={toInput}>
      {icon && <Icon name={icon} />}
      <Typed
        autoComplete="off"
        {...rest}
        {...field}
        type={type}
        data-mono={mono ? "" : undefined}
        onChange={onChange && ((event) => onChange(event.target.value))}
      />
    </Box>
  );
}

/** 点在图标、单位上也算点进框里。 / The icon and unit focus the input too. */
function toInput(event: PointerEvent<HTMLElement>) {
  if ((event.target as Element).closest("input, textarea, button")) return;
  event.preventDefault();
  event.currentTarget.querySelector("input")?.focus();
}

const Clear = styled.button`
  display: grid;
  flex: none;
  place-items: center;
  width: 40px;
  height: 40px;

  &:focus-visible {
    outline-offset: -4px;
  }

  ${media.mouse} {
    &:hover {
      background: #3a3a44;
    }
  }

  &:active > svg {
    transform: scale(0.8);
  }
`;

export interface SearchInputProps extends Omit<InputProps, "value" | "onChange" | "type"> {
  value: string;
  onChange: (value: string) => void;
  /** 读屏念的名字，也是没填字时的提示。 */
  label: string;
}

/**
 * 找东西的框：有字时右边能清空，Esc 也清空。Ctrl/⌘ F 跳到页面里的第一个：浏览器自带的查找搜不到虚拟列表里
 * 没画出来的行。
 *
 * A search box. Ctrl/⌘ F jumps to the first one on the page, since the browser's own find cannot see
 * rows a virtual list has not rendered.
 */
export function SearchInput({ value, onChange, label, icon = "search", className, style, ref, ...rest }: SearchInputProps) {
  const own = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const find = (event: globalThis.KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "f") return;
      const first = [...document.querySelectorAll<HTMLInputElement>("input[data-search]")].find(
        (input) => !input.closest("[inert]") && input.offsetParent !== null,
      );
      if (first && first === own.current) {
        event.preventDefault();
        first.focus();
        first.select();
      }
    };
    window.addEventListener("keydown", find);
    return () => window.removeEventListener("keydown", find);
  }, []);
  return (
    <Box className={className} style={style} onPointerDown={toInput}>
      <Icon name={icon} />
      <Typed
        spellCheck={false}
        placeholder={label}
        {...rest}
        ref={(element) => {
          own.current = element;
          if (typeof ref === "function") return ref(element);
          if (ref) ref.current = element;
        }}
        type="search"
        autoComplete="off"
        aria-label={label}
        value={value}
        data-search
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape" && value) {
            event.stopPropagation();
            onChange("");
          }
          rest.onKeyDown?.(event);
        }}
      />
      {value && (
        <Clear
          type="button"
          aria-label={t("清空", "Clear")}
          onClick={() => {
            clickSound(0.8);
            onChange("");
            own.current?.focus();
          }}
        >
          <Icon name="cross" />
        </Clear>
      )}
    </Box>
  );
}

const Area = styled.textarea`
  ${typing}
  display: block;
  min-height: 88px;
  padding: 8px 12px;
  resize: vertical;

  &[data-mono] {
    line-height: 20px;
    white-space: pre;
  }
`;

/* 书页：米黄的纸，深色的字，没有框。 / A page of a book. */
const Page = styled(Box)`
  border-color: #6a4e29;
  background: #f3e6cf;
  box-shadow: inset 2px 2px 0 #fff8e8, inset -2px -2px 0 #cdb986;

  ${media.mouse} {
    &:hover {
      border-color: #3a2814;
    }
  }

  &:focus-within {
    border-color: #1d1206;
  }

  & > textarea {
    color: #2a1c0c;
    caret-color: #2a1c0c;
    text-shadow: none;
  }
`;

export interface TextAreaProps
  extends Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, "onChange" | "value" | "defaultValue"> {
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  mono?: boolean;
  invalid?: boolean;
  /** `book` 是书与笔的纸面，改配置文件用。 */
  look?: "field" | "book";
  ref?: Ref<HTMLTextAreaElement>;
}

/** 多行输入。 */
export function TextArea({ onChange, mono, invalid, id, look = "field", className, style, ...rest }: TextAreaProps) {
  const field = useField({ id, invalid, label: rest["aria-label"], "aria-describedby": rest["aria-describedby"] });
  const Frame = look === "book" ? Page : Box;
  return (
    <Frame className={className} style={style} data-invalid={field["aria-invalid"] && ""}>
      <Area
        spellCheck={!mono}
        {...rest}
        {...field}
        data-mono={mono ? "" : undefined}
        onChange={onChange && ((event) => onChange(event.target.value))}
      />
    </Frame>
  );
}

// ---------------------------------------------------------------- 数字

const Counted = styled(Box)`
  width: auto;
  max-width: 100%;
  vertical-align: top;

  & > input {
    flex: 0 1 auto;
    width: calc(var(--digits) * 1ch + 24px);
    min-width: 48px;
    text-align: center;
  }

  & > span {
    padding-right: 12px;
    color: var(--dim);
    white-space: nowrap;
  }
`;

const Step = styled(Clear)`
  background: #3a3a44;
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.25), inset -2px -4px 0 rgb(0 0 0 / 0.4);

  ${media.mouse} {
    &:hover:not(:disabled) {
      background: #5a5a68;
    }
  }

  &:active:not(:disabled) {
    box-shadow: inset 2px 4px 0 rgb(0 0 0 / 0.45);
  }

  &:disabled {
    color: #8c8c96;
  }
`;

export interface NumberInputProps extends Omit<Base, "min" | "max" | "step"> {
  value: number;
  /** 改好了才叫：回车、离开、上下键。只会给范围里的整数。 / Called once a valid number is settled. */
  onChange: (value: number) => void;
  min?: number;
  max?: number;
  /** 上下键一次走多少，缺省 1；按住 Shift 走十倍。 */
  step?: number;
  /** 写在后面的单位：份、小时、区块。 */
  unit?: ReactNode;
  invalid?: boolean;
  ref?: Ref<HTMLInputElement>;
}

/**
 * 填整数。边打边改会把 1200 先当成 1，所以等改好了再给；出了范围的收回范围里，不是数的变回原来的。
 *
 * An integer. Values are handed over once settled, so typing 1200 never passes through 1.
 */
export function NumberInput({
  value,
  onChange,
  min = Number.MIN_SAFE_INTEGER,
  max = Number.MAX_SAFE_INTEGER,
  step = 1,
  unit,
  invalid,
  id,
  onBlur,
  onKeyDown,
  className,
  style,
  ...rest
}: NumberInputProps) {
  const field = useField({ id, invalid, label: rest["aria-label"], "aria-describedby": rest["aria-describedby"] });
  /** 正在打的字；没在打就是空的，显示 `value`。 */
  const [draft, setDraft] = useState<string | null>(null);
  const typed = draft === null ? value : (parse(draft) ?? value);
  const settle = (next: number) => {
    setDraft(null);
    const kept = Math.min(max, Math.max(min, next));
    if (kept !== value) onChange(kept);
  };
  const keys = (event: KeyboardEvent<HTMLInputElement>) => {
    const way = { ArrowUp: 1, ArrowDown: -1 }[event.key];
    if (way) {
      event.preventDefault();
      settle(typed + way * step * (event.shiftKey ? 10 : 1));
    } else if (event.key === "Enter") {
      settle(typed);
    } else if (event.key === "Escape" && draft !== null) {
      event.stopPropagation();
      setDraft(null);
    }
    onKeyDown?.(event);
  };
  const digits = Math.max(4, String(value).length, max === Number.MAX_SAFE_INTEGER ? 0 : String(max).length);
  const move = (way: 1 | -1) => {
    clickSound(way > 0 ? 1.2 : 0.8);
    settle(typed + way * step);
  };
  return (
    <Counted
      className={className}
      style={{ "--digits": digits, ...style } as CSSProperties}
      data-invalid={field["aria-invalid"] && ""}
      onPointerDown={toInput}
    >
      {/* 键盘用上下键，所以这两个按钮不占 Tab。 / Arrow keys do the same, so these are not Tab stops. */}
      <Step type="button" tabIndex={-1} aria-label={t("减少", "Less")} disabled={rest.disabled || typed <= min} onClick={() => move(-1)}>
        <Icon name="minus" />
      </Step>
      <Typed
        {...rest}
        {...field}
        type="text"
        inputMode={min < 0 ? "text" : "numeric"}
        autoComplete="off"
        role="spinbutton"
        aria-valuenow={value}
        aria-valuemin={min === Number.MIN_SAFE_INTEGER ? undefined : min}
        aria-valuemax={max === Number.MAX_SAFE_INTEGER ? undefined : max}
        value={draft ?? String(value)}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={(event) => {
          settle(typed);
          onBlur?.(event);
        }}
        onKeyDown={keys}
      />
      {unit && <span>{unit}</span>}
      <Step type="button" tabIndex={-1} aria-label={t("增加", "More")} disabled={rest.disabled || typed >= max} onClick={() => move(1)}>
        <Icon name="plus" />
      </Step>
    </Counted>
  );
}

/** 打进来的整数，带不带千分位都行；不是数就是空的。 */
function parse(text: string) {
  const plain = text.replace(/[\s,，]/g, "");
  return /^-?\d+$/.test(plain) ? Number(plain) : null;
}

/** 写出范围来：1 到 32。给 `Field` 的说明用。 */
export const rangeText = (min: number, max: number) =>
  t(`${formatNumber(min)} 到 ${formatNumber(max)}`, `${formatNumber(min)} to ${formatNumber(max)}`);
