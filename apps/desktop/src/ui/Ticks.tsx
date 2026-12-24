import { type CSSProperties, useLayoutEffect, useRef } from "react";
import styled from "styled-components";

import { t } from "../i18n";

const Frame = styled.div`
  position: relative;
  min-width: 0;

  & > canvas {
    width: 100%;
    height: 100%;
    border: 2px solid #000000;
    background: rgb(0 0 0 / 0.55);
  }

  & > span {
    position: absolute;
    left: 6px;
    padding: 0 6px;
    background: rgb(60 60 60 / 0.8);
    font-size: var(--tiny);
    line-height: 18px;
    text-shadow: none;
    pointer-events: none;
  }
`;

export interface TicksProps {
  /** 最近几刻各用了多少毫秒，新的在最后。最多画 `count` 根。 */
  values: readonly number[];
  /** 一共留几根的位置，缺省 200：正好 10 秒。 */
  count?: number;
  /** 上限，缺省 50。 */
  limit?: number;
  /** 虚线上写什么，缺省「50 毫秒，过了就卡」。 */
  limitLabel?: string;
  /** 读屏念的一句：「最近十秒每刻最多 28 毫秒」。 */
  label: string;
  /** 多高，缺省 120。 */
  height?: number;
  className?: string;
  style?: CSSProperties;
}

/** 从绿到黄到红：离上限越近越红。 */
const color = (part: number, light: number) => `hsl(${Math.round(120 - Math.min(1, Math.max(0, part - 0.2) / 0.8) * 120)} 85% ${light}%)`;

/**
 * F3 里那张刻耗时图：一刻一根柱，新的从右边进来。数据变了才画一次，自己不转。
 *
 * The debug screen's tick graph, one bar per tick. It paints when the values change and never on its own.
 */
export function Ticks({ values, count = 200, limit = 50, limitLabel, label, height = 120, className, style }: TicksProps) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const tall = Math.floor((height - 4) / 2);
  /** 竖着画到上限的 1.5 倍，虚线在三分之一高的地方。 */
  const top = limit * 1.5;
  useLayoutEffect(() => {
    const surface = canvas.current;
    const pen = surface?.getContext("2d");
    if (!surface || !pen) return;
    surface.width = count;
    surface.height = tall;
    values.slice(-count).forEach((ms, index, shown) => {
      const left = count - shown.length + index;
      const high = Math.max(1, Math.min(tall, Math.round((ms / top) * tall)));
      pen.fillStyle = color(ms / limit, 46);
      pen.fillRect(left, tall - high, 1, high);
      pen.fillStyle = color(ms / limit, 72);
      pen.fillRect(left, tall - high, 1, 1);
    });
    pen.fillStyle = "rgba(255, 255, 255, 0.6)";
    const line = tall - Math.round((limit / top) * tall);
    for (let left = 0; left < count; left += 4) pen.fillRect(left, line, 2, 1);
  }, [values, count, limit, tall, top]);
  return (
    <Frame className={className} style={{ height, ...style }}>
      <canvas ref={canvas} role="img" aria-label={label} />
      <span aria-hidden style={{ top: (tall - Math.round((limit / top) * tall)) * 2 - 18 }}>
        {limitLabel ?? t(`${limit} 毫秒，过了就卡`, `${limit} ms. Over that it lags`)}
      </span>
    </Frame>
  );
}
