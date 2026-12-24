import { type KeyboardEvent, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { Glyph } from "../../art/Pix";
import { focusRing } from "../../theme/mixins";

/**
 * 自己画的下拉框。原生 `<select>` 弹出来的列表是系统样式，改不成像素风，所以这里
 * 用一个按钮加一个浮层：浮层挂到 body 上，不会被滚动容器裁掉，下面放不下就往上翻。
 * 键盘：上下键移动，回车或空格确认，Esc 关闭，Home / End 跳到头尾。
 *
 * A custom dropdown: the native select popup cannot be styled, so this is a button plus
 * a floating list portalled to the body, flipping upward when there is no room below.
 */
const Trigger = styled.button`
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  width: 100%;
  height: 40px;
  padding: 0 10px;
  border: 2px solid ${({ theme }) => theme.color.fieldBorder};
  background: ${({ theme }) => theme.color.field};
  color: ${({ theme }) => theme.color.text};
  text-align: left;
  ${focusRing}

  &:hover:not(:disabled),
  &[aria-expanded="true"] {
    border-color: ${({ theme }) => theme.color.edge};
  }

  &[aria-invalid="true"] {
    border-color: ${({ theme }) => theme.color.red};
  }

  &:disabled {
    border-color: #55555c;
    color: ${({ theme }) => theme.color.textFaint};
    cursor: not-allowed;
  }
`;

const drop = keyframes`
  from {
    opacity: 0;
    transform: translateY(-6px);
  }
  to {
    opacity: 1;
    transform: none;
  }
`;

const List = styled.ul`
  position: fixed;
  z-index: 300;
  margin: 0;
  padding: 2px;
  overflow: auto;
  border: 2px solid ${({ theme }) => theme.color.edge};
  background: ${({ theme }) => theme.color.wellSolid};
  box-shadow: 4px 4px 0 0 rgba(0, 0, 0, 0.5);
  list-style: none;
  animation: ${drop} ${({ theme }) => theme.motion.press}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const Option = styled.li<{ $active: boolean }>`
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  height: 36px;
  padding: 0 10px;
  background: ${({ theme, $active }) => ($active ? theme.color.bamboo.face : "transparent")};
  color: ${({ theme, $active }) => $active ? theme.color.bamboo.text : theme.color.text};
  white-space: nowrap;
  cursor: pointer;
  small { margin-left: auto; font-size: ${({ theme }) => theme.font.tiny}; opacity: 0.8; }
`;

interface SelectProps<T extends string> {
  value: T;
  /** `note` 写在选项右边，选好以后不显示。 */
  options: readonly { value: T; label: string; note?: string }[];
  label: string;
  disabled?: boolean;
  invalid?: boolean;
  onChange: (value: T) => void;
}

export function Select<T extends string>({ value, options, label, disabled, invalid, onChange }: SelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [place, setPlace] = useState({ left: 0, top: 0, width: 0, maxHeight: 0 });
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const listId = useId();
  const selected = Math.max(
    0,
    options.findIndex((option) => option.value === value),
  );

  useLayoutEffect(() => {
    if (!open || !triggerRef.current) {
      return;
    }
    const rect = triggerRef.current.getBoundingClientRect();
    const wanted = options.length * 36 + 8;
    const below = window.innerHeight - rect.bottom - 8;
    const above = rect.top - 8;
    const flip = below < Math.min(wanted, 160) && above > below;
    const maxHeight = Math.min(wanted, flip ? above : below);
    setPlace({
      left: rect.left,
      top: flip ? rect.top - maxHeight + 2 : rect.bottom - 2,
      width: rect.width,
      maxHeight,
    });
  }, [open, options.length]);

  // 点别处、滚动或者窗口变了就关掉。
  useEffect(() => {
    if (!open) {
      return;
    }
    const close = (event: Event) => {
      const target = event.target as Node;
      // 日志自己往下滚不碍事，带着这个下拉一起滚的才关。 / Only scrolling that moves the trigger closes it.
      if (event.type === "scroll" && !target.contains(triggerRef.current)) return;
      if (!triggerRef.current?.contains(target) && !listRef.current?.contains(target)) {
        setOpen(false);
      }
    };
    const dismiss = () => setOpen(false);
    document.addEventListener("pointerdown", close, true);
    document.addEventListener("scroll", close, true);
    window.addEventListener("resize", dismiss);
    window.addEventListener("blur", dismiss);
    return () => {
      document.removeEventListener("pointerdown", close, true);
      document.removeEventListener("scroll", close, true);
      window.removeEventListener("resize", dismiss);
      window.removeEventListener("blur", dismiss);
    };
  }, [open]);

  const show = () => {
    setActive(selected);
    setOpen(true);
  };

  const choose = (index: number) => {
    onChange(options[index].value);
    setOpen(false);
    triggerRef.current?.focus();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (!open) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(event.key)) {
        event.preventDefault();
        show();
      }
      return;
    }
    if (event.key === "Escape" || event.key === "Tab") {
      setOpen(false);
      return;
    }
    event.preventDefault();
    if (event.key === "ArrowDown") {
      setActive((index) => Math.min(options.length - 1, index + 1));
    } else if (event.key === "ArrowUp") {
      setActive((index) => Math.max(0, index - 1));
    } else if (event.key === "Home") {
      setActive(0);
    } else if (event.key === "End") {
      setActive(options.length - 1);
    } else if (event.key === "Enter" || event.key === " ") {
      choose(active);
    }
  };

  return (
    <>
      <Trigger
        ref={triggerRef}
        type="button"
        role="combobox"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        aria-invalid={invalid}
        disabled={disabled}
        onClick={() => (open ? setOpen(false) : show())}
        onKeyDown={onKeyDown}
      >
        {options[selected]?.label ?? value}
        <Glyph name="chevronDown" />
      </Trigger>
      {open &&
        createPortal(
          <List
            ref={listRef}
            id={listId}
            role="listbox"
            aria-label={label}
            style={{ left: place.left, top: place.top, width: place.width, maxHeight: place.maxHeight }}
          >
            {options.map((option, index) => (
              <Option
                key={option.value}
                role="option"
                aria-selected={index === selected}
                $active={index === active}
                onPointerEnter={() => setActive(index)}
                onClick={() => choose(index)}
              >
                {option.label}
                {option.note && <small>{option.note}</small>}
                {index === selected && <Glyph name="check" />}
              </Option>
            ))}
          </List>,
          document.body,
        )}
    </>
  );
}
