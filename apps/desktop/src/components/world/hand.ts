import { type RefObject, useEffect, useRef } from "react";

import type { Store } from "../../state/store";
import { clampScale, type View, zoomAbout } from "./view";

/**
 * 怎么拿这张地图：拖着走、松手滑一小段，滚轮和两指缩放时手底下的地方不动，双击放大，方向键和加减号也行。
 * 都只改 `sight`，画的人自己跟着画。
 *
 * How the map is held: drag and glide, wheel and pinch about the pointer, double-tap, and the keyboard.
 * Everything only moves `sight`; whoever draws follows it.
 */
export interface Hand {
  /** 从现在的地方平稳地走过去。 */
  fly: (to: View) => void;
  zoom: (times: number, dx?: number, dz?: number) => void;
  /** 人动过没有：动过以后就不再自己挪。 */
  touched: { current: boolean };
}

/** 没有要求减少动效。 / Motion is welcome. */
const lively = () => !window.matchMedia("(prefers-reduced-motion: reduce)").matches;

const FLY_MS = 260;
const TAP_PX = 6;
const TWICE_MS = 320;

export function useHand(
  box: RefObject<HTMLElement | null>,
  sight: Store<View>,
  onTap: (dx: number, dz: number, key: boolean) => void,
  onAway: () => void,
): Hand {
  const latest = useRef({ onTap, onAway });
  latest.current = { onTap, onAway };
  const touched = useRef(false);
  const hand = useRef<Hand & { stop: () => void } | null>(null);

  if (!hand.current) {
    let run = 0;
    /** 缩放要到多大，绕着哪一点。连着滚几格是往同一个目标上加。 */
    let aim: { scale: number; dx: number; dz: number } | null = null;
    const stop = () => {
      cancelAnimationFrame(run);
      run = 0;
      aim = null;
    };
    const fly = (to: View) => {
      stop();
      const from = sight.get();
      if (!lively()) return sight.set(to);
      const start = performance.now();
      const step = (now: number) => {
        const part = Math.min(1, (now - start) / FLY_MS);
        const eased = 1 - (1 - part) ** 3;
        sight.set(part === 1 ? to : {
          x: from.x + (to.x - from.x) * eased,
          z: from.z + (to.z - from.z) * eased,
          scale: from.scale * (to.scale / from.scale) ** eased,
        });
        run = part < 1 ? requestAnimationFrame(step) : 0;
      };
      run = requestAnimationFrame(step);
    };
    const zoom = (times: number, dx = 0, dz = 0) => {
      const from = aim?.scale ?? sight.get().scale;
      const scale = clampScale(from * times);
      if (!lively()) return sight.set(zoomAbout(sight.get(), scale, dx, dz));
      const moving = aim !== null;
      if (!moving) stop();
      aim = { scale, dx, dz };
      if (moving) return;
      let before = performance.now();
      const step = (now: number) => {
        if (!aim) return;
        const view = sight.get();
        const left = Math.log(aim.scale / view.scale);
        const share = 1 - Math.exp(-(now - before) / 45);
        before = now;
        if (Math.abs(left) < 0.004) {
          sight.set(zoomAbout(view, aim.scale, aim.dx, aim.dz));
          stop();
          return;
        }
        sight.set(zoomAbout(view, view.scale * Math.exp(left * share), aim.dx, aim.dz));
        run = requestAnimationFrame(step);
      };
      run = requestAnimationFrame(step);
    };
    hand.current = { fly, zoom, stop, touched };
  }

  useEffect(() => {
    const element = box.current;
    const own = hand.current;
    if (!element || !own) return;
    const fingers = new Map<number, { x: number; y: number }>();
    let moved = 0;
    let gliding = 0;
    let speed = { x: 0, z: 0, at: 0 };
    let pinch: { far: number; x: number; y: number } | null = null;
    let tapped = { at: 0, x: 0, y: 0 };

    const fromMiddle = (x: number, y: number) => {
      const at = element.getBoundingClientRect();
      return [x - at.left - at.width / 2, y - at.top - at.height / 2] as const;
    };
    const settle = () => {
      cancelAnimationFrame(gliding);
      own.stop();
    };
    const spread = () => {
      const [a, b] = [...fingers.values()];
      return { far: Math.max(1, Math.hypot(a.x - b.x, a.y - b.y)), x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
    };

    const down = (event: PointerEvent) => {
      if (event.button !== 0 || (event.target as Element).closest("button, a, [data-card]")) return;
      settle();
      fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
      if (fingers.size === 1) {
        moved = 0;
        speed = { x: 0, z: 0, at: performance.now() };
      } else {
        // 两只手指碰过就不算点。 / Two fingers are never a tap.
        moved = Infinity;
        if (fingers.size === 2) pinch = spread();
      }
      element.setPointerCapture(event.pointerId);
    };
    const move = (event: PointerEvent) => {
      const before = fingers.get(event.pointerId);
      if (!before || fingers.size > 2) return;
      const view = sight.get();
      if (fingers.size === 2 && pinch) {
        fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
        const now = spread();
        const [dx, dz] = fromMiddle(now.x, now.y);
        const carried = { ...view, x: view.x - (now.x - pinch.x) / view.scale, z: view.z - (now.y - pinch.y) / view.scale };
        touched.current = true;
        sight.set(zoomAbout(carried, (view.scale * now.far) / pinch.far, dx, dz));
        pinch = now;
        return;
      }
      const dx = event.clientX - before.x;
      const dy = event.clientY - before.y;
      if (moved < TAP_PX) {
        moved += Math.hypot(dx, dy);
        // 抖了一两下不算拖，等真的走开了再动。
        if (moved < TAP_PX) {
          fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
          return;
        }
        element.dataset.held = "";
      }
      fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
      const now = performance.now();
      const gap = Math.max(1, now - speed.at);
      const keep = Math.exp(-gap / 40);
      speed = { x: speed.x * keep + (dx / gap) * (1 - keep), z: speed.z * keep + (dy / gap) * (1 - keep), at: now };
      touched.current = true;
      sight.set({ ...view, x: view.x - dx / view.scale, z: view.z - dy / view.scale });
    };
    const glide = () => {
      let { x, z } = speed;
      if (!lively() || performance.now() - speed.at > 60 || Math.hypot(x, z) < 0.15) return;
      let before = performance.now();
      const step = (now: number) => {
        const gap = Math.min(50, now - before);
        before = now;
        const view = sight.get();
        sight.set({ ...view, x: view.x - (x * gap) / view.scale, z: view.z - (z * gap) / view.scale });
        const slower = Math.exp(-gap / 180);
        x *= slower;
        z *= slower;
        if (Math.hypot(x, z) > 0.02) gliding = requestAnimationFrame(step);
      };
      gliding = requestAnimationFrame(step);
    };
    const up = (event: PointerEvent) => {
      if (!fingers.delete(event.pointerId)) return;
      pinch = null;
      if (fingers.size) {
        speed = { x: 0, z: 0, at: 0 };
        return;
      }
      delete element.dataset.held;
      if (event.type === "pointercancel") return;
      if (moved >= TAP_PX) {
        if (moved !== Infinity) glide();
        return;
      }
      const [dx, dz] = fromMiddle(event.clientX, event.clientY);
      const twice = performance.now() - tapped.at < TWICE_MS && Math.hypot(event.clientX - tapped.x, event.clientY - tapped.y) < 24;
      tapped = { at: twice ? 0 : performance.now(), x: event.clientX, y: event.clientY };
      if (twice) {
        touched.current = true;
        latest.current.onAway();
        own.zoom(2, dx, dz);
      } else latest.current.onTap(dx, dz, false);
    };
    const wheel = (event: WheelEvent) => {
      if ((event.target as Element).closest("[data-card]")) return;
      event.preventDefault();
      cancelAnimationFrame(gliding);
      const lines = event.deltaMode === 1 ? 24 : event.deltaMode === 2 ? 400 : 1;
      // 触控板上两指捏合也是滚轮事件，带着 ctrl，数小得多。 / A trackpad pinch is a small wheel with ctrl.
      const amount = Math.max(-240, Math.min(240, event.deltaY * lines)) * (event.ctrlKey ? 0.012 : 0.0026);
      const [dx, dz] = fromMiddle(event.clientX, event.clientY);
      touched.current = true;
      own.zoom(Math.exp(-amount), dx, dz);
    };
    const key = (event: KeyboardEvent) => {
      if (event.target !== element || event.ctrlKey || event.metaKey || event.altKey) return;
      const far = event.shiftKey ? 240 : 80;
      const way = { ArrowLeft: [-far, 0], ArrowRight: [far, 0], ArrowUp: [0, -far], ArrowDown: [0, far] }[event.key];
      if (way) {
        const { x, z, scale } = sight.get();
        cancelAnimationFrame(gliding);
        own.stop();
        // 一直按着时一格接一格，不用动画。 / Held keys repeat fast enough on their own.
        const to = { x: x + way[0] / scale, z: z + way[1] / scale, scale };
        if (event.repeat) sight.set(to);
        else own.fly(to);
      } else if (event.key === "+" || event.key === "=") own.zoom(2);
      else if (event.key === "-" || event.key === "_") own.zoom(0.5);
      else if (event.key === "Enter" || event.key === " ") latest.current.onTap(0, 0, true);
      else return;
      touched.current = true;
      event.preventDefault();
    };
    element.addEventListener("pointerdown", down);
    element.addEventListener("pointermove", move);
    element.addEventListener("pointerup", up);
    element.addEventListener("pointercancel", up);
    element.addEventListener("wheel", wheel, { passive: false });
    element.addEventListener("keydown", key);
    return () => {
      settle();
      element.removeEventListener("pointerdown", down);
      element.removeEventListener("pointermove", move);
      element.removeEventListener("pointerup", up);
      element.removeEventListener("pointercancel", up);
      element.removeEventListener("wheel", wheel);
      element.removeEventListener("keydown", key);
    };
  }, [box, sight]);

  return hand.current;
}
