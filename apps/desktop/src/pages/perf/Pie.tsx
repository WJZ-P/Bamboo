import { type KeyboardEvent, useEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { errorText, t } from "../../i18n";
import { useQuiet } from "../../state/live";
import { lag } from "../../state/performance";
import { Button, burstFrom, clickSound, Dim, Empty, lively, media, Skeleton, Window } from "../../ui";
import type { Isle } from "./isles";
import { type Level, levels, share, type Slice } from "./slices";
import { useSurvey } from "./survey";

const COLORS = ["#e2433a", "#5f9a3a", "#d8a02c", "#4a72d8", "#b45ad8", "#3aa8a0", "#d8743a", "#8a8a8a"];
const W = 150;
const H = 92;
const RX = 62;
const RY = 30;
const TALL = 12;
const CX = W / 2;
const CY = 36;

/** 椭圆里的每个点朝哪（一圈是 0 到 1，从正上方顺时针）。画的时候只查表。 / Each pixel's angle, once. */
const DOTS = (() => {
  const list: { x: number; y: number; turn: number }[] = [];
  for (let y = 0; y < H; y += 1) {
    for (let x = 0; x < W; x += 1) {
      const dx = (x + 0.5 - CX) / RX;
      const dy = (y + 0.5 - CY) / RY;
      if (dx * dx + dy * dy <= 1) list.push({ x, y, turn: (Math.atan2(dy, dx) / (Math.PI * 2) + 1.25) % 1 });
    }
  }
  return list;
})();

/** 画布要的颜色，`dark` 是侧面。 */
const ink = (hex: string, dark: number) => {
  const [r, g, b] = [1, 3, 5].map((at) => Math.min(255, Math.round(Number.parseInt(hex.slice(at, at + 2), 16) * dark)));
  return (255 << 24) | (b << 16) | (g << 8) | r;
};
const TOPS = COLORS.map((color) => ink(color, 1));
const SPECKS = COLORS.map((color) => ink(color, 1.1));
const SIDES = COLORS.map((color) => ink(color, 0.56));

/** 调试画面里那种厚厚的饼。指到哪块哪块往外挪一点。 / The debug screen's thick pie. */
function Cake({ slices, total, on, onPoint, onOpen, label }: {
  slices: readonly Slice[]; total: number; on: number; onPoint: (index: number) => void; onOpen: (index: number) => void; label: string;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const hit = useRef(new Int8Array(W * H).fill(-1));
  const lift = useRef<number[]>([]);
  useEffect(() => {
    const pen = canvas.current?.getContext("2d");
    if (!pen) return;
    let frame = 0;
    let from = 0;
    const ends = slices.map(({ value }) => (from += value / total));
    const image = pen.createImageData(W, H);
    const dots = new Uint32Array(image.data.buffer);
    const draw = () => {
      let moving = false;
      const shift = slices.map((_, index) => {
        const goal = index === on && slices.length > 1 ? 7 : 0;
        const old = lift.current[index] ?? 0;
        const next = !lively() || Math.abs(goal - old) < 0.4 ? goal : old + (goal - old) * 0.35;
        if (next !== goal) moving = true;
        lift.current[index] = next;
        const angle = ((ends[index] + (ends[index - 1] ?? 0)) / 2) * Math.PI * 2 - Math.PI / 2;
        return [Math.round(Math.cos(angle) * next), Math.round(Math.sin(angle) * next * 0.5)];
      });
      dots.fill(0);
      hit.current.fill(-1);
      const whose = (turn: number) => { let index = 0; while (index < ends.length - 1 && turn >= ends[index]) index += 1; return index; };
      for (const top of [false, true]) {
        for (const { x, y, turn } of DOTS) {
          const index = whose(turn);
          const color = index % COLORS.length;
          const px = x + shift[index][0];
          const py = y + shift[index][1];
          if (px < 0 || px >= W || py < 0) continue;
          if (top) {
            if (py >= H) continue;
            dots[py * W + px] = (x + y) % 7 === 0 ? SPECKS[color] : TOPS[color];
            hit.current[py * W + px] = index;
          } else for (let down = 1; down <= TALL && py + down < H; down += 1) dots[(py + down) * W + px] = SIDES[color];
        }
      }
      pen.putImageData(image, 0, 0);
      if (moving) frame = requestAnimationFrame(draw);
    };
    draw();
    return () => cancelAnimationFrame(frame);
  }, [slices, total, on]);
  const find = (event: { clientX: number; clientY: number }) => {
    const box = canvas.current!.getBoundingClientRect();
    return hit.current[Math.floor(((event.clientY - box.top) / box.height) * H) * W + Math.floor(((event.clientX - box.left) / box.width) * W)] ?? -1;
  };
  return (
    <canvas
      ref={canvas}
      width={W}
      height={H}
      role="img"
      aria-label={label}
      data-open={slices[on]?.open ? "" : undefined}
      onPointerMove={(event) => event.pointerType === "mouse" && onPoint(find(event))}
      onPointerLeave={() => onPoint(-1)}
      onClick={(event) => onOpen(find(event))}
    />
  );
}

const Body = styled.div`
  display: flex;
  align-items: center;
  gap: 18px;
  min-height: 236px;

  & > canvas {
    flex: none;
    width: 300px;
    height: 184px;
  }

  & > canvas[data-open] { cursor: pointer; }

  ${media.phone} {
    flex-direction: column;
    align-items: stretch;
    gap: 8px;
    & > canvas { align-self: center; }
  }
`;

const Legend = styled.ul`
  flex: 1;
  min-width: 0;
`;

const Item = styled.button`
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 30px;
  padding: 0 6px;
  border: 2px solid transparent;
  text-align: start;

  & > i {
    flex: none;
    width: 14px;
    height: 14px;
    box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.35), inset -2px -2px 0 rgb(0 0 0 / 0.35);
  }

  & > span { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  & > b { width: 48px; text-align: end; }

  &[data-on] { border-color: #ffffff; background: rgb(255 255 255 / 0.16); }
  &[data-open]:active { transform: translateY(2px); }
  &:not([data-open]) { cursor: default; }

  ${media.touch} { min-height: 44px; }
`;

const Path = styled.nav`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  margin: -4px 0 8px;
  color: var(--dim);

  & > span { color: var(--text); }
`;

/** 顺序不跟着每秒的小波动换来换去：后面的比前面的大出三成才换。 / Small jitter does not reorder slices. */
function useCalm(level: Level): readonly Slice[] {
  const order = useRef<{ title: string; keys: string[] }>({ title: "", keys: [] });
  return useMemo(() => {
    const before = order.current.title === level.title ? order.current.keys : [];
    const place = (slice: Slice) => { const at = before.indexOf(slice.key); return at < 0 ? before.length : at; };
    const list = [...level.slices].sort((a, b) => place(a) - place(b));
    for (let round = 0; round < list.length; round += 1) {
      for (let at = 1; at < list.length; at += 1) {
        const last = list[at - 1].key === "rest";
        if (list[at].key !== "rest" && (last || list[at].value > list[at - 1].value * 1.3)) [list[at - 1], list[at]] = [list[at], list[at - 1]];
      }
    }
    order.current = { title: level.title, keys: list.map(({ key }) => key) };
    return list;
  }, [level]);
}

/**
 * 时间花在哪。和游戏里的调试饼图一样按数字钻进去，`0` 退回来；上下键在图例里走，回车也是钻进去。
 *
 * Where the time goes. As in the game's debug pie the digits open a slice and 0 goes back.
 */
export function Pie({ isles, opened, onOpen, still }: { isles: readonly Isle[]; opened: number | null; onOpen: (id: number | null) => void; still: string | null }) {
  const report = lag.use((value) => value);
  const quiet = useQuiet();
  const [deeper, setDeeper] = useState<{ of: number | null; path: readonly string[] }>({ of: opened, path: [] });
  // 换了一个岛，里面走到哪就不算了。 / Another island starts from its top.
  const rest = deeper.of === opened ? deeper.path : [];
  const path = opened === null ? rest : [`island:${opened}`, ...rest];
  const isle = isles.find(({ id }) => id === opened);
  const survey = useSurvey(opened, isle !== undefined && isle.state !== "stuck");
  const trail = useMemo(() => levels({ isles, report, survey: survey.value }, path), [isles, report, survey.value, path.join("\n")]);
  const level = trail[trail.length - 1];
  const slices = useCalm(level);
  const total = slices.reduce((sum, { value }) => sum + value, 0);
  const [on, setOn] = useState(-1);
  const [stop, setStop] = useState(0);
  const list = useRef<HTMLUListElement>(null);
  const moved = useRef(false);

  const walk = (next: readonly string[]) => {
    clickSound(next.length > path.length ? 1.3 : 0.9);
    setOn(-1);
    setStop(0);
    // 键盘钻进去以后，焦点还在图例上。 / Keep the keyboard on the legend.
    moved.current = list.current?.contains(document.activeElement) ?? false;
    const id = next[0]?.startsWith("island:") ? Number(next[0].slice(7)) : null;
    setDeeper({ of: id, path: id === null ? next : next.slice(1) });
    if (id !== opened) onOpen(id);
  };
  const open = (index: number) => {
    const slice = slices[index];
    if (!slice?.open) return;
    const button = list.current?.children[index]?.firstElementChild;
    if (button) burstFrom(button, "gold", 5, 0.5);
    walk([...path.slice(0, trail.length - 1), slice.key]);
  };
  const back = () => trail.length > 1 && walk(path.slice(0, trail.length - 2));
  useEffect(() => {
    if (!moved.current) return;
    moved.current = false;
    list.current?.querySelector<HTMLElement>("button")?.focus();
  }, [trail.length]);

  const keys = (event: KeyboardEvent) => {
    if (event.ctrlKey || event.metaKey || event.altKey || (event.target as Element).closest("input")) return;
    if (/^\d$/.test(event.key)) {
      // 在饼图上，数字是钻进去，不是换页。 / Here the digits open slices instead of changing the page.
      event.preventDefault();
      if (event.key === "0") back();
      else open(Number(event.key) - 1);
      return;
    }
    if ((event.key === "Backspace" || event.key === "ArrowLeft" || event.key === "Escape") && trail.length > 1) {
      event.preventDefault();
      return void back();
    }
    if (!list.current?.contains(event.target as Node)) return;
    const next = { ArrowDown: stop + 1, ArrowUp: stop - 1, Home: 0, End: slices.length - 1 }[event.key];
    if (event.key === "ArrowRight") {
      event.preventDefault();
      return open(stop);
    }
    if (next === undefined) return;
    event.preventDefault();
    const to = (next + slices.length) % slices.length;
    setStop(to);
    list.current.children[to]?.querySelector("button")?.focus();
  };

  const at = Math.min(stop, slices.length - 1);
  return (
    <Window
      title={t("一刻的时间花在哪", "Where a tick goes")}
      aside={trail.length > 1 && <Button size="small" icon="back" onClick={() => void back()} hint={t("退一层，按 0 也行", "One level up. 0 works too")}>{t("退回去", "Back")}</Button>}
    >
      <div onKeyDown={keys}>
        {trail.length > 1 && (
          <Path aria-label={t("现在看的是", "You are looking at")}>
            {trail.map(({ title }, index) => index === trail.length - 1
              ? <span key={index} aria-current="true">{title}</span>
              : <span key={index} style={{ display: "contents" }}><Button tone="link" onClick={() => walk(path.slice(0, index))}>{title}</Button> ›</span>)}
          </Path>
        )}
        {!slices.length ? (
          still ? <Empty icon="night" title={still} />
            : survey.error ? <Empty bad title={t("没数成", "Could not count")} note={errorText(survey.error)}><Button onClick={survey.again}>{t("再数一次", "Try again")}</Button></Empty>
            : quiet ? <Empty bad title={t("一直没有数据来", "No figures have come in")} />
            : <Skeleton rows={4} rowHeight={48} />
        ) : (
          <Body data-stale={survey.busy ? "" : undefined}>
            <Cake
              slices={slices}
              total={total}
              on={on}
              onPoint={setOn}
              onOpen={open}
              label={t(`${level.title}：${slices.map(({ name, value }) => `${name} ${share(value / total)}`).join("，")}`, `${level.title}: ${slices.map(({ name, value }) => `${name} ${share(value / total)}`).join(", ")}`)}
            />
            <Legend ref={list} aria-label={level.title}>
              {slices.map((slice, index) => (
                <li key={slice.key}>
                  <Item
                    type="button"
                    tabIndex={index === at ? 0 : -1}
                    data-on={index === on ? "" : undefined}
                    data-open={slice.open ? "" : undefined}
                    aria-label={`${index + 1}. ${slice.name}${t("，", ", ")}${level.say(slice.value)}${t("，", ", ")}${share(slice.value / total)}`}
                    aria-disabled={slice.open ? undefined : true}
                    aria-description={slice.open ? t("按下去看里面", "Press to look inside") : undefined}
                    onPointerEnter={() => setOn(index)}
                    onPointerLeave={() => setOn(-1)}
                    onFocus={() => { setStop(index); setOn(index); }}
                    onBlur={() => setOn(-1)}
                    onClick={() => open(index)}
                  >
                    <i style={{ background: COLORS[index % COLORS.length] }} />
                    <span>[{index + 1}] {slice.name}</span>
                    <b>{share(slice.value / total)}</b>
                  </Item>
                </li>
              ))}
            </Legend>
          </Body>
        )}
        {slices.length > 0 && <Dim as="p">{slices[on] ? `${slices[on].name}${t("：", ": ")}${level.say(slices[on].value)}` : level.note}</Dim>}
      </div>
    </Window>
  );
}
