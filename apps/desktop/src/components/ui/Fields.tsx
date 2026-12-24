import { type KeyboardEvent, type PointerEvent, type ReactNode, useRef } from "react";
import styled, { css } from "styled-components";

import { Glyph } from "../../art/Pix";
import { focusRing, textShadow } from "../../theme/mixins";

const fieldBase = css`
  min-width: 0;
  width: 100%;
  border: 2px solid ${({ theme }) => theme.color.fieldBorder};
  background: ${({ theme }) => theme.color.field};
  color: ${({ theme }) => theme.color.text};
  outline: none;
  user-select: text;

  &::placeholder {
    color: ${({ theme }) => theme.color.textFaint};
  }

  &:focus {
    border-color: ${({ theme }) => theme.color.edge};
  }

  &[aria-invalid="true"] {
    border-color: ${({ theme }) => theme.color.red};
  }

  &:disabled {
    border-color: #55555c;
    color: ${({ theme }) => theme.color.textFaint};
  }
`;

/** 文本框：聚焦时高亮整圈边框。 */
export const TextInput = styled.input`
  ${fieldBase}
  height: 40px;
  padding: 0 10px;

  &[inputmode="numeric"] {
    text-align: right;
  }
`;

export const TextArea = styled.textarea`
  ${fieldBase}
  min-height: 96px;
  padding: 8px 10px;
  line-height: 1.6;
  resize: vertical;
`;

// ---------------------------------------------------------------- 搜索框

const SearchRoot = styled.label<{ $width?: number }>`
  position: relative;
  display: flex;
  flex: none;
  align-items: center;
  width: ${({ $width }) => ($width ? `${$width}px` : "100%")};
  color: ${({ theme }) => theme.color.textFaint};

  & > svg {
    position: absolute;
    left: 10px;
    pointer-events: none;
  }
`;

const SearchInput = styled(TextInput)`
  height: 36px;
  padding: 0 32px 0 34px;
`;

const ClearButton = styled.button`
  position: absolute;
  right: 4px;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${focusRing}

  &:hover {
    color: ${({ theme }) => theme.color.edge};
  }
`;

interface SearchBoxProps {
  value: string;
  label: string;
  placeholder: string;
  /** 固定宽度；不给就撑满容器。 */
  width?: number;
  onChange: (value: string) => void;
}

/** 带放大镜的搜索框，有字的时候右边多一个清空的小叉；Esc 也能清空。 */
export function SearchBox({ value, label, placeholder, width, onChange }: SearchBoxProps) {
  return (
    <SearchRoot $width={width}>
      <Glyph name="search" />
      <SearchInput
        type="text"
        data-search
        value={value}
        spellCheck={false}
        autoComplete="off"
        aria-label={label}
        placeholder={placeholder}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape" && value.length > 0) {
            event.stopPropagation();
            onChange("");
          }
        }}
      />
      {value.length > 0 && (
        <ClearButton type="button" aria-label="清空搜索" onClick={() => onChange("")}>
          <Glyph name="cross" />
        </ClearButton>
      )}
    </SearchRoot>
  );
}

// ---------------------------------------------------------------- 开关

const SwitchRoot = styled.button`
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 10px;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  ${focusRing}

  &:disabled {
    cursor: not-allowed;
    opacity: 0.5;
  }
`;

const Rail = styled.span<{ $on: boolean }>`
  position: relative;
  flex: none;
  width: 52px;
  height: 28px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme, $on }) => ($on ? theme.color.bamboo.face : "#26262c")};
  background-image: ${({ $on }) => ($on ? "var(--tex-bamboo)" : "none")};
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 rgba(0, 0, 0, 0.5),
    inset -2px -2px 0 0 rgba(255, 255, 255, 0.12);

  @media (hover: hover) {
    ${SwitchRoot}:hover:not(:disabled) & { border-color: ${({ theme }) => theme.color.edge}; }
  }
`;

const Knob = styled.span<{ $on: boolean }>`
  position: absolute;
  top: 0;
  left: 0;
  width: 24px;
  height: 24px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme }) => theme.color.stone.face};
  background-image: var(--tex-stone);
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 rgba(255, 255, 255, 0.4),
    inset -2px -2px 0 0 rgba(0, 0, 0, 0.45);
  transform: translateX(${({ $on }) => ($on ? 24 : 0)}px);
  transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.ease};

  /* 悬停时往要去的那边探一点，按下时缩一点。 / Leans towards where it would go. */
  @media (prefers-reduced-motion: no-preference) {
    @media (hover: hover) {
      ${SwitchRoot}:hover:not(:disabled) & { transform: translateX(${({ $on }) => ($on ? 21 : 3)}px); }
    }
    ${SwitchRoot}:active:not(:disabled) & { transform: translateX(${({ $on }) => ($on ? 20 : 4)}px) scale(0.88); }
  }

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

interface SwitchProps {
  checked: boolean;
  label?: ReactNode;
  "aria-label"?: string;
  "aria-invalid"?: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}

/** 像素拨杆：石头旋钮在槽里滑，开着的时候槽是竹子绿。 */
export function Switch({ checked, label, onChange, ...rest }: SwitchProps) {
  return (
    <SwitchRoot type="button" role="switch" aria-checked={checked} onClick={() => onChange(!checked)} {...rest}>
      <Rail $on={checked}>
        <Knob $on={checked} />
      </Rail>
      {label}
    </SwitchRoot>
  );
}

// ---------------------------------------------------------------- 分段选择

const SegmentRow = styled.div`
  display: inline-flex;
  flex: none;
  border: 2px solid ${({ theme }) => theme.color.ink};
  @media (max-width: 440px) {
    width: 100%;
    & > button { flex: 1 1 auto; min-width: 0; font-size: 14px; padding-inline: 4px; }
  }
`;

const SegmentButton = styled.button<{ $on: boolean }>`
  height: 36px;
  padding: 0 14px 2px;
  border: 0;
  background-color: ${({ theme, $on }) => ($on ? theme.color.bamboo.face : theme.color.stone.face)};
  background-image: ${({ $on }) => $on
    ? "linear-gradient(rgba(0, 0, 0, 0.14), rgba(0, 0, 0, 0.14)), var(--tex-bamboo)"
    : "linear-gradient(rgba(0, 0, 0, 0.18), rgba(0, 0, 0, 0.18)), var(--tex-stone)"};
  background-size: 32px 32px;
  box-shadow: ${({ $on }) =>
    $on
      ? "inset 2px 4px 0 0 rgba(0, 0, 0, 0.4), inset -2px -2px 0 0 rgba(255, 255, 255, 0.22)"
      : "inset 2px 2px 0 0 rgba(255, 255, 255, 0.34), inset -2px -4px 0 0 rgba(0, 0, 0, 0.42)"};
  color: ${({ theme, $on }) => ($on ? theme.color.bamboo.text : theme.color.stone.text)};
  line-height: 1;
  ${textShadow("rgba(0, 0, 0, 0.6)")}
  white-space: nowrap;

  /* 字跟着按：悬停抬一点，按下沉一点，选中的停在按下的位置。只动字，外框不动，相邻的不会错开。 */
  & > span {
    display: inline-block;
    transform: translateY(${({ $on }) => ($on ? 1 : 0)}px);
  }
  @media (prefers-reduced-motion: no-preference) {
    & > span { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
    @media (hover: hover) {
      &:hover:not(:disabled) > span { transform: translateY(${({ $on }) => ($on ? 1 : -2)}px); }
    }
    &:active:not(:disabled) > span { transform: translateY(2px); transition-duration: 40ms; }
  }

  & + & {
    border-left: 2px solid ${({ theme }) => theme.color.ink};
  }

  @media (hover: hover) {
    &:hover:not(:disabled) { filter: brightness(1.18); }
  }

  &:focus-visible {
    outline: 2px solid ${({ theme }) => theme.color.gold};
    outline-offset: -4px;
  }

  &:disabled {
    cursor: not-allowed;
    filter: saturate(0.35) brightness(0.6);
  }
`;

interface SegmentedProps<T extends string> {
  value: T;
  options: readonly { value: T; label: string }[];
  label: string;
  disabled?: boolean;
  onChange: (value: T) => void;
}

/** 几个选项并排的分段按钮，选中的那个压下去、变成竹子绿。 */
export function Segmented<T extends string>({ value, options, label, disabled, onChange }: SegmentedProps<T>) {
  // 和原生单选组一样：Tab 只停在选中的那个上，方向键换选项。 / Roving focus, like native radios.
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const next = (options.findIndex((option) => option.value === value) + step + options.length) % options.length;
    onChange(options[next].value);
    (event.currentTarget.children[next] as HTMLElement).focus();
  };
  return (
    <SegmentRow role="radiogroup" aria-label={label} onKeyDown={onKeyDown}>
      {options.map((option) => (
        <SegmentButton
          key={option.value}
          type="button"
          role="radio"
          aria-checked={option.value === value}
          tabIndex={option.value === value ? 0 : -1}
          $on={option.value === value}
          disabled={disabled}
          onClick={() => onChange(option.value)}
        >
          <span>{option.label}</span>
        </SegmentButton>
      ))}
    </SegmentRow>
  );
}

// ---------------------------------------------------------------- 滑块

const Track = styled.div`
  position: relative;
  width: 100%;
  height: 40px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({theme})=>theme.light ? theme.color.wellSolid : "#2a2a30"};
  background-image: ${({theme})=>theme.light ? "none" : "var(--tex-deepslate)"};
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 rgba(0, 0, 0, 0.5),
    inset -2px -2px 0 0 rgba(255, 255, 255, 0.1);
  cursor: ew-resize;
  touch-action: none;
  ${focusRing}

  &:hover {
    border-color: ${({ theme }) => theme.color.edge};
  }
`;

const Fill = styled.div`
  position: absolute;
  inset: 2px auto 2px 2px;
  background: rgba(127, 224, 79, 0.2);
  box-shadow: inset 0 -2px 0 0 rgba(127, 224, 79, 0.5);
  pointer-events: none;
`;

const TrackLabel = styled.span`
  flex: none;
  min-width: 72px;
  text-align: right;
  ${textShadow()}
`;

const Thumb = styled.div`
  position: absolute;
  top: -2px;
  bottom: -2px;
  width: 16px;
  margin-left: -8px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme }) => theme.color.stone.face};
  background-image: var(--tex-stone);
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 rgba(255, 255, 255, 0.4),
    inset -2px -2px 0 0 rgba(0, 0, 0, 0.45);
  pointer-events: none;

  ${Track}:hover &,
  ${Track}:focus-visible & {
    border-color: ${({ theme }) => theme.color.edge};
  }
`;

interface SliderProps {
  value: number;
  min: number;
  max: number;
  step?: number;
  label: string;
  /** 滑条右侧的数值和单位。 / Value and unit beside the slider. */
  text: string;
  onChange: (value: number) => void;
}

/** 将读数放到轨道外，滑柄永远不会挡住数字。 / Keep the value clear of the thumb. */
export function Slider({ value, min, max, step = 1, label, text, onChange }: SliderProps) {
  const trackRef = useRef<HTMLDivElement>(null);
  const ratio = Math.min(1, Math.max(0, (value - min) / (max - min)));

  const updateFromPointer = (clientX: number) => {
    const bounds = trackRef.current?.getBoundingClientRect();
    if (!bounds) {
      return;
    }
    // 滑柄宽 16px，中心能到的范围比槽的内宽少一个滑柄。
    const inner = bounds.width - 4 - 16;
    const at = Math.min(1, Math.max(0, (clientX - bounds.left - 10) / inner));
    onChange(min + Math.round((at * (max - min)) / step) * step);
  };

  const handlePointerDown = (event: PointerEvent<HTMLDivElement>) => {
    event.currentTarget.setPointerCapture(event.pointerId);
    updateFromPointer(event.clientX);
  };

  const handlePointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      updateFromPointer(event.clientX);
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const direction = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[event.key];
    if (direction) {
      event.preventDefault();
      onChange(Math.min(max, Math.max(min, value + direction * step)));
    } else if (event.key === "Home") {
      event.preventDefault();
      onChange(min);
    } else if (event.key === "End") {
      event.preventDefault();
      onChange(max);
    }
  };

  // 滑柄在槽里留出自己一半的宽度，两头不会探出去。
  const position = `calc(8px + (100% - 16px) * ${ratio})`;
  return (
    <>
      <Track
        ref={trackRef}
        role="slider"
        tabIndex={0}
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={value}
        aria-valuetext={text}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onKeyDown={handleKeyDown}
      >
        <Fill style={{ width: position }} />
        <Thumb style={{ left: position }} />
      </Track>
      <TrackLabel aria-hidden>{text}</TrackLabel>
    </>
  );
}
