import { type KeyboardEvent, type ReactNode, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import styled from "styled-components";

import { usePhone } from "../theme";
import { Button, type ButtonProps } from "./Button";
import { type IconName, Icon } from "./Icon";
import { useLayer, useOutside } from "./layers";
import { media } from "./styles";

const Sheet = styled.div`
  position: fixed;
  z-index: 50;
  display: grid;
  gap: 12px;
  max-width: calc(100vw - 24px);
  max-height: calc(100dvh - 24px);
  padding: 16px var(--edge) var(--edge);
  overflow-y: auto;
  overscroll-behavior: contain;
  background: var(--panel);
  outline: 2px solid var(--line);

  &:focus-visible {
    outline-color: var(--line);
  }

  ${media.phone} {
    right: 0;
    bottom: 0;
    left: 0;
    max-width: none;
    padding-bottom: max(var(--edge), env(safe-area-inset-bottom));
  }
`;

const Veil = styled.div`
  position: fixed;
  inset: 0;
  z-index: 50;
  background: var(--veil);
`;

export interface PopoverProps {
  /** 从谁底下展开。 */
  anchor: HTMLElement | null;
  /** 读屏念的名字。 */
  label: string;
  onClose: () => void;
  /** 和按钮的哪一边对齐，缺省右边。放不下会自己挪。 */
  align?: "start" | "end";
  /** 多宽，缺省 360；`"anchor"` 是和按钮一样宽。 */
  width?: number | "anchor";
  /** 里面是一串选项、一份菜单时换成别的角色。 */
  role?: "dialog" | "menu" | "none";
  /** 焦点留在按钮上，由它管键盘。下拉用。 / Leave focus on the button, which handles the keys. */
  keepFocus?: boolean;
  children: ReactNode;
  className?: string;
}

/**
 * 从按钮底下展开的一小块，手机上贴着屏幕底边。点外面、Esc、窗口变了就关。
 *
 * A small panel under its button, or along the bottom edge on phones.
 */
export function Popover({
  anchor,
  label,
  onClose,
  align = "end",
  width = 360,
  role = "dialog",
  keepFocus,
  children,
  className,
}: PopoverProps) {
  const box = useRef<HTMLDivElement>(null);
  const phone = usePhone();
  useLayer(box, { onClose, back: () => anchor, focus: keepFocus ? false : undefined });
  useOutside(box, onClose, () => anchor);

  // 直接写样式，不走状态：放好之前不会先闪一下，焦点也进得去。 / Placed before the first paint.
  useLayoutEffect(() => {
    const sheet = box.current;
    if (!sheet || !anchor) return;
    const settle = () => {
      if (phone) return sheet.removeAttribute("style");
      const at = anchor.getBoundingClientRect();
      const wide = width === "anchor" ? at.width : Math.min(width, innerWidth - 24);
      sheet.style.width = `${wide}px`;
      sheet.style.maxHeight = "";
      const want = sheet.offsetHeight;
      const below = innerHeight - at.bottom - 20;
      const above = at.top - 20;
      const up = below < Math.min(want, 240) && above > below;
      const high = Math.min(want, Math.max(120, up ? above : below));
      const left = align === "end" ? at.right - wide : at.left;
      sheet.style.maxHeight = `${high}px`;
      sheet.style.left = `${Math.max(12, Math.min(innerWidth - wide - 12, left))}px`;
      sheet.style.top = `${up ? Math.max(12, at.top - 8 - high) : at.bottom + 8}px`;
    };
    settle();
    window.addEventListener("resize", settle);
    return () => window.removeEventListener("resize", settle);
  }, [phone, anchor, align, width]);

  return createPortal(
    <>
      {phone && <Veil />}
      <Sheet
        ref={box}
        role={role === "none" ? undefined : role}
        aria-label={label}
        tabIndex={-1}
        className={className}
      >
        {children}
      </Sheet>
    </>,
    document.body,
  );
}

export interface PopoverButtonProps extends Omit<ButtonProps, "onClick" | "children"> {
  /** 按钮上写什么。 */
  children: ReactNode;
  /** 展开的那块读屏念的名字，不给就用按钮的字。 */
  panelLabel?: string;
  align?: PopoverProps["align"];
  panelWidth?: PopoverProps["width"];
  /** 展开的内容。`close` 关掉它，焦点回到按钮上。 */
  panel: (close: () => void) => ReactNode;
}

/** 按一下展开、再按一下收起的按钮。 */
export function PopoverButton({ children, panel, panelLabel, align, panelWidth, ...rest }: PopoverButtonProps) {
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);
  return (
    <>
      <Button {...rest} ref={button} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
        {children}
      </Button>
      {open && (
        <Popover
          anchor={button.current}
          label={panelLabel ?? button.current?.textContent ?? ""}
          align={align}
          width={panelWidth}
          onClose={close}
        >
          {panel(close)}
        </Popover>
      )}
    </>
  );
}

// ---------------------------------------------------------------- 一串动作

const Items = styled.div`
  display: grid;
  margin: -8px -12px;
`;

const Action = styled.button`
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 40px;
  padding: 0 12px;
  text-align: left;

  &:focus-visible {
    outline-offset: -2px;
  }

  ${media.mouse} {
    &:hover:not(:disabled) {
      background: var(--raise);
    }
  }

  &:disabled {
    color: var(--dim);
  }

  ${media.touch} {
    min-height: 48px;
  }
`;

export interface MenuItem {
  label: string;
  icon?: IconName;
  disabled?: boolean;
  onClick: () => void;
}

export interface MenuButtonProps extends Omit<ButtonProps, "onClick" | "children"> {
  children: ReactNode;
  /** 菜单读屏念的名字，不给就用按钮的字。 */
  menuLabel?: string;
  /** 是假的就跳过，方便按情况列。 */
  items: readonly (MenuItem | false | null | undefined)[];
  align?: PopoverProps["align"];
}

/** 放不下的几个动作收成一个按钮。上下键走，回车做，做完菜单先收起来。 */
export function MenuButton({ children, items, menuLabel, align, ...rest }: MenuButtonProps) {
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    const all = [...event.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled)")];
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1 }[event.key];
    if (event.key === "Tab") close();
    if (next === undefined) return;
    event.preventDefault();
    all[(next + all.length) % all.length]?.focus();
  };
  return (
    <>
      <Button {...rest} ref={button} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>
        {children}
      </Button>
      {open && (
        <Popover
          anchor={button.current}
          label={menuLabel ?? button.current?.textContent ?? ""}
          role="menu"
          align={align}
          width={220}
          onClose={close}
        >
          <Items onKeyDown={keys}>
            {items.map(
              (item) =>
                item && (
                  <Action
                    key={item.label}
                    type="button"
                    role="menuitem"
                    tabIndex={-1}
                    disabled={item.disabled}
                    onClick={() => {
                      close();
                      item.onClick();
                    }}
                  >
                    {item.icon && <Icon name={item.icon} />}
                    {item.label}
                  </Action>
                ),
            )}
          </Items>
        </Popover>
      )}
    </>
  );
}
