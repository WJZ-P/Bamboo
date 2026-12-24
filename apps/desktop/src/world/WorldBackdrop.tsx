import { memo, useEffect, useRef, useState } from "react";
import styled from "styled-components";

import { t } from "../i18n";
import { attention } from "../state/attention";
import { drawFallback } from "./fallback";
import { WorldRenderer } from "./WorldRenderer";

/**
 * 铺满窗口的背景世界。
 *
 * 有显卡加速时是会动的体素世界；没有（或者着色器编译不过）时退回一张静态的像素天空。
 * `day` 是 0（夜）或 1（昼）。镜头只在 `front`（总览页，世界露在外面）而且有人在看
 * 窗口时往前飞，别的时候停住不画。用户关掉动画或者系统要求减少动效时，昼夜也直接切。
 *
 * The full-window backdrop world: an animated voxel scene with a GPU, otherwise a static
 * pixel sky. The camera only flies on the overview page while someone is looking; with
 * `still` or reduced motion requested it only ever draws still frames.
 */
const Frame = styled.div`
  position: absolute;
  inset: 0;
  overflow: hidden;
  background: #070912;
  pointer-events: none;
`;

/** 第一帧画出来之前是透明的，画好了再淡入，不会先闪一下黑屏。 */
const Canvas = styled.canvas<{ $ready: boolean }>`
  position: absolute;
  top: 0;
  left: 0;
  display: block;
  image-rendering: pixelated;
  opacity: ${({ $ready }) => ($ready ? 1 : 0)};
  transition: opacity 300ms var(--out);

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

const REDUCED_MOTION = "(prefers-reduced-motion: reduce)";

interface WorldBackdropProps {
  day: number;
  /** 总览页：世界没被面板盖住。 */
  front: boolean;
  /** 用户在设置里关掉了动画。 */
  still: boolean;
  /** 没有显卡、改画静态天空时调用。 */
  onStatic: () => void;
}

export const WorldBackdrop = memo(function WorldBackdrop({ day, front, still: paused, onStatic }: WorldBackdropProps) {
  const frameRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const fallbackRef = useRef<HTMLCanvasElement>(null);
  const rendererRef = useRef<WorldRenderer | null>(null);
  const [fallback, setFallback] = useState(false);
  const [ready, setReady] = useState(false);
  const [reduced, setReduced] = useState(() => window.matchMedia(REDUCED_MOTION).matches);
  const dayRef = useRef(day);
  dayRef.current = day;
  const still = paused || reduced;

  useEffect(() => {
    const query = window.matchMedia(REDUCED_MOTION);
    const update = () => setReduced(query.matches);
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    const frame = frameRef.current;
    const canvas = canvasRef.current;
    if (!frame || !canvas) {
      return;
    }
    const fail = (reason: unknown) => {
      console.warn(t("背景世界退回静态画面：", "The backdrop fell back to a still picture:"), reason);
      setFallback(true);
      onStatic();
    };
    let renderer: WorldRenderer;
    try {
      renderer = new WorldRenderer(canvas, dayRef.current, { onReady: () => setReady(true), onFail: fail });
    } catch (reason) {
      fail(reason);
      return;
    }
    rendererRef.current = renderer;
    const observer = new ResizeObserver(([entry]) =>
      renderer.resize(Math.round(entry.contentRect.width), Math.round(entry.contentRect.height)),
    );
    observer.observe(frame);
    if (import.meta.env.DEV) {
      Object.assign(window, { bambooWorld: renderer });
    }

    return () => {
      observer.disconnect();
      renderer.dispose();
      rendererRef.current = null;
    };
  }, [onStatic]);

  useEffect(() => {
    const apply = () => {
      const { visible, attended } = attention.getSnapshot();
      rendererRef.current?.setHidden(!visible);
      rendererRef.current?.setMoving(front && attended && !still, still);
    };
    apply();
    return attention.subscribe(apply);
  }, [front, still]);

  useEffect(() => {
    rendererRef.current?.setDay(day, still);
  }, [day, still]);

  // 静态回退：尺寸或昼夜变了就重画一次。
  useEffect(() => {
    const frame = frameRef.current;
    const canvas = fallbackRef.current;
    if (!fallback || !frame || !canvas) {
      return;
    }
    const paint = () => drawFallback(canvas, frame.clientWidth, frame.clientHeight, day >= 0.5);
    paint();
    const observer = new ResizeObserver(paint);
    observer.observe(frame);
    return () => observer.disconnect();
  }, [fallback, day]);

  return (
    <Frame ref={frameRef} aria-hidden>
      {/* 要两张不同的画布：拿过 WebGL 上下文的画布再也拿不到 2D 上下文，静态天空会画不出来。 */}
      {fallback
        ? <Canvas key="still" ref={fallbackRef} $ready />
        : <Canvas key="world" ref={canvasRef} $ready={ready} />}
    </Frame>
  );
});
