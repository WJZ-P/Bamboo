import type { ReactNode } from "react";
import styled from "styled-components";

import { t } from "../i18n";
import { clickSound } from "./effects";
import { useField } from "./Field";
import { media, onDark, refuse, tiled } from "./styles";

const Track = styled.div`
  position: relative;
  min-width: 0;
  height: 44px;
  border: 2px solid #000000;
  background-color: #2b2b30;
  ${tiled("deepslate")}
  box-shadow: inset 2px 2px 0 rgb(0 0 0 / 0.6), inset -2px -2px 0 rgb(255 255 255 / 0.14);
  ${onDark}

  & > i {
    position: absolute;
    inset: 2px auto 2px 2px;
    ${tiled("bamboo")}
    filter: brightness(0.8);
  }

  & > b {
    position: absolute;
    inset: 0;
    z-index: 2;
    display: grid;
    place-items: center;
    padding: 0 8px;
    overflow: hidden;
    white-space: nowrap;
    pointer-events: none;
  }

  & > input {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    appearance: none;
    cursor: grab;
    touch-action: pan-y;
  }

  & > input:focus-visible {
    outline-offset: 4px;
  }

  & > input:active {
    cursor: grabbing;
  }

  & > input::-webkit-slider-thumb {
    width: 18px;
    height: 40px;
    appearance: none;
    border: 2px solid #000000;
    background: #8b8b8b;
    box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.6), inset -2px -4px 0 rgb(0 0 0 / 0.45);
    transition: transform 100ms;
  }

  & > input::-moz-range-thumb {
    width: 14px;
    height: 36px;
    border: 2px solid #000000;
    border-radius: 0;
    background: #8b8b8b;
    box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.6), inset -2px -4px 0 rgb(0 0 0 / 0.45);
  }

  ${media.mouse} {
    &:hover:not([data-off]) {
      border-color: var(--edge);
    }
    & > input:hover:not(:disabled)::-webkit-slider-thumb {
      border-color: #ffffff;
      background: #a5a5b4;
    }
  }

  & > input:active:not(:disabled)::-webkit-slider-thumb {
    transform: scaleY(1.1);
  }

  &[data-off] {
    color: #c9c9cf;
    filter: saturate(0.2) brightness(0.7);
    & > input {
      cursor: not-allowed;
    }
  }

  &[data-invalid] {
    border-color: #ff5a4a;
    animation: ${refuse} 300ms steps(6);
  }
`;

export interface SlideProps {
  /** 拖的是什么，写在滑块上：「视距」。 */
  label: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  /** 拖着就一直叫。 */
  onChange: (value: number) => void;
  /** 数字怎么写：`(v) => t(`${v} 区块`, …)`。缺省只写数。 */
  format?: (value: number) => string;
  /** 滑块上写的整句，缺省「视距：10 区块」。 */
  children?: ReactNode;
  disabled?: boolean;
  invalid?: boolean;
  className?: string;
}

/** 游戏选项里那种滑块，字写在上面。方向键一格一格走。 */
export function Slide({
  label,
  value,
  min,
  max,
  step = 1,
  onChange,
  format = String,
  children,
  disabled,
  invalid,
  className,
}: SlideProps) {
  const field = useField({ label, invalid });
  const part = max > min ? Math.min(1, Math.max(0, (value - min) / (max - min))) : 0;
  return (
    <Track data-off={disabled ? "" : undefined} data-invalid={field["aria-invalid"] && ""} className={className}>
      <i style={{ width: `calc((100% - 22px) * ${part} + 9px)` }} />
      <b>{children ?? `${label}${t("：", ": ")}${format(value)}`}</b>
      <input
        {...field}
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        aria-valuetext={format(value)}
        onChange={(event) => {
          clickSound(0.8 + part * 0.5);
          onChange(Number(event.target.value));
        }}
      />
    </Track>
  );
}
