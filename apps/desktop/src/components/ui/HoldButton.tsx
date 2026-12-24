import { type ComponentProps, type ReactNode, useEffect, useRef, useState } from "react";
import styled from "styled-components";

import { Button } from "./Button";

const HOLD_MS = 900;
const HINT_MS = 1800;
/** 读屏替人点的没有「按住」，隔这么久以内点两次才算。 */
const AGAIN_MS = 5000;

const Root = styled(Button)`
  touch-action: none;
  -webkit-touch-callout: none;
`;

/** 按着的时候从左往右盖过去的一层，只动 `transform`。这是「按了多久」，减少动效时也要有。 */
const Fill = styled.span<{ $on: boolean }>`
  position: absolute;
  inset: 0;
  overflow: hidden;
  pointer-events: none;

  &::before {
    content: "";
    position: absolute;
    inset: 0;
    background: rgba(0, 0, 0, 0.42);
    transform: scaleX(${({ $on }) => ($on ? 1 : 0)});
    transform-origin: left;
    transition: transform ${({ $on }) => ($on ? HOLD_MS : 120)}ms linear;
  }
`;

const Label = styled.span`
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: inherit;
`;

type Props = Omit<ComponentProps<typeof Button>, "onClick" | "type"> & {
  children: ReactNode;
  /** 按着时写什么，缺省「按住别放…」。 */
  holding?: ReactNode;
  onDone: () => void;
};

/**
 * 按住才算的按钮，给点错了收不回来的事用。松手就取消，点一下会说要按住。键盘按住空格或回车一样；
 * 读屏软件点两次。
 *
 * A button that has to be held, for things that cannot be taken back. A short press says so.
 */
export function HoldButton({ children, holding = "按住别放…", onDone, disabled, ...rest }: Props) {
  const [state, setState] = useState<"idle" | "holding" | "short">("idle");
  const timer = useRef(0);
  const armed = useRef(0);
  const latest = useRef(onDone);
  latest.current = onDone;

  useEffect(() => () => window.clearTimeout(timer.current), []);
  useEffect(() => {
    if (state !== "short") return;
    const back = window.setTimeout(() => setState("idle"), HINT_MS);
    return () => window.clearTimeout(back);
  }, [state]);
  useEffect(() => {
    if (!disabled) return;
    window.clearTimeout(timer.current);
    timer.current = 0;
    setState("idle");
  }, [disabled]);

  const start = () => {
    if (disabled || timer.current) return;
    setState("holding");
    timer.current = window.setTimeout(() => {
      timer.current = 0;
      setState("idle");
      latest.current();
    }, HOLD_MS);
  };
  const letGo = () => {
    if (!timer.current) return;
    window.clearTimeout(timer.current);
    timer.current = 0;
    setState("short");
  };

  return (
    <Root
      {...rest}
      type="button"
      disabled={disabled}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        start();
      }}
      onPointerUp={letGo}
      onPointerCancel={letGo}
      onBlur={letGo}
      onContextMenu={(event) => event.preventDefault()}
      onKeyDown={(event) => {
        if (event.key !== " " && event.key !== "Enter") return;
        event.preventDefault();
        if (!event.repeat) start();
      }}
      onKeyUp={(event) => {
        if (event.key === " " || event.key === "Enter") letGo();
      }}
      onClick={(event) => {
        // 鼠标、手指、键盘走上面；`detail` 是 0 的是读屏软件替人点的。 / Assistive technology clicks.
        if (event.detail !== 0) return;
        if (performance.now() - armed.current < AGAIN_MS) {
          armed.current = 0;
          onDone();
        } else {
          armed.current = performance.now();
          setState("short");
        }
      }}
    >
      <Fill $on={state === "holding"} aria-hidden />
      <Label key={state} aria-live="polite">
        {state === "holding" ? holding : state === "short" ? "要按住才算" : children}
      </Label>
    </Root>
  );
}
