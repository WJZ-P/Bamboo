import { useEffect, useRef } from "react";
import styled from "styled-components";

import { HISTORY_LENGTH } from "../../state/metricsStore";

/**
 * 性能曲线，画在 canvas 上。
 *
 * 画布的分辨率是 CSS 尺寸的一半，再用 `image-rendering: pixelated` 放大两倍，所以线宽、
 * 网格都正好是一个美术像素。每个采样占一段等宽的台阶，最新的在最右边，和任务管理器
 * 一样从右往左流；面积用棋盘抖动填充。数据每秒才来一次，所以只在数据或尺寸变了时重画，
 * 平时不占帧循环。
 *
 * Metric charts on canvas, drawn at half the CSS resolution and scaled up with nearest
 * filtering so every line is exactly one art pixel. They redraw only when the data or
 * size changes.
 */
export interface Series {
  values: number[];
  /** 线的颜色；不给就只画面积，不描线。 */
  stroke?: string;
  /** 有填充色时画成面积图，没有时只画线。 */
  fill?: string;
  /** 线画成虚线。 */
  dashed?: boolean;
}

const Frame = styled.div`
  position: relative;
  flex: 1;
  min-width: 0;
  min-height: 0;
`;

const Canvas = styled.canvas`
  position: absolute;
  top: 0;
  left: 0;
  display: block;
  image-rendering: pixelated;
`;

/**
 * 棋盘抖动的填充图案：隔一个像素填一个，远看是半透明的面。图案跟着画布原点对齐，一块面
 * 只要一次 `fillRect`；逐个像素填的话，两张大图每秒要发几万条绘图指令。
 *
 * A checkerboard fill anchored to the canvas origin, so an area costs one `fillRect`
 * instead of one per pixel.
 */
const checkers = new Map<string, CanvasPattern | string>();

function checker(context: CanvasRenderingContext2D, color: string) {
  let pattern = checkers.get(color);
  if (pattern === undefined) {
    const tile = document.createElement("canvas");
    tile.width = tile.height = 2;
    const brush = tile.getContext("2d");
    if (brush) {
      brush.fillStyle = color;
      brush.fillRect(0, 0, 1, 1);
      brush.fillRect(1, 1, 1, 1);
    }
    pattern = context.createPattern(tile, "repeat") ?? color;
    checkers.set(color, pattern);
  }
  return pattern;
}

function draw(canvas: HTMLCanvasElement, cssWidth: number, cssHeight: number, series: Series[], max: number, grid: string | null) {
  const width = Math.max(1, Math.floor(cssWidth / 2));
  const height = Math.max(1, Math.floor(cssHeight / 2));
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
    canvas.style.width = `${width * 2}px`;
    canvas.style.height = `${height * 2}px`;
  }
  const context = canvas.getContext("2d");
  if (!context) {
    return;
  }
  context.clearRect(0, 0, width, height);

  if (grid) {
    context.fillStyle = checker(context, grid);
    for (let row = 1; row < 4; row += 1) {
      context.fillRect(0, Math.round((height * row) / 4), width, 1);
    }
    for (let column = 1; column < 6; column += 1) {
      context.fillRect(Math.round((width * column) / 6), 0, 1, height);
    }
  }

  const xAt = (slot: number) => Math.round((slot / HISTORY_LENGTH) * width);
  for (const { values, stroke, fill, dashed } of series) {
    if (values.length === 0) {
      continue;
    }
    const offset = HISTORY_LENGTH - values.length;
    const tops = values.map((value) => {
      const ratio = Math.min(Math.max(value / max, 0), 1);
      return Math.min(height - 1, Math.round((1 - ratio) * (height - 1)));
    });

    if (fill) {
      context.fillStyle = checker(context, fill);
      tops.forEach((top, index) => {
        const left = xAt(offset + index);
        context.fillRect(left, top + 1, xAt(offset + index + 1) - left, height - top - 1);
      });
    }

    if (!stroke) {
      continue;
    }
    context.fillStyle = stroke;
    tops.forEach((top, index) => {
      const left = xAt(offset + index);
      const right = xAt(offset + index + 1);
      if (dashed) {
        // 虚线按画布的横坐标对齐，两个像素画、两个像素空。
        for (let x = left; x < right; x += 1) {
          if (x % 4 < 2) context.fillRect(x, top, 1, 1);
        }
      } else {
        context.fillRect(left, top, right - left, 1);
      }
      // 相邻两段之间补一条竖线，连成台阶。
      const previous = tops[index - 1];
      if (previous !== undefined && previous !== top && !dashed) {
        context.fillRect(left, Math.min(previous, top), 1, Math.abs(previous - top) + 1);
      }
    });
  }
}

interface ChartProps {
  series: Series[];
  max: number;
  /** 网格线的颜色；不给就不画网格（小图用）。 */
  grid?: string;
  className?: string;
}

export function PixelChart({ series, max, grid, className }: ChartProps) {
  const frameRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const latest = useRef({ series, max, grid });
  latest.current = { series, max, grid };

  useEffect(() => {
    const frame = frameRef.current;
    const canvas = canvasRef.current;
    if (!frame || !canvas) {
      return;
    }
    const paint = () =>
      draw(canvas, frame.clientWidth, frame.clientHeight, latest.current.series, latest.current.max, latest.current.grid ?? null);
    const observer = new ResizeObserver(paint);
    observer.observe(frame);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const frame = frameRef.current;
    const canvas = canvasRef.current;
    if (frame && canvas) {
      draw(canvas, frame.clientWidth, frame.clientHeight, series, max, grid ?? null);
    }
  }, [series, max, grid]);

  return (
    <Frame ref={frameRef} className={className} aria-hidden>
      <Canvas ref={canvasRef} />
    </Frame>
  );
}
