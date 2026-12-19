import { isPanel } from "../api/panel";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState } from "react";
import styled from "styled-components";

import { drawFallback } from "./fallback";
import { type WorldMode, WorldRenderer } from "./WorldRenderer";

/**
 * 铺满窗口的背景世界。
 *
 * 有 WebGL2 时是会动的体素世界；没有（或者着色器编译不过）时退回一张静态的像素天空。
 * `day` 是 0（夜）或 1（昼），`mode` 决定跑多快，见 [`WorldRenderer`]。
 * 系统要求减少动效时，不管 `mode` 是什么都只画静止的一帧。
 *
 * The full-window backdrop world: an animated voxel scene with WebGL2, otherwise a
 * static pixel sky. With reduced motion requested it only ever draws a still frame.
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
  transition: opacity ${({ theme }) => theme.motion.slow}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

const REDUCED_MOTION = "(prefers-reduced-motion: reduce)";

interface WorldBackdropProps {
  day: number;
  mode: WorldMode;
}

export function WorldBackdrop({ day, mode }: WorldBackdropProps) {
  const frameRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const fallbackRef = useRef<HTMLCanvasElement>(null);
  const rendererRef = useRef<WorldRenderer | null>(null);
  const [fallback, setFallback] = useState(false);
  const [ready, setReady] = useState(false);
  const [reduced, setReduced] = useState(() => window.matchMedia(REDUCED_MOTION).matches);
  const dayRef = useRef(day);
  dayRef.current = day;
  const effectiveMode: WorldMode = reduced ? "still" : mode;
  const modeRef = useRef(effectiveMode);
  modeRef.current = effectiveMode;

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
      console.warn("背景世界退回静态画面：", reason);
      setFallback(true);
    };
    let renderer: WorldRenderer;
    try {
      renderer = new WorldRenderer(canvas, dayRef.current, { onReady: () => setReady(true), onFail: fail });
    } catch (reason) {
      fail(reason);
      return;
    }
    rendererRef.current = renderer;
    renderer.setMode(modeRef.current);
    renderer.setHidden(document.hidden);
    renderer.setFocused(document.hasFocus());

    const observer = new ResizeObserver(([entry]) =>
      renderer.resize(Math.round(entry.contentRect.width), Math.round(entry.contentRect.height)),
    );
    observer.observe(frame);
    // 有的窗口最小化时文档仍是 visible。 / Some minimized windows stay visible to the document.
    const appWindow = isPanel ? null : getCurrentWindow();
    let check = 0;
    const onVisibility = async () => {
      const current = ++check;
      if (document.hidden) {
        renderer.setHidden(true);
        return;
      }
      const minimized = await appWindow?.isMinimized().catch(() => false);
      if (current === check) renderer.setHidden(Boolean(minimized));
    };
    const unlisten = appWindow ? [appWindow.onResized(onVisibility), appWindow.onFocusChanged(onVisibility)] : [];
    void onVisibility();
    const onFocus = () => renderer.setFocused(true);
    const onBlur = () => renderer.setFocused(false);
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);
    if (import.meta.env.DEV) {
      Object.assign(window, { bambooWorld: renderer });
    }

    return () => {
      observer.disconnect();
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
      check += 1;
      unlisten.forEach((pending) => void pending.then((stop) => stop()).catch(() => {}));
      renderer.dispose();
      rendererRef.current = null;
    };
  }, []);

  useEffect(() => {
    rendererRef.current?.setMode(effectiveMode);
  }, [effectiveMode]);

  useEffect(() => {
    rendererRef.current?.setDay(day);
  }, [day]);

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
      {fallback ? <Canvas ref={fallbackRef} $ready /> : <Canvas ref={canvasRef} $ready={ready} />}
    </Frame>
  );
}
