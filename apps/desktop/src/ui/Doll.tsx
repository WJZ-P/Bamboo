import { type CSSProperties, useEffect, useMemo, useRef } from "react";
import styled, { keyframes } from "styled-components";

import { avatarOf, hairOf } from "../art/avatar";
import { t } from "../i18n";
import { lively, pressed } from "./effects";

/** 衣服和裤子的颜色，也按 UUID 挑。 */
const COATS = ["#2f7a9a", "#8f3a2c", "#3f7a2a", "#6a4a9a", "#a8762c", "#3a4a8a"];
const TROUSERS = ["#2c3350", "#3b3f4a"];

const sway = keyframes`
  from { rotate: z 3deg; }
  to { rotate: z -4deg; }
`;

const Stage = styled.button`
  display: grid;
  place-items: center;
  width: calc(var(--u) * 22);
  height: calc(var(--u) * 30);
  overflow: hidden;
  background: #000000;
  box-shadow: inset 2px 2px 0 #373737, inset -2px -2px 0 #ffffff;
  perspective: 620px;

  & div {
    transform-style: preserve-3d;
  }

  & > div {
    position: relative;
    width: calc(var(--u) * 16);
    height: calc(var(--u) * 32);
    scale: 0.82;
    transform: rotateX(-6deg) rotateY(-14deg);
    transition: transform 100ms linear;
  }

  & > div > div:first-child {
    transform-origin: 50% 100%;
    transition: transform 100ms linear;
  }

  & i {
    position: absolute;
    top: 50%;
    left: 50%;
    background-size: 100% 100%;
    backface-visibility: hidden;
    image-rendering: pixelated;
  }

  &:hover [data-arm] {
    animation: ${sway} 700ms ease-in-out infinite alternate;
  }

  &:hover [data-arm="left"] {
    animation-direction: alternate-reverse;
  }
`;

type Size3 = readonly [wide: number, high: number, deep: number];

/** 一块长方体，`u` 是皮肤上一格多大。 */
function Box({ size: [w, h, d], at: [x, y], u, front, side, top, arm }: {
  size: Size3;
  at: readonly [number, number];
  u: number;
  front: CSSProperties;
  side: CSSProperties;
  top: CSSProperties;
  arm?: "left" | "right";
}) {
  const face = (wide: number, high: number, turn: string, out: number, style: CSSProperties, shade = 0) => (
    <i
      style={{
        width: wide * u,
        height: high * u,
        margin: `${(-high * u) / 2}px 0 0 ${(-wide * u) / 2}px`,
        transform: `${turn} translateZ(${(out * u) / 2}px)`,
        filter: shade ? `brightness(${1 - shade})` : undefined,
        ...style,
      }}
    />
  );
  return (
    <div
      data-arm={arm}
      style={{ position: "absolute", left: x * u, top: y * u, width: w * u, height: h * u, transformOrigin: arm && "50% 8%" }}
    >
      {face(w, h, "", d, front)}
      {face(d, h, "rotateY(90deg)", w, side, 0.18)}
      {face(d, h, "rotateY(-90deg)", w, side, 0.3)}
      {face(w, d, "rotateX(90deg)", h, top)}
      {face(w, d, "rotateX(-90deg)", h, side, 0.45)}
    </div>
  );
}

export interface DollProps {
  /** 玩家的 UUID，脸、衣服都从它来。 */
  id: string;
  name: string;
  /** 皮肤上一格多大，缺省 6：132×180。手机上用 5。 */
  scale?: number;
  className?: string;
}

/** 会看着鼠标的 3D 小人，和背包界面里一样。点一下他会疼。 */
export function Doll({ id, name, scale: u = 6, className }: DollProps) {
  const stage = useRef<HTMLButtonElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const skin = useMemo(() => {
    const seed = Number.parseInt(id.slice(0, 4), 16) || 0;
    return { face: avatarOf(id), ...hairOf(id), coat: COATS[seed % COATS.length], legs: TROUSERS[seed % 2] };
  }, [id]);

  useEffect(() => {
    let frame = 0;
    let to = { x: 0, y: 0 };
    const turn = () => {
      frame = 0;
      const box = stage.current?.getBoundingClientRect();
      const head = body.current?.firstElementChild as HTMLElement | null;
      if (!box || !body.current || !head) return;
      const x = Math.atan((to.x - box.left - box.width / 2) / 160);
      const y = Math.atan((to.y - box.top - box.height * 0.3) / 220);
      body.current.style.transform = `rotateX(${-6 - y * 12}deg) rotateY(${x * 26}deg)`;
      head.style.transform = `rotateX(${-y * 24}deg) rotateY(${x * 26}deg)`;
    };
    // 一帧最多转一次；没人动鼠标就不动。 / At most once a frame, and only while the mouse moves.
    const look = (event: PointerEvent) => {
      if (event.pointerType !== "mouse" || !lively()) return;
      to = { x: event.clientX, y: event.clientY };
      frame ||= requestAnimationFrame(turn);
    };
    window.addEventListener("pointermove", look, { passive: true });
    return () => {
      window.removeEventListener("pointermove", look);
      cancelAnimationFrame(frame);
    };
  }, []);

  const plain = (background: string) => ({ background });
  const cloth = {
    background:
      "linear-gradient(90deg, rgb(0 0 0 / .22) 0 12%, transparent 12% 88%, rgb(0 0 0 / .22) 88%), " +
      `linear-gradient(${skin.coat} 84%, #2a2320 84% 92%, ${skin.legs} 92%)`,
  };
  const sleeve = { background: `linear-gradient(${skin.coat} 0 34%, rgb(0 0 0 / .3) 34% 38%, ${skin.skin} 38%)` };
  const leg = { background: `linear-gradient(${skin.legs} 0 78%, #2a2a2e 78%)` };
  return (
    <Stage
      ref={stage}
      type="button"
      className={className}
      style={{ "--u": `${u}px` } as CSSProperties}
      aria-label={t(`${name} 的样子，点一下他会疼`, `${name}. Press and it hurts`)}
      onClick={(event) => {
        pressed(event, "redstone", { count: 5, force: 0.8, pitch: 0.5, from: event.currentTarget });
        if (lively()) {
          body.current?.animate(
            [
              { filter: "sepia(1) saturate(9) hue-rotate(-45deg)", translate: "0 -6px" },
              { filter: "sepia(1) saturate(9) hue-rotate(-45deg)", translate: "0 0", offset: 0.7 },
              { filter: "none", translate: "0 0" },
            ],
            { duration: 320 },
          );
        }
      }}
    >
      <div ref={body}>
        <div style={{ position: "absolute", left: 0, top: 0, width: 16 * u, height: 8 * u }}>
          <Box
            u={u} size={[8, 8, 8]} at={[4, 0]} front={{ backgroundImage: `url(${skin.face})` }}
            side={{ background: `linear-gradient(${skin.hair} 0 45%, ${skin.skin} 45%)` }} top={plain(skin.hair)}
          />
        </div>
        <Box u={u} size={[8, 12, 4]} at={[4, 8]} front={cloth} side={plain(skin.coat)} top={plain(skin.coat)} />
        <Box u={u} size={[4, 12, 4]} at={[0, 8]} front={sleeve} side={sleeve} top={plain(skin.coat)} arm="right" />
        <Box u={u} size={[4, 12, 4]} at={[12, 8]} front={sleeve} side={sleeve} top={plain(skin.coat)} arm="left" />
        <Box u={u} size={[4, 12, 4]} at={[4, 20]} front={leg} side={leg} top={plain(skin.legs)} />
        <Box u={u} size={[4, 12, 4]} at={[8, 20]} front={leg} side={leg} top={plain(skin.legs)} />
      </div>
    </Stage>
  );
}
