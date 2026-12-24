import { useSyncExternalStore } from "react";

/**
 * 手感集中在这里：挖方块那样的碎屑、松手弹一下、可以开的「咔」一声。
 *
 * 碎屑同时最多 `MOST` 粒，页面看不见时一粒都不留；系统设了减少动态效果就全都不出来。声音缺省关，用
 * WebAudio 现合成，不带声音文件。
 *
 * What pressing feels like: chips flying off a block, a spring back, an optional click. Chips are
 * capped, vanish while the page is hidden and never appear under reduced motion. The click is
 * synthesised and off by default.
 */
export const DUST = {
  stone: ["#8d8d8d", "#6f6f6f", "#b4b4b4", "#565656"],
  bamboo: ["#58ad36", "#3f8f27", "#84d455", "#2a6b1a"],
  redstone: ["#b3271d", "#ff6a55", "#8f1a12", "#d8382c"],
  plank: ["#a37f47", "#8a6a3a", "#c49a5a", "#5c4322"],
  gold: ["#ffd83d", "#fff3a0", "#c8901c"],
  xp: ["#80ff20", "#c8ff8f", "#ffff55"],
} as const;
export type Dust = keyof typeof DUST;

const MOST = 90;
const still = matchMedia("(prefers-reduced-motion: reduce)");
/** 现在能不能动：系统和设置里都没要求减少动态，页面也看得见。 */
export const lively = () => motion && !still.matches && !document.hidden;

const MOTION_KEY = "bamboo.motion";
let motion = true;
try {
  motion = localStorage.getItem(MOTION_KEY) !== "off";
} catch {
  // 读不到就照系统的。 / Without storage the system decides.
}
/** 样式那一半在 `base.css`，看 `<html data-still>`。 */
const applyMotion = () => document.documentElement.toggleAttribute("data-still", !motion);
applyMotion();

export function setMotion(on: boolean) {
  motion = on;
  try {
    localStorage.setItem(MOTION_KEY, on ? "on" : "off");
  } catch {
    // 存不了就只管这一次。
  }
  applyMotion();
  watchers.forEach((watcher) => watcher());
}

const bits = new Set<HTMLElement>();

/** 从屏幕上一点崩出几粒碎屑。 */
export function burst(x: number, y: number, dust: Dust, count = 12, force = 1) {
  if (!lively()) return;
  const colors = DUST[dust];
  for (let i = 0; i < count && bits.size < MOST; i += 1) {
    const bit = document.createElement("i");
    const size = 4 + 2 * Math.floor(Math.random() * 3);
    bit.setAttribute("aria-hidden", "true");
    bit.style.cssText =
      `position:fixed;z-index:99;pointer-events:none;left:${Math.round(x - size / 2)}px;top:${Math.round(y - size / 2)}px;` +
      `width:${size}px;height:${size}px;background:${colors[i % colors.length]};box-shadow:inset -2px -2px 0 rgb(0 0 0 / .3)`;
    document.body.append(bit);
    bits.add(bit);
    const side = (Math.random() - 0.5) * 150 * force;
    const up = (40 + Math.random() * 70) * force;
    const down = 70 + Math.random() * 90;
    // 抛物线拆成几步，每步都落在 2 像素的格子上。 / A parabola snapped to the art-pixel grid.
    const path = Array.from({ length: 10 }, (_, step) => {
      const t = step / 9;
      const left = Math.round((side * t) / 2) * 2;
      const top = Math.round((-up * 2 * t + (up + down) * 2 * t * t) / 2) * 2;
      return { transform: `translate(${left}px, ${top}px)`, opacity: t < 0.75 ? 1 : 0.6 };
    });
    const flight = bit.animate(path, { duration: 420 + Math.random() * 260 });
    flight.onfinish = () => {
      bits.delete(bit);
      bit.remove();
    };
  }
}

document.addEventListener("visibilitychange", () => {
  if (!document.hidden) return;
  bits.forEach((bit) => bit.remove());
  bits.clear();
});

/** 从一个元素的正中间崩。 */
export function burstFrom(element: Element, dust: Dust, count?: number, force?: number) {
  const box = element.getBoundingClientRect();
  burst(box.left + box.width / 2, box.top + box.height / 2, dust, count, force);
}

// ---------------------------------------------------------------- 点击声

const KEY = "bamboo.sound";
const watchers = new Set<() => void>();
let audio: AudioContext | undefined;
let sound = false;
try {
  sound = localStorage.getItem(KEY) === "on";
} catch {
  // 读不到就是关着。 / Off without storage.
}

export function setSound(on: boolean) {
  sound = on;
  try {
    localStorage.setItem(KEY, on ? "on" : "off");
  } catch {
    // 存不了就只管这一次。
  }
  watchers.forEach((watcher) => watcher());
  if (on) clickSound();
}

/** 设置页用：点击声现在开没开。 */
export const useSound = () =>
  useSyncExternalStore(
    (watcher) => {
      watchers.add(watcher);
      return () => {
        watchers.delete(watcher);
      };
    },
    () => sound,
  );

/** 设置页用：界面里的东西动不动。 / Whether things on screen move. */
export const useMotion = () =>
  useSyncExternalStore(
    (watcher) => {
      watchers.add(watcher);
      return () => {
        watchers.delete(watcher);
      };
    },
    () => motion,
  );

/** 「咔」一声，开了才响。`pitch` 大一点更脆，小一点更闷。 */
export function clickSound(pitch = 1) {
  if (!sound) return;
  try {
    audio ??= new AudioContext();
    if (audio.state === "suspended") void audio.resume();
    const at = audio.currentTime;
    const tone = audio.createOscillator();
    const level = audio.createGain();
    tone.type = "triangle";
    tone.frequency.setValueAtTime(980 * pitch, at);
    tone.frequency.exponentialRampToValueAtTime(260 * pitch, at + 0.05);
    level.gain.setValueAtTime(0.18, at);
    level.gain.exponentialRampToValueAtTime(0.001, at + 0.07);
    tone.connect(level).connect(audio.destination);
    tone.start(at);
    tone.stop(at + 0.08);
  } catch {
    // 没有声卡也不能妨碍点按钮。 / No audio device must never break a press.
  }
}

const SPRING: Keyframe[] = [
  { transform: "translateY(4px) scale(0.98, 0.94)" },
  { transform: "translateY(-4px) scale(1.02, 1.05)", offset: 0.45 },
  { transform: "translateY(2px)", offset: 0.75 },
  { transform: "none" },
];

/** 松手弹起来。 */
export function spring(element: Element) {
  if (lively()) element.animate(SPRING, { duration: 260, easing: "cubic-bezier(0.2, 0.9, 0.3, 1)" });
}

/**
 * 点一下该有的全套：声音、碎屑、弹起。自己写的能点的东西也叫它：`onClick={(e) => { pressed(e, "stone"); … }}`。
 *
 * Everything a press should do. Call it from any clickable you build yourself.
 */
export function pressed(
  event: { clientX: number; clientY: number; currentTarget: Element },
  dust: Dust = "stone",
  { pitch = 1, count = 12, force = 1, from }: { pitch?: number; count?: number; force?: number; from?: Element | null } = {},
) {
  clickSound(pitch);
  // 键盘按的没有位置，从中间崩。 / Keyboard presses have no position.
  if (from || (!event.clientX && !event.clientY)) burstFrom(from ?? event.currentTarget, dust, count, force);
  else burst(event.clientX, event.clientY, dust, count, force);
  spring(event.currentTarget);
}
