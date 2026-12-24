import { type KeyboardEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";
import styled from "styled-components";

import { blockLook } from "./Button";
import { clickSound, pressed } from "./effects";
import { useField } from "./Field";
import { Icon, type IconName } from "./Icon";
import { MenuRow, Popover } from "./Popover";
import { cut } from "./styles";

const Trigger = styled.button`
  ${blockLook}
  justify-content: flex-start;
  width: 100%;
  min-width: 0;
  text-align: start;

  & > span {
    ${cut}
    flex: 1;
  }

  & > svg:last-child {
    transition: transform 160ms steps(4);
  }

  &[aria-expanded="true"] > svg:last-child {
    transform: rotate(180deg);
  }

  &[aria-invalid="true"] {
    border-color: #ff5a4a;
  }
`;

export interface PickOption<T extends string> {
  value: T;
  label: string;
  icon?: IconName;
  /** 底下一行灰字说明。 */
  note?: ReactNode;
  disabled?: boolean;
}

export interface PickProps<T extends string> {
  value: T;
  options: readonly PickOption<T>[];
  onChange: (value: T) => void;
  /** 选的是什么。放在 `Field` 里时用它的名字，不用给。 */
  label?: string;
  disabled?: boolean;
  invalid?: boolean;
  className?: string;
}

/**
 * 选项多、一排放不下时用。上下键走，回车定，打字直接跳到那一项；手机上从底边升起来。
 *
 * For choices too many to sit in a row. Arrows move, Enter picks, typing jumps to a match.
 */
export function Pick<T extends string>({
  value,
  options,
  onChange,
  label,
  disabled,
  invalid,
  className,
}: PickProps<T>) {
  const list = useId();
  const field = useField({ invalid });
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const selected = options.findIndex((option) => option.value === value);
  const [active, setActive] = useState(0);
  const typed = useRef({ text: "", at: 0 });

  useEffect(() => {
    if (open) document.getElementById(`${list}-${active}`)?.scrollIntoView({ block: "nearest" });
  }, [open, active, list]);

  const show = () => {
    setActive(Math.max(0, selected));
    setOpen(true);
  };
  const choose = (index: number) => {
    const option = options[index];
    if (!option || option.disabled) return;
    setOpen(false);
    if (option.value !== value) onChange(option.value);
  };
  /** 往一个方向找下一个能选的。 */
  const step = (from: number, way: 1 | -1) => {
    for (let i = from + way; i >= 0 && i < options.length; i += way) if (!options[i].disabled) return i;
    return from;
  };
  const jump = (key: string) => {
    const now = performance.now();
    typed.current = { text: (now - typed.current.at < 700 ? typed.current.text : "") + key.toLowerCase(), at: now };
    const found = options.findIndex(
      (option) => !option.disabled && option.label.toLowerCase().startsWith(typed.current.text),
    );
    if (found < 0) return;
    if (open) setActive(found);
    else choose(found);
  };
  const keys = (event: KeyboardEvent) => {
    if (event.key.length === 1 && event.key !== " " && !event.ctrlKey && !event.metaKey && !event.altKey) {
      return jump(event.key);
    }
    if (!open) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(event.key)) {
        event.preventDefault();
        show();
      }
      return;
    }
    if (event.key === "Tab") return setOpen(false);
    const next = {
      ArrowDown: step(active, 1),
      ArrowUp: step(active, -1),
      Home: step(-1, 1),
      End: step(options.length, -1),
    }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      setActive(next);
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      choose(active);
    }
  };

  return (
    <>
      <Trigger
        {...field}
        ref={button}
        type="button"
        role="combobox"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? list : undefined}
        aria-activedescendant={open ? `${list}-${active}` : undefined}
        disabled={disabled}
        className={className}
        onClick={(event) => {
          pressed(event, "stone");
          if (open) setOpen(false);
          else show();
        }}
        onKeyDown={keys}
      >
        {options[selected]?.icon && <Icon name={options[selected].icon} />}
        <span>{options[selected]?.label ?? value}</span>
        <Icon name="chevronDown" />
      </Trigger>
      {open && (
        <Popover
          anchor={button.current}
          label={label ?? ""}
          role="none"
          look="menu"
          align="start"
          width="anchor"
          keepFocus
          onClose={() => setOpen(false)}
        >
          <div id={list} role="listbox" aria-label={label}>
            {options.map((option, index) => (
              <MenuRow
                key={option.value}
                id={`${list}-${index}`}
                role="option"
                aria-selected={index === selected}
                aria-disabled={option.disabled || undefined}
                data-active={index === active ? "" : undefined}
                onPointerMove={() => index !== active && !option.disabled && setActive(index)}
                onClick={() => {
                  clickSound(1.2);
                  choose(index);
                }}
              >
                {option.icon && <Icon name={option.icon} />}
                <span>
                  {option.label}
                  {option.note && <small>{option.note}</small>}
                </span>
                {index === selected && <Icon name="check" />}
              </MenuRow>
            ))}
          </div>
        </Popover>
      )}
    </>
  );
}
