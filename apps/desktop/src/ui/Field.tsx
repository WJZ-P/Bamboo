import {
  createContext,
  type InputHTMLAttributes,
  type KeyboardEvent,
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
import { Icon, type IconName } from "./Icon";
import { media } from "./styles";

// ---------------------------------------------------------------- 一项：名字、控件、说明、错误

interface FieldLink {
  id: string;
  describedBy: string | undefined;
  invalid: boolean;
}

const FieldContext = createContext<FieldLink | null>(null);

/**
 * 控件自己没给名字时用外面那一项的。所有控件都接这个，放进 `Field` 就连好了标签、说明和错误。
 *
 * Lets a control pick up the label, note and error of the `Field` around it.
 */
export function useField(own: { id?: string; invalid?: boolean; "aria-describedby"?: string }) {
  const field = useContext(FieldContext);
  return {
    id: own.id ?? field?.id,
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
      gap: 4px 12px;
      min-height: 40px;
    `}
`;

const Name = styled.label`
  line-height: 20px;
`;

const Note = styled.p`
  color: var(--dim);
  font-size: 13px;
  line-height: 20px;
`;

const Wrong = styled(Note)`
  grid-column: 1 / -1;
  color: var(--coral);
`;

interface FieldProps {
  label: ReactNode;
  /** 名字底下小一号的说明。 */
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
        <Name htmlFor={id}>{label}</Name>
        {note && <Note id={`${id}-note`}>{note}</Note>}
      </div>
      <FieldContext value={{ id, describedBy: described, invalid: Boolean(error) }}>{children}</FieldContext>
      {error && (
        <Wrong id={`${id}-error`} role="alert">
          {error}
        </Wrong>
      )}
    </Item>
  );
}

// ---------------------------------------------------------------- 输入

export const fieldLook = css`
  width: 100%;
  min-width: 0;
  background: var(--field);
  box-shadow: inset 0 0 0 1px var(--rim);
  color: var(--text);

  &:focus-visible {
    outline-offset: 0;
  }

  &[aria-invalid="true"] {
    box-shadow: inset 0 0 0 2px var(--coral);
  }

  &:disabled {
    box-shadow: inset 0 0 0 1px var(--line);
    color: var(--dim);
  }
`;

const Box = styled.input`
  ${fieldLook}
  height: 36px;
  padding: 0 12px;

  &[data-icon] {
    padding-left: 36px;
  }

  &[data-clear] {
    padding-right: 36px;
  }

  &[data-mono] {
    font-family: var(--mono);
    font-size: 13px;
  }

  &::-webkit-search-cancel-button {
    display: none;
  }

  ${media.touch} {
    height: 44px;
  }
  /* 小于 16 像素的输入框，iPhone 一点进去就把整页放大。 */
  ${media.phone} {
    &,
    &[data-mono] {
      font-size: 16px;
    }
  }
`;

type Base = Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "value" | "defaultValue" | "size">;

export interface InputProps extends Base {
  value?: string;
  defaultValue?: string;
  /** 每改一个字叫一次。 */
  onChange?: (value: string) => void;
  /** 地址、命令、种子这类要逐字核对的，用等宽字。 */
  mono?: boolean;
  /** 不在 `Field` 里时自己标出错。 */
  invalid?: boolean;
  ref?: Ref<HTMLInputElement>;
}

export function Input({ onChange, mono, invalid, id, type = "text", ...rest }: InputProps) {
  const field = useField({ id, invalid, "aria-describedby": rest["aria-describedby"] });
  return (
    <Box
      autoComplete="off"
      {...rest}
      {...field}
      type={type}
      data-mono={mono ? "" : undefined}
      onChange={onChange && ((event) => onChange(event.target.value))}
    />
  );
}

const Finder = styled.div`
  position: relative;
  display: flex;
  align-items: center;
  min-width: 0;

  & > svg {
    position: absolute;
    left: 12px;
    color: var(--dim);
    pointer-events: none;
  }
`;

const Clear = styled.button`
  position: absolute;
  right: 0;
  display: grid;
  place-items: center;
  width: 36px;
  height: 100%;
  color: var(--dim);

  &:focus-visible {
    outline-offset: -4px;
  }

  ${media.mouse} {
    &:hover {
      color: var(--text);
    }
  }
`;

export interface SearchInputProps extends Omit<InputProps, "value" | "onChange" | "type"> {
  value: string;
  onChange: (value: string) => void;
  /** 读屏念的名字，也是没填字时的提示。 */
  label: string;
  icon?: IconName;
}

/** 找东西的框：有字时右边能清空，Esc 也清空。Ctrl/⌘ F 会跳到页面里的第一个。 */
export function SearchInput({ value, onChange, label, icon, className, ref, ...rest }: SearchInputProps) {
  const own = useRef<HTMLInputElement>(null);
  return (
    <Finder className={className}>
      {icon && <Icon name={icon} />}
      <Box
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
        data-icon={icon && ""}
        data-clear={value ? "" : undefined}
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
            onChange("");
            own.current?.focus();
          }}
        >
          <Icon name="cross" />
        </Clear>
      )}
    </Finder>
  );
}

const Area = styled.textarea`
  ${fieldLook}
  display: block;
  min-height: 80px;
  padding: 7px 12px;
  resize: vertical;

  &[data-mono] {
    font-family: var(--mono);
    font-size: 13px;
    white-space: pre;
  }

  ${media.phone} {
    &,
    &[data-mono] {
      font-size: 16px;
    }
  }
`;

export interface TextAreaProps
  extends Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, "onChange" | "value" | "defaultValue"> {
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  mono?: boolean;
  invalid?: boolean;
  ref?: Ref<HTMLTextAreaElement>;
}

export function TextArea({ onChange, mono, invalid, id, ...rest }: TextAreaProps) {
  const field = useField({ id, invalid, "aria-describedby": rest["aria-describedby"] });
  return (
    <Area
      spellCheck={!mono}
      {...rest}
      {...field}
      data-mono={mono ? "" : undefined}
      onChange={onChange && ((event) => onChange(event.target.value))}
    />
  );
}

// ---------------------------------------------------------------- 数字

const Count = styled(Box)`
  width: 88px;
  text-align: right;
`;

const Unit = styled.span`
  display: inline-flex;
  align-items: center;
  gap: 8px;
  color: var(--dim);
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
  ...rest
}: NumberInputProps) {
  const field = useField({ id, invalid, "aria-describedby": rest["aria-describedby"] });
  const [draft, setDraft] = useState<string | null>(null);
  useEffect(() => setDraft(null), [value]);
  const settle = (next: number) => {
    setDraft(null);
    const kept = Math.min(max, Math.max(min, Math.round(next)));
    if (Number.isFinite(kept) && kept !== value) onChange(kept);
  };
  const typed = () => {
    const text = (draft ?? "").replace(/[\s,，_]/g, "");
    if (draft !== null) settle(text === "" ? value : Number(text));
  };
  const keys = (event: KeyboardEvent<HTMLInputElement>) => {
    const way = { ArrowUp: 1, ArrowDown: -1 }[event.key];
    if (way) {
      event.preventDefault();
      const from = draft === null ? value : Number(draft);
      settle((Number.isFinite(from) ? from : value) + way * step * (event.shiftKey ? 10 : 1));
    } else if (event.key === "Enter") {
      typed();
    } else if (event.key === "Escape" && draft !== null) {
      event.stopPropagation();
      setDraft(null);
    }
    onKeyDown?.(event);
  };
  const box = (
    <Count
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
        typed();
        onBlur?.(event);
      }}
      onKeyDown={keys}
    />
  );
  return unit ? (
    <Unit>
      {box}
      {unit}
    </Unit>
  ) : (
    box
  );
}

/** 写出范围来：1 到 32。给 `Field` 的说明用。 */
export const rangeText = (min: number, max: number) =>
  t(`${formatNumber(min)} 到 ${formatNumber(max)}`, `${formatNumber(min)} to ${formatNumber(max)}`);
