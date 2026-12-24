import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import styled from "styled-components";

import { t } from "../i18n";
import { Button, type ButtonProps } from "./Button";
import { burst, clickSound, lively } from "./effects";
import { shake, unseen } from "./styles";

const Breaking = styled(Button)`
  touch-action: none;
  -webkit-touch-callout: none;

  &[data-breaking] {
    animation: ${shake} 90ms steps(2) infinite;
  }

  & > canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
  }
`;

/* 换了字按钮也不变宽：原来的字还占着位置，只是看不见。 / The label keeps its room, so the button never resizes. */
const Words = styled.span`
  display: grid;
  place-items: center;

  & > span {
    grid-area: 1 / 1;
  }

  & > [data-away] {
    visibility: hidden;
  }
`;

const Told = styled.span`
  ${unseen}
`;

export interface HoldButtonProps extends Omit<ButtonProps, "onClick" | "children" | "type" | "pressed"> {
  /** 写上「按住」两个字：「按住停止服务器」。 / Say it has to be held. */
  children: ReactNode;
  /** 裂满了才叫。给 `Promise` 时按钮等它做完，没做成会变红。 */
  onDone: () => unknown;
  /** 按多久，缺省 1300 毫秒。 */
  holdMs?: number;
}

/** 裂纹：从手指底下长出去的十一条，每一格记着什么时候出现。 */
function cracks(x: number, y: number, wide: number, high: number) {
  const cells: [x: number, y: number, at: number][] = [];
  for (let branch = 0; branch < 11; branch += 1) {
    let turn = (branch / 11) * Math.PI * 2 + Math.random();
    let left = x;
    let top = y;
    const late = Math.random() * 0.45;
    for (let i = 0; i < 90; i += 1) {
      turn += (Math.random() - 0.5) * 0.9;
      left += Math.cos(turn) * 1.5;
      top += Math.sin(turn) * 0.8;
      if (left < 0 || top < 0 || left >= wide || top >= high) break;
      cells.push([Math.floor(left), Math.floor(top), late + i / 130]);
    }
  }
  return cells;
}

/**
 * 收不回来的事不弹确认框：按住不放，裂纹从手指底下长开，裂满了才算；松手就复原。
 *
 * 键盘按住回车或空格一样用。读屏软件按不住，它点一下会先说「再按一次才算」，4 秒内再点一下就做。
 *
 * Hold to break. Enter and Space can be held too; screen readers cannot hold, so their activation asks
 * for a second one within four seconds.
 */
export function HoldButton({
  children,
  onDone,
  holdMs = 1300,
  tone = "redstone",
  size = "normal",
  busy = false,
  invalid,
  disabled,
  ...rest
}: HoldButtonProps) {
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const run = useRef(0);
  const armed = useRef(0);
  const [state, setState] = useState<"idle" | "holding" | "short" | "again">("idle");
  const [working, setWorking] = useState(false);
  const [failed, setFailed] = useState(false);
  const off = disabled || working || busy !== false;

  const stop = () => {
    cancelAnimationFrame(run.current);
    run.current = 0;
    const surface = canvas.current;
    surface?.getContext("2d")?.clearRect(0, 0, surface.width, surface.height);
  };
  const letGo = () => {
    if (!run.current) return;
    stop();
    setState("short");
  };

  useEffect(() => {
    // 换到别的标签页就不算按着了。 / Leaving the tab lets go.
    const leave = () => document.hidden && letGo();
    document.addEventListener("visibilitychange", leave);
    return () => {
      document.removeEventListener("visibilitychange", leave);
      cancelAnimationFrame(run.current);
    };
  }, []);
  useEffect(() => {
    if (state !== "short" && state !== "again") return;
    const timer = window.setTimeout(() => setState("idle"), state === "again" ? 4000 : 1600);
    return () => window.clearTimeout(timer);
  }, [state]);

  const finish = async () => {
    stop();
    setState("idle");
    const box = button.current?.getBoundingClientRect();
    if (box) {
      for (let i = 0; i < 5; i += 1) {
        burst(box.left + (box.width * (i + 0.5)) / 5, box.top + box.height / 2, "redstone", 14, 1.5);
      }
    }
    clickSound(0.3);
    setFailed(false);
    try {
      const result = onDone();
      if (result instanceof Promise) {
        setWorking(true);
        await result;
      }
    } catch {
      // 为什么没做成由调用方说；这里只变红。 / The caller explains; the button only turns red.
      setFailed(true);
    } finally {
      setWorking(false);
    }
  };

  const start = (left: number, top: number) => {
    const element = button.current;
    const surface = canvas.current;
    const pen = surface?.getContext("2d");
    if (!element || !surface || !pen || run.current || off) return;
    surface.width = Math.floor(element.clientWidth / 2);
    surface.height = Math.floor(element.clientHeight / 2);
    const cells = cracks(left / 2, top / 2, surface.width, surface.height);
    const from = performance.now();
    let stage = 0;
    setState("holding");
    const frame = (now: number) => {
      const part = (now - from) / holdMs;
      if (part >= 1) return void finish();
      if (Math.floor(part * 10) > stage) {
        stage = Math.floor(part * 10);
        clickSound(0.4 + stage * 0.03);
        const box = element.getBoundingClientRect();
        burst(box.left + left, box.top + top, "redstone", 3, 0.7);
        pen.clearRect(0, 0, surface.width, surface.height);
        for (const [x, y, at] of cells) {
          if (at >= part * 1.15) continue;
          pen.fillStyle = "rgba(0, 0, 0, 0.82)";
          pen.fillRect(x, y, 1, 1);
          pen.fillStyle = "rgba(255, 255, 255, 0.3)";
          pen.fillRect(x, y + 1, 1, 1);
        }
      }
      run.current = requestAnimationFrame(frame);
    };
    run.current = requestAnimationFrame(frame);
  };

  return (
    <Breaking
      {...rest}
      ref={button}
      tone={tone}
      size={size}
      busy={working || busy}
      disabled={disabled}
      invalid={invalid || failed}
      aria-describedby={`${id}-how`}
      data-breaking={state === "holding" && lively() ? "" : undefined}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        const box = event.currentTarget.getBoundingClientRect();
        event.currentTarget.setPointerCapture(event.pointerId);
        start(event.clientX - box.left, event.clientY - box.top);
      }}
      onPointerUp={letGo}
      onPointerCancel={letGo}
      onBlur={letGo}
      onContextMenu={(event) => event.preventDefault()}
      onKeyDown={(event) => {
        if (event.key !== " " && event.key !== "Enter") return;
        event.preventDefault();
        if (!event.repeat) start(event.currentTarget.clientWidth / 2, event.currentTarget.clientHeight / 2);
      }}
      onKeyUp={(event) => {
        if (event.key !== " " && event.key !== "Enter") return;
        event.preventDefault();
        letGo();
      }}
      onClick={(event) => {
        // 鼠标和手指点的走上面；`detail` 是 0 又没按键的，是读屏软件替人点的。
        if (event.detail !== 0 || run.current) return;
        if (performance.now() - armed.current < 4000) {
          armed.current = 0;
          void finish();
        } else {
          armed.current = performance.now();
          setState("again");
        }
      }}
    >
      <Words>
        <span data-away={state === "idle" ? undefined : ""}>{children}</span>
        {state !== "idle" && (
          <span>
            {state === "holding" ? t("别松手", "Hold on")
              : state === "short" ? t("按住才算", "Hold it")
              : t("再按一次", "Once more")}
          </span>
        )}
      </Words>
      <canvas ref={canvas} aria-hidden />
      <Told id={`${id}-how`}>{t("按住一秒多才算，松手就取消", "Hold for over a second. Letting go cancels.")}</Told>
    </Breaking>
  );
}
