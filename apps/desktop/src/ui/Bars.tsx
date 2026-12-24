import { type CSSProperties, type ReactNode, useEffect, useId, useRef } from "react";
import styled, { keyframes } from "styled-components";

import { BONE, HEART, HEART_EMPTY, HEART_HALF, MEAT } from "../art/things";
import { pictureOf } from "../art/Pix";
import { formatNumber, t } from "../i18n";
import { Button } from "./Button";
import { lively } from "./effects";
import { tip, type TipBody } from "./Tip";

// ---------------------------------------------------------------- 血和饥饿

/** 几张 9 格宽的图排成一排，挨着的共用一列描边。 */
function strip(cells: readonly (readonly string[])[]) {
  return cells[0].map((_, y) =>
    cells.reduce((line, cell) => {
      const next = cell[y];
      const edge = line.at(-1);
      return line ? line.slice(0, -1) + (edge === "." ? next[0] : edge) + next.slice(1) : next;
    }, ""),
  );
}

const hurt = keyframes`
  50% { transform: translateY(-2px); }
`;

/* 地方不够就整排一起缩，不裁：少一颗心会让人看错血量。 / Shrinks rather than clips: a cut heart lies. */
const Strip = styled.span`
  display: flex;
  flex: 0 1 162px;
  width: 162px;
  min-width: 0;
  max-width: 100%;

  & > img {
    flex: 1 1 0;
    width: 100%;
    min-width: 0;
    height: auto;
  }

  &[data-low] > img {
    margin-right: -2px;
    animation: ${hurt} 280ms steps(2) infinite;
  }

  &[data-low] > img:last-child {
    margin-right: 0;
  }

  &[data-low] > img:nth-child(3n) {
    animation-delay: -100ms;
  }

  &[data-low] > img:nth-child(3n + 1) {
    animation-delay: -180ms;
  }
`;

export interface HeartsProps {
  /** 0 到 `max`。 */
  value: number;
  /** 十颗心一共多少，缺省 20：一颗心两点。 */
  max?: number;
  /** 读屏念的整句，缺省「血量 17，满 20」。 */
  label?: string;
  /** 心在抖。缺省剩四点以下才抖，和游戏里一样；顶上的 TPS 自己定。 */
  low?: boolean;
  hint?: TipBody;
  className?: string;
}

const heart = (half: number) => (half >= 2 ? HEART : half === 1 ? HEART_HALF : HEART_EMPTY);
const picture = (key: string, cells: () => readonly (readonly string[])[]) => pictureOf(key, () => strip(cells()));

/** 十颗心：血量，或者 TPS（一颗 2 TPS）。平时整排是一张图。 / Ten hearts, one picture unless trembling. */
export function Hearts({ value, max = 20, label, low, hint, className }: HeartsProps) {
  const own = useRef<HTMLSpanElement>(null);
  const halves = Math.max(value > 0 ? 1 : 0, Math.min(20, Math.round((value / max) * 20)));
  const before = useRef(halves);
  useEffect(() => {
    // 掉血时闪一下。 / A flash when it drops.
    if (halves < before.current && lively()) {
      own.current?.animate([{ filter: "brightness(3)" }, { filter: "none" }], { duration: 300, easing: "steps(3)" });
    }
    before.current = halves;
  }, [halves]);
  const weak = low ?? (halves > 0 && halves <= 4);
  const each = (index: number) => Math.min(2, Math.max(0, halves - index * 2));
  const cells = Array.from({ length: 10 }, (_, index) => index);
  return (
    <Strip
      {...tip(hint, { tap: true })}
      ref={own}
      role="img"
      aria-label={label ?? t(`血量 ${formatNumber(Math.ceil(value))}，满 ${max}`, `Health ${formatNumber(Math.ceil(value))} of ${max}`)}
      data-low={weak ? "" : undefined}
      className={className}
    >
      {weak ? (
        cells.map((index) => (
          <img key={index} src={pictureOf(`heart-${each(index)}`, () => heart(each(index)))} width={18} height={18} alt="" draggable={false} />
        ))
      ) : (
        <img src={picture(`hearts-${halves}`, () => cells.map((index) => heart(each(index))))} width={162} height={18} alt="" draggable={false} />
      )}
    </Strip>
  );
}

export interface FoodProps {
  /** 0 到 `max`。从右往左满。 */
  value: number;
  max?: number;
  label?: string;
  hint?: TipBody;
  className?: string;
}

/** 十只肉腿：饥饿值，或者还剩多少内存。 */
export function Food({ value, max = 20, label, hint, className }: FoodProps) {
  const full = Math.max(value > 0 ? 1 : 0, Math.min(10, Math.round((value / max) * 10)));
  return (
    <Strip
      {...tip(hint, { tap: true })}
      role="img"
      aria-label={label ?? t(`饥饿值 ${formatNumber(value)}，满 ${max}`, `Hunger ${formatNumber(value)} of ${max}`)}
      className={className}
    >
      <img
        src={picture(`food-${full}`, () => Array.from({ length: 10 }, (_, index) => (index >= 10 - full ? MEAT : BONE)))}
        width={162}
        height={18}
        alt=""
        draggable={false}
      />
    </Strip>
  );
}

// ---------------------------------------------------------------- 经验条和 Boss 条

const throb = keyframes`
  50% { filter: brightness(1.4); }
`;

/* 填的那条整个往右挪，格子线盖在上面不动。 / The fill slides; the notches stay put above it. */
const Rail = styled.span`
  position: relative;
  display: block;
  flex: 1;
  min-width: 48px;
  height: 14px;
  overflow: hidden;
  border: 2px solid #000000;
  background: #26331a;

  & > i {
    position: absolute;
    inset: 0;
    background: linear-gradient(#c8ff8f 0 2px, #80ff20 2px 6px, #4f9a10 6px);
    transform: translateX(calc(var(--part) * 100% - 100%));
    transition: transform 320ms steps(12);
    forced-color-adjust: none;
  }

  &::after {
    content: "";
    position: absolute;
    inset: 0;
    background: repeating-linear-gradient(90deg, transparent 0 22px, rgb(0 0 0 / 0.55) 22px 24px);
  }

  &[data-tone="bad"] {
    background: #3a1210;
    & > i {
      background: linear-gradient(#ffb0a0 0 2px, #ff4a3a 2px 6px, #8f1511 6px);
      animation: ${throb} 400ms steps(2) infinite;
    }
  }

  &[data-tone="boss"] {
    background: #3a1038;
    & > i {
      background: linear-gradient(#ffb0ff 0 2px, #ec4bec 2px 6px, #8a1f8a 6px);
    }
  }

  &[data-tone="gold"] {
    background: #3a2c08;
    & > i {
      background: linear-gradient(#fff3a0 0 2px, #ffd83d 2px 6px, #a8761c 6px);
    }
  }

  /* 不知道做到几成：一截来回走。 */
  &[data-unknown] > i {
    right: 70%;
    transform: none;
    animation: ${keyframes`
      from { transform: translateX(0); }
      to { transform: translateX(233%); }
    `} 900ms steps(18) infinite alternate;
  }
`;

export interface XpBarProps {
  /** 0 到 1。超过 1 就是满的。 */
  value: number;
  /** 一句话说清，读屏念它。旁边已经写了就给空的。 */
  label: string;
  /** `bad` 是超了，红的，会闪；`gold` 是快到了。 */
  tone?: "xp" | "gold" | "bad";
  hint?: TipBody;
  className?: string;
  style?: CSSProperties;
}

/** 经验条：在线几成、一个岛一刻用了几成。 */
export function XpBar({ value, label, tone = "xp", hint, className, style }: XpBarProps) {
  return (
    <Rail
      {...tip(hint, { tap: true })}
      role={label ? "img" : undefined}
      aria-label={label || undefined}
      aria-hidden={label ? undefined : true}
      data-tone={tone}
      className={className}
      style={{ "--part": Math.min(1, Math.max(0, value)), ...style } as CSSProperties}
    >
      <i />
    </Rail>
  );
}

const Boss = styled.div`
  display: grid;
  gap: 4px;
  min-width: 0;
  text-align: center;

  & > div {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 4px 12px;
  }

  & > p {
    color: var(--dim);
  }

  &[data-bad] > p {
    color: var(--bad);
  }
`;

export interface BossBarProps {
  /** 正在做什么：「正在备份」。 */
  title: ReactNode;
  /** 0 到 1；`null` 是不知道做到几成。 */
  value: number | null;
  /** 底下一行灰字：「在压缩，还要大概 5 秒」。没做成时是红的。 */
  note?: ReactNode;
  /** 没做成。 */
  invalid?: boolean;
  /** 能取消就给。 */
  onCancel?: () => void;
  className?: string;
}

/** 后台的事做到哪了：Boss 血条。 / Progress of a background job. */
export function BossBar({ title, value, note, invalid, onCancel, className }: BossBarProps) {
  const id = useId();
  const part = value === null ? undefined : Math.round(Math.min(1, Math.max(0, value)) * 100);
  return (
    <Boss data-bad={invalid ? "" : undefined} className={className}>
      <div>
        <span id={id}>{title}</span>
        {part !== undefined && <span>{part}%</span>}
        {onCancel && (
          <Button size="small" onClick={onCancel}>
            {t("取消", "Cancel")}
          </Button>
        )}
      </div>
      <Rail
        role="progressbar"
        aria-labelledby={id}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={part}
        data-tone={invalid ? "bad" : "boss"}
        data-unknown={part === undefined ? "" : undefined}
        style={{ "--part": (part ?? 0) / 100 } as CSSProperties}
      >
        <i />
      </Rail>
      {note && <p>{note}</p>}
    </Boss>
  );
}

// ---------------------------------------------------------------- 延迟

const Signal = styled.span`
  display: inline-flex;
  flex: none;
  align-items: flex-end;
  gap: 2px;
  height: 18px;

  & > i {
    width: 4px;
    background: #4a4a4a;
    box-shadow: 0 2px 0 rgb(0 0 0 / 0.75);
    forced-color-adjust: none;
  }
`;

/** 名单里那五格信号，分档和游戏里一样。 */
export function Ping({ ms, className }: { ms: number; className?: string }) {
  const bars = ms < 0 ? 0 : ms < 150 ? 5 : ms < 300 ? 4 : ms < 600 ? 3 : ms < 1000 ? 2 : 1;
  const color = bars >= 4 ? "#5dff3c" : bars === 3 ? "#ffd83d" : "#ff5a4a";
  return (
    <Signal
      {...tip({ title: t(`${formatNumber(ms)} 毫秒`, `${formatNumber(ms)} ms`), lore: bars >= 4 ? t("网络很好", "Good connection") : t("他那边网络慢", "Their connection is slow") })}
      role="img"
      aria-label={t(`延迟 ${formatNumber(ms)} 毫秒`, `${formatNumber(ms)} ms ping`)}
      className={className}
    >
      {[1, 2, 3, 4, 5].map((bar) => (
        <i key={bar} style={{ height: 2 + bar * 2 + (bar > 2 ? 2 : 0), background: bar <= bars ? color : undefined }} />
      ))}
    </Signal>
  );
}

// ---------------------------------------------------------------- 会变的数

const Figure = styled.span`
  display: inline-block;
  color: var(--green);

  &[data-outline] {
    font-size: var(--big);
    line-height: 24px;
    text-shadow: 2px 0 #000000, -2px 0 #000000, 0 2px #000000, 0 -2px #000000;
  }
`;

export interface CountProps {
  value: number;
  /** 怎么写，缺省 1,849 这样分组。 */
  format?: (value: number) => string;
  /** 经验条上那种大号带黑边的。 */
  outline?: boolean;
  className?: string;
}

/** 经验绿的数字。变大时跳一下，和升级一样。 */
export function Count({ value, format = formatNumber, outline, className }: CountProps) {
  const own = useRef<HTMLSpanElement>(null);
  const before = useRef(value);
  useEffect(() => {
    if (value > before.current && lively()) {
      own.current?.animate([{ transform: "scale(1.6)", filter: "brightness(2)" }, { transform: "none", filter: "none" }], {
        duration: 320,
        easing: "cubic-bezier(0.3, 1.7, 0.5, 1)",
      });
    }
    before.current = value;
  }, [value]);
  return (
    <Figure ref={own} data-outline={outline ? "" : undefined} className={className}>
      {format(value)}
    </Figure>
  );
}

