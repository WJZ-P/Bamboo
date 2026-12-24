import { type ReactNode, type RefObject, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import styled, { keyframes } from "styled-components";

import type { MapIndex } from "../../api";
import { useRoute } from "../../app/route";
import { errorText, t } from "../../i18n";
import { jobs, runningJob } from "../../state/jobs";
import { islands, living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { usePhase } from "../../state/server";
import { createStore, type Store } from "../../state/store";
import { world } from "../../state/world";
import { usePhone } from "../../theme";
import { Button, Choices, Dim, Empty, IconButton, Line, media, onDark } from "../../ui";
import { askAgain, atlas, onNewWorld, openAtlas } from "./atlas";
import { useHand } from "./hand";
import { Marks } from "./Marks";
import { drawMap, drawPaper, type Scene } from "./paint";
import { around, fit, regionsBox, type View } from "./view";
import { dimName } from "./words";

const raise = keyframes`
  from { opacity: 0; transform: translateY(40px) rotate(-2deg); }
`;

const Column = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: minmax(0, 1fr) auto;
  gap: 14px;
  min-width: 0;
  min-height: 0;

  ${media.narrow} {
    grid-template-rows: min(58dvh, 620px) auto;
  }

  ${media.phone} {
    grid-template-rows: min(50dvh, 100vw - 24px) auto;
    gap: 10px;
  }
`;

const Paper = styled.div`
  --rim: 20px;
  position: relative;
  min-height: 0;
  filter: drop-shadow(8px 10px 0 rgb(0 0 0 / 0.4));
  animation: ${raise} 320ms var(--back);

  & > canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }

  ${media.phone} {
    --rim: 12px;
  }
`;

/* 手里拿的那一块：这里面的拖动、滚轮都归地图。 / Everything inside belongs to the map's own gestures. */
const Land = styled.div`
  position: absolute;
  inset: var(--rim);
  overflow: clip;
  cursor: grab;
  touch-action: none;
  user-select: none;
  -webkit-user-select: none;
  ${onDark}

  &[data-held] {
    cursor: grabbing;
  }

  & > canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }

  &:focus-visible {
    outline: 2px solid #1d4fb8;
    outline-offset: 4px;
  }

  /* 键盘用的时候中间有个十字，回车看的就是那里。 */
  & > [data-aim] {
    position: absolute;
    top: 50%;
    left: 50%;
    display: none;
    width: 22px;
    height: 22px;
    margin: -11px;
    background:
      linear-gradient(#ffffff, #ffffff) center / 2px 100% no-repeat,
      linear-gradient(#ffffff, #ffffff) center / 100% 2px no-repeat;
    mix-blend-mode: difference;
    pointer-events: none;
  }

  &:focus-visible > [data-aim] {
    display: block;
  }
`;

const Tools = styled.div`
  position: absolute;
  z-index: 2;
  top: 8px;
  right: 8px;
  display: grid;
  gap: 6px;
`;

const Where = styled.output`
  position: absolute;
  z-index: 1;
  bottom: 8px;
  left: 8px;
  padding: 0 8px;
  background: rgb(0 0 0 / 0.62);
  font-size: var(--tiny);
  line-height: 20px;
  pointer-events: none;

  &:empty {
    display: none;
  }
`;

const Over = styled.div`
  position: absolute;
  inset: 0;
  z-index: 1;
  display: grid;
  place-items: center;
  --text: #2a1c0c;
  --dim: #6a5232;
  --bad: #8f1511;
  color: var(--text);
  text-shadow: none;
`;

/** 每个维度上次看到哪，换页回来还在那里。换了世界就忘掉。 */
const kept = new Map<string, View>();
let lastDim = "minecraft:overworld";
onNewWorld(() => kept.clear());

const START: View = { x: 0, z: 0, scale: 0.25 };
const NO_REGIONS: MapIndex["regions"] = [];
/** 等玩家在哪的第一帧最多等这么久，等不到就按去过的地方摆。 */
const WAIT_MS = 1600;

/** 一开始看哪：地址里指了就看那里，不然把人和出生点都放进来。 */
function firstView(dim: string, regions: MapIndex["regions"], width: number, height: number): View {
  const people = [...living.get().byN.values()].filter((each) => each.dim === dim);
  const { info } = world.get();
  const points: { x: number; z: number }[] = info?.spawn.dim === dim ? [...people, info.spawn] : people;
  const box = around(points, 260) ?? regionsBox(regions);
  return box ? fit(box, width, height) : START;
}

/**
 * 手拿的地图：后端画好的瓦片铺在羊皮纸上，岛的外沿、世界边界、出生点和人标在上面。
 *
 * The map in hand: the backend's tiles on parchment, with islands, the border, the spawn and people on top.
 */
export function MapView() {
  const phase = usePhase();
  const { query } = useRoute();
  const index = atlas.use((view) => view.index);
  const error = atlas.use((view) => view.error);
  const restoring = jobs.use((all) => runningJob(all)?.kind === "restore");
  const quiet = useQuiet();
  const [dim, setDim] = useState(query.dim ?? lastDim);
  // 别的页指过来的：`#/world?dim=…&x=…&z=…`。 / Other pages can point at a spot.
  const [asked, setAsked] = useState(query);
  if (asked !== query) {
    setAsked(query);
    if (query.dim) setDim(query.dim);
  }
  lastDim = dim;
  const dims = index?.dims ?? [];
  // 那个维度从来没存过（或者换了世界以后没有了）就回主世界。 / Fall back when the dimension is gone.
  useEffect(() => {
    if (index?.dim === dim && index.dims.length && !index.dims.includes(dim)) setDim(index.dims[0]);
  }, [index, dim]);

  const undrawn = index?.regions.filter(([, , version]) => version === 0).length ?? 0;
  const note = quiet ? t("好几秒没有新数据，标的是刚才在哪", "No news for a few seconds; people are shown where they last were")
    : undrawn ? t(`还有 ${undrawn} 块正在画`, `${undrawn} more being drawn`)
    : phase !== "running" && dims.length ? t("停服前存下的样子", "As it was last saved")
    : dims.length ? t("只画去过的地方", "Only where someone has been")
    : null;

  return (
    <Column>
      <Sheet key={dim} dim={dim} index={index?.dim === dim ? index : null}>
        {!index && Boolean(error) && (
          <Over>
            <Empty bad title={t("地图读不出来", "The map cannot be read")} note={errorText(error)}>
              <Button size="small" icon="restart" onClick={askAgain}>{t("再试一次", "Try again")}</Button>
            </Empty>
          </Over>
        )}
        {index && !dims.length && (
          <Over>
            {restoring
              ? <Empty icon="map" title={t("正在恢复备份", "Restoring a backup")} note={t("做完了再画新的。", "The map is drawn again once it is done.")} />
              : <Empty icon="map" title={t("还是一张白纸", "Still a blank sheet")} note={t("还没有世界，头一次开服时会生成一个。有人走过的地方会慢慢画出来。", "There is no world yet. The first start makes one, and the map fills in where people go.")} />}
          </Over>
        )}
      </Sheet>
      <Line>
        {dims.length > 1 && (
          <Choices
            label={t("看哪个维度", "Dimension")}
            value={dim}
            options={dims.map((each) => ({ value: each, label: dimName(each) }))}
            onChange={setDim}
          />
        )}
        {note && <Dim role="status">{note}</Dim>}
      </Line>
    </Column>
  );
}

function Sheet({ dim, index, children }: { dim: string; index: MapIndex | null; children: ReactNode }) {
  const paper = useRef<HTMLCanvasElement>(null);
  const land = useRef<HTMLDivElement>(null);
  const ink = useRef<HTMLCanvasElement>(null);
  const where = useRef<HTMLOutputElement>(null);
  const phone = usePhone();
  const { query } = useRoute();
  const [sight] = useState(() => createStore<View>(kept.get(dim) ?? START));
  const [placed, setPlaced] = useState(kept.has(dim));
  const [spot, setSpot] = useState<Spot | null>(null);
  const scene = useRef<Scene>({ regions: NO_REGIONS, islands: [], border: null });
  const byId = islands.use((view) => view.byId);
  const borders = world.use((view) => view.info?.borders);
  const regions = index?.regions ?? NO_REGIONS;

  const paint = useRef(0);
  const draw = useCallback(() => {
    if (paint.current) return;
    paint.current = requestAnimationFrame(() => {
      paint.current = 0;
      if (ink.current) drawMap(ink.current, sight.get(), window.devicePixelRatio || 1, scene.current);
    });
  }, [sight]);
  useEffect(() => () => cancelAnimationFrame(paint.current), []);

  const tap = useCallback((dx: number, dz: number, key: boolean) => {
    const { x, z, scale } = sight.get();
    setSpot((now) => (now && !key ? null : { kind: "land", x: x + dx / scale, z: z + dz / scale, key }));
  }, [sight]);
  const away = useCallback(() => setSpot(null), []);
  const hand = useHand(land, sight, tap, away);

  useEffect(() => openAtlas(dim, draw), [dim, draw]);
  useLayoutEffect(() => {
    scene.current = {
      regions,
      islands: [...byId.values()].filter((island) => island.dim === dim),
      // 没动过的边界有六千万格宽，画它没有意义。 / The default border is far beyond any map.
      border: borders?.find((border) => border.dim === dim && border.size < 1_000_000) ?? null,
    };
    draw();
  }, [regions, byId, borders, dim, draw]);
  useEffect(() => sight.subscribe(() => {
    kept.set(dim, sight.get());
    draw();
  }), [sight, dim, draw]);

  useLayoutEffect(() => {
    const [sheet, box, canvas] = [paper.current, land.current, ink.current];
    if (!sheet || !box || !canvas) return;
    const settle = () => {
      const ratio = window.devicePixelRatio || 1;
      const wide = Math.round(box.clientWidth * ratio);
      const high = Math.round(box.clientHeight * ratio);
      if (canvas.width !== wide || canvas.height !== high) {
        canvas.width = wide;
        canvas.height = high;
        const { width, height } = sheet.getBoundingClientRect();
        drawPaper(sheet, width, height);
        // 画布一变大小就空了，这一帧里就补上，不闪。 / Resizing clears it, so refill before it shows.
        drawMap(canvas, sight.get(), ratio, scene.current);
      }
    };
    settle();
    const watcher = new ResizeObserver(settle);
    watcher.observe(box);
    return () => watcher.disconnect();
  }, [sight]);

  /** 头一回摆好位置：等目录，也等人在哪。 / Waits for the index and for where people are. */
  useEffect(() => {
    if (placed || !index) return;
    const put = () => {
      if (land.current && !hand.touched.current) sight.set(firstView(dim, index.regions, land.current.clientWidth, land.current.clientHeight));
      setPlaced(true);
    };
    if (!players.get().list.length || living.get().byN.size) return put();
    const stop = living.subscribe(put);
    const timer = window.setTimeout(put, WAIT_MS);
    return () => {
      stop();
      window.clearTimeout(timer);
    };
  }, [placed, index, dim, sight, hand]);
  useEffect(() => {
    const [x, z] = [Number(query.x), Number(query.z)];
    if (!query.x || !query.z || !Number.isFinite(x) || !Number.isFinite(z) || (query.dim ?? dim) !== dim) return;
    hand.touched.current = true;
    sight.set({ x, z, scale: Math.max(1, sight.get().scale) });
    setSpot({ kind: "land", x, z, key: false });
    setPlaced(true);
  }, [query, dim, sight, hand]);

  const whole = () => {
    const box = regionsBox(regions);
    if (!box || !land.current) return;
    hand.touched.current = true;
    hand.fly(fit(box, land.current.clientWidth, land.current.clientHeight));
  };

  const label = useMemo(() => t(`${dimName(dim)}的地图。方向键挪，加减号放大缩小，回车看中间那一处`, `Map of the ${dimName(dim)}. Arrows move, plus and minus zoom, Enter opens the spot in the middle`), [dim]);
  return (
    <Paper>
      <canvas ref={paper} aria-hidden />
      <Land
        ref={land}
        tabIndex={0}
        role="group"
        aria-label={label}
        onPointerMove={(event) => {
          if (event.pointerType !== "mouse" || !where.current || !index?.dims.length) return;
          const at = event.currentTarget.getBoundingClientRect();
          const { x, z, scale } = sight.get();
          where.current.textContent = `${Math.floor(x + (event.clientX - at.left - at.width / 2) / scale)}, ${Math.floor(z + (event.clientY - at.top - at.height / 2) / scale)}`;
        }}
        onPointerLeave={() => {
          if (where.current) where.current.textContent = "";
        }}
        onKeyDown={(event) => {
          // 弹窗挂在页面上，它里面按的键也会冒到这里来，不算。 / Keys inside a portalled dialog bubble here too.
          if (event.key !== "Escape" || !spot || !event.currentTarget.contains(event.target as Node)) return;
          event.preventDefault();
          setSpot(null);
          land.current?.focus();
        }}
      >
        <canvas ref={ink} aria-hidden />
        <i data-aim="" />
        {placed && Boolean(index?.dims.length) && (
          <Marks dim={dim} sight={sight} land={land as RefObject<HTMLElement | null>} hand={hand} spot={spot} onSpot={setSpot} />
        )}
        {children}
        {Boolean(index?.dims.length) && (
          <Tools>
            {!phone && <IconButton size="small" icon="plus" label={t("放大", "Zoom in")} onClick={() => { hand.touched.current = true; hand.zoom(2); }} />}
            {!phone && <IconButton size="small" icon="minus" label={t("缩小", "Zoom out")} onClick={() => { hand.touched.current = true; hand.zoom(0.5); }} />}
            <IconButton size="small" icon="whole" label={t("看全部去过的地方", "Show everything explored")} disabled={!regions.length} onClick={whole} />
          </Tools>
        )}
        <Where ref={where} aria-hidden />
      </Land>
    </Paper>
  );
}

/** 点开的一处：地上一点，或者一堆人。人用编号记，他走动时跟着走。 */
export type Spot =
  | { kind: "land"; x: number; z: number; key: boolean }
  | { kind: "people"; who: readonly number[]; key: boolean };

export type Sight = Store<View>;
