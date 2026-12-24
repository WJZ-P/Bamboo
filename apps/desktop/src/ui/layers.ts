import { type RefObject, useEffect, useLayoutEffect, useRef } from "react";

/**
 * 叠在页面上的东西（弹窗、浮层、下拉）排成一摞，最上面的说了算：
 *
 * - Esc 只关最上面那个；
 * - 有弹窗时，页面和它底下的层整个按不到（`inert`），Tab 走不出去；
 * - 关掉以后焦点回到打开它的地方，那里已经没了就回到页面正文。
 *
 * 不用 `<dialog>`：它会把外面的一切都变成按不到，弹窗开着时弹出来的通知就点不了「撤销」。
 *
 * Whatever floats over the page is a stack. Escape closes the top one, a modal makes everything below
 * it inert, and focus returns to where it came from. Native `<dialog>` would also freeze the toasts.
 */
interface Layer {
  box: HTMLElement;
  modal: boolean;
  close: () => void;
}

const stack: Layer[] = [];

function settle() {
  const top = stack.findLastIndex((layer) => layer.modal);
  const root = document.getElementById("root");
  if (root) root.inert = top >= 0;
  stack.forEach((layer, index) => {
    layer.box.inert = index < top;
  });
}

window.addEventListener(
  "keydown",
  (event) => {
    if (event.key !== "Escape" || event.defaultPrevented) return;
    // 输入法选字时的 Esc 是取消选字，不是关窗；Safari 那时只给得出 229。 / Escape inside an IME.
    if (event.isComposing || event.keyCode === 229) return;
    const layer = stack.at(-1);
    if (layer) {
      event.preventDefault();
      layer.close();
    }
  },
);

interface LayerOptions {
  modal?: boolean;
  /** Esc 和点外面都走它。 */
  onClose: () => void;
  /** 打开时焦点放哪；不给就放在第一个能填、能按的上面，`false` 是留在原处。 */
  focus?: false | ((box: HTMLElement) => HTMLElement | null | undefined);
  /** 关掉以后焦点回哪；不给就回打开前的地方。 */
  back?: () => HTMLElement | null | undefined;
}

export const FOCUSABLE =
  "input:not(:disabled), textarea:not(:disabled), select:not(:disabled), button:not(:disabled), a[href], [tabindex]:not([tabindex='-1'])";

/** 把一个浮着的盒子放进这一摞，盒子没了就拿出来。 */
export function useLayer(box: RefObject<HTMLElement | null>, options: LayerOptions) {
  const latest = useRef(options);
  useLayoutEffect(() => {
    latest.current = options;
  });
  useEffect(() => {
    const element = box.current;
    if (!element) return;
    const before = document.activeElement as HTMLElement | null;
    const layer: Layer = { box: element, modal: latest.current.modal ?? false, close: () => latest.current.onClose() };
    stack.push(layer);
    settle();
    const { focus } = latest.current;
    if (focus !== false && !element.contains(document.activeElement)) {
      const first = focus?.(element) ?? element.querySelector<HTMLElement>("[data-autofocus]")
        ?? element.querySelector<HTMLElement>(FOCUSABLE) ?? element;
      first.focus({ preventScroll: true });
    }
    return () => {
      const held = element.contains(document.activeElement) || document.activeElement === document.body;
      stack.splice(stack.indexOf(layer), 1);
      settle();
      // 焦点已经自己去了别处（点了另一个按钮）就不抢回来。 / Do not steal focus that has moved on.
      if (!held) return;
      const to = latest.current.back?.() ?? before;
      (to?.isConnected ? to : document.querySelector<HTMLElement>("main"))?.focus({ preventScroll: true });
    };
  }, [box]);
}

/** 点在盒子外面就关。`keep` 是打开它的那个按钮：点它由它自己决定关不关。 */
export function useOutside(
  box: RefObject<HTMLElement | null>,
  onClose: () => void,
  keep?: () => HTMLElement | null | undefined,
) {
  const latest = useRef({ onClose, keep });
  useLayoutEffect(() => {
    latest.current = { onClose, keep };
  });
  useEffect(() => {
    const press = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!box.current?.contains(target) && !latest.current.keep?.()?.contains(target)) latest.current.onClose();
    };
    document.addEventListener("pointerdown", press, true);
    return () => document.removeEventListener("pointerdown", press, true);
  }, [box]);
}
