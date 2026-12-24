import {
  type FocusEvent, isValidElement, type PointerEvent, type ReactNode, useLayoutEffect, useRef, useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { onDark } from "./styles";

/**
 * 紫边框的提示，和游戏里一样跟着鼠标走；键盘走到时出现在它底下，触屏点物品时出现在手指上面。
 *
 * 用法：`<div {...tip({ title: "钻石", lore: "17 个" })}>`。整个界面只有一个 `<Tips />`（在 `<Overlays />` 里）。
 *
 * The purple tooltip. It follows the mouse, sits under whatever the keyboard focuses, and shows on tap
 * for things that do nothing else. Spread `tip(…)` on any element.
 */
export interface TipLines {
  title: ReactNode;
  /** 标题的颜色，物品稀有度那样用；缺省白。 */
  hue?: string;
  /** 灰字，说清是什么。 */
  lore?: ReactNode;
  /** 蓝字，怎么用、多少。 */
  note?: ReactNode;
}
export type TipBody = TipLines | ReactNode;

interface Shown {
  owner: Element;
  body: TipBody;
}

let shown: Shown | null = null;
let at = { x: 0, y: 0, under: false };
let sheet: HTMLElement | null = null;
const watchers = new Set<() => void>();

function put(next: Shown | null) {
  if (next === shown || (next && shown && next.owner === shown.owner && next.body === shown.body)) return;
  shown = next;
  watchers.forEach((watcher) => watcher());
}

/** 直接挪，不重画。出了屏幕就换到另一边。 / Moved directly, so following the mouse renders nothing. */
function place() {
  if (!sheet) return;
  const { offsetWidth: wide, offsetHeight: high } = sheet;
  const left = at.under ? at.x - wide / 2 : at.x + 18 + wide > innerWidth - 8 ? at.x - wide - 12 : at.x + 18;
  const top = at.under ? (at.y + high + 8 > innerHeight ? at.y - high - 60 : at.y) : at.y - 30;
  const x = Math.max(8, Math.min(innerWidth - wide - 8, left));
  const y = Math.max(8, Math.min(innerHeight - high - 8, top));
  sheet.style.transform = `translate(${Math.round(x / 2) * 2}px, ${Math.round(y / 2) * 2}px)`;
}

export const hideTip = () => put(null);

const lines = (body: TipBody): body is TipLines =>
  typeof body === "object" && body !== null && !isValidElement(body) && "title" in body;

/**
 * 铺在元素上的一组属性。`tap` 给点了也不会发生什么的东西用：触屏点一下就看得到说明。
 *
 * `tap` is for things a press does nothing to, so a touch can read them too.
 */
export function tip(body: TipBody, { tap }: { tap?: boolean } = {}) {
  if (body === null || body === undefined || body === false) return {};
  const said = lines(body) ? [body.lore, body.note].filter((part) => typeof part === "string").join(" ") : "";
  return {
    "aria-description": said || undefined,
    onPointerMove: (event: PointerEvent) => {
      if (event.pointerType !== "mouse" || event.buttons) return;
      at = { x: event.clientX, y: event.clientY, under: false };
      put({ owner: event.currentTarget, body });
      place();
    },
    onPointerLeave: (event: PointerEvent) => {
      if (event.pointerType === "mouse") hideTip();
    },
    onPointerUp: (event: PointerEvent) => {
      if (!tap || event.pointerType === "mouse") return;
      at = { x: event.clientX, y: event.clientY - 40, under: false };
      put({ owner: event.currentTarget, body });
      place();
    },
    onFocus: (event: FocusEvent) => {
      if (event.target !== event.currentTarget || !event.currentTarget.matches(":focus-visible")) return;
      const box = event.currentTarget.getBoundingClientRect();
      at = { x: box.left + box.width / 2, y: box.bottom + 10, under: true };
      put({ owner: event.currentTarget, body });
      place();
    },
    onBlur: hideTip,
  };
}

// 换页、列表更新以后，提示的主人可能已经不在鼠标底下了。 / The owner may be gone from under the pointer.
document.addEventListener("pointerover", (event) => {
  if (shown && !at.under && !shown.owner.contains(event.target as Node)) hideTip();
});
document.addEventListener("pointerdown", hideTip, true);
document.addEventListener("scroll", hideTip, true);
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") hideTip();
});

const rise = keyframes`
  from { opacity: 0; }
`;

const Sheet = styled.div`
  position: fixed;
  top: 0;
  left: 0;
  z-index: 90;
  max-width: min(340px, calc(100vw - 16px));
  padding: 6px 12px 8px;
  border: 2px solid;
  border-image: linear-gradient(#5000ff, #28007f) 1;
  background: rgb(16 0 16 / 0.95);
  box-shadow: 0 0 0 2px rgb(16 0 16 / 0.95);
  ${onDark}
  overflow-wrap: anywhere;
  pointer-events: none;
  animation: ${rise} 100ms steps(3);

  & > p {
    color: #a8a8a8;
  }

  & > em {
    display: block;
    color: #8f8fff;
    font-style: normal;
  }
`;

export function Tips() {
  const now = useSyncExternalStore(
    (watcher) => {
      watchers.add(watcher);
      return () => {
        watchers.delete(watcher);
      };
    },
    () => shown,
  );
  const own = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    sheet = own.current;
    place();
  }, [now]);
  if (!now) return null;
  const { body } = now;
  return createPortal(
    // 说明已经写在主人的 `aria-description` 里，这里不再念一遍。
    <Sheet ref={own} aria-hidden>
      {lines(body) ? (
        <>
          <div style={{ color: body.hue }}>{body.title}</div>
          {body.lore && <p>{body.lore}</p>}
          {body.note && <em>{body.note}</em>}
        </>
      ) : (
        body
      )}
    </Sheet>,
    document.body,
  );
}
