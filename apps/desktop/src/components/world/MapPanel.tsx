import { type ReactNode, type RefObject, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import styled from "styled-components";

import type { MapIndex } from "../../api";
import { dimensionName } from "../../lib/format";
import { jobs, runningJob } from "../../state/jobs";
import { islands, living, useQuiet } from "../../state/live";
import { players } from "../../state/players";
import { useServer } from "../../state/ServerContext";
import { createStore, type Store } from "../../state/store";
import { errorText } from "../../state/toastStore";
import { world } from "../../state/world";
import { wellSurface } from "../../theme/mixins";
import { Glyph } from "../../art/Pix";
import { Button, PanelHeader, Segmented, StateMessage } from "../ui";
import { askAgain, atlas, onNewWorld, openAtlas } from "./atlas";
import { useHand } from "./hand";
import { Marks } from "./Marks";
import { drawMap, drawPaper, type Scene } from "./paint";
import { around, fit, regionsBox, type View } from "./view";

const Frame = styled.div`
  ${wellSurface}
  position: relative;
  flex: 1;
  min-height: 0;

  & > canvas {
    position: absolute;
    inset: 6px;
    width: calc(100% - 12px);
    height: calc(100% - 12px);
    image-rendering: pixelated;
  }
`;

/* 这里面的拖动、滚轮都归地图。 / Everything inside belongs to the map's own gestures. */
const Land = styled.div`
  position: absolute;
  inset: 20px;
  overflow: clip;
  cursor: grab;
  touch-action: none;
  user-select: none;
  -webkit-user-select: none;
  @media (max-width: 560px) { inset: 14px; }

  &[data-held] { cursor: grabbing; }
  & > canvas { position: absolute; inset: 0; width: 100%; height: 100%; }
  &:focus-visible { outline: 2px solid ${({ theme }) => theme.color.gold}; outline-offset: 4px; }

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
  &:focus-visible > [data-aim] { display: block; }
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
  background: rgba(0, 0, 0, 0.7);
  color: #ffffff;
  line-height: 24px;
  pointer-events: none;
  &:empty { display: none; }
`;

const Over = styled.div`
  position: absolute;
  inset: 0;
  z-index: 1;
  display: flex;
  background: ${({ theme }) => theme.color.screen};
  cursor: default;
`;

const Note = styled.p`
  flex: none;
  min-height: 24px;
  margin-top: 8px;
  color: ${({ theme }) => theme.color.textDim};
  line-height: 24px;
`;

/** 每个维度上次看到哪，换页回来还在那里。换了世界就忘掉。 */
const kept = new Map<string, View>();
let lastDim = "minecraft:overworld";
onNewWorld(() => kept.clear());

const START: View = { x: 0, z: 0, scale: 0.25 };
const NO_REGIONS: MapIndex["regions"] = [];
/** 等玩家在哪的第一帧最多等这么久，等不到就按去过的地方摆。 */
const WAIT_MS = 1600;

/** 一开始看哪：把人和出生点都放进来。 */
function firstView(dim: string, regions: MapIndex["regions"], width: number, height: number): View {
  const people = [...living.get().byN.values()].filter((each) => each.dim === dim);
  const { info } = world.get();
  const points: { x: number; z: number }[] = info?.spawn.dim === dim ? [...people, info.spawn] : people;
  const box = around(points, 260) ?? regionsBox(regions);
  return box ? fit(box, width, height) : START;
}

/** 俯视图：后端画好的瓦片铺在羊皮纸上，世界边界、出生点和人标在上面，卡住的地方描红。 */
export function MapPanel() {
  const { phase } = useServer();
  const index = atlas.use((view) => view.index);
  const error = atlas.use((view) => view.error);
  const restoring = jobs.use((all) => runningJob(all)?.kind === "restore");
  const quiet = useQuiet();
  const [dim, setDim] = useState(lastDim);
  lastDim = dim;
  const dims = index?.dims ?? [];
  // 那个维度从来没存过（或者换了世界以后没有了）就回主世界。 / Fall back when the dimension is gone.
  useEffect(() => {
    if (index?.dim === dim && index.dims.length && !index.dims.includes(dim)) setDim(index.dims[0]);
  }, [index, dim]);
  // 换维度时目录先空着，名单照旧，标签不闪。 / Keep the tabs while the new index is on its way.
  const [tabs, setTabs] = useState<string[]>([]);
  useEffect(() => { if (index) setTabs(index.dims); }, [index]);

  const undrawn = index?.regions.filter(([, , version]) => version === 0).length ?? 0;
  const note = quiet ? "好几秒没有新数据，标的是刚才在哪。"
    : undrawn ? `还有 ${undrawn} 块正在画。`
    : !dims.length ? null
    : phase !== "running" ? "停服前存下的样子。"
    : "只画有人去过的地方。拖着走，滚轮放大，点人看他是谁。";

  return (
    <>
      <PanelHeader title="地图" icon="map">
        {tabs.length > 1 && <Segmented value={dim} label="看哪个维度" options={tabs.map((value) => ({ value, label: dimensionName(value) }))} onChange={setDim} />}
      </PanelHeader>
      <Sheet key={dim} dim={dim} index={index?.dim === dim ? index : null}>
        {!index && error != null && (
          <Over><StateMessage icon="warning" title="地图读不出来" hint={errorText(error)}>
            <Button type="button" onClick={askAgain}>再试一次</Button>
          </StateMessage></Over>
        )}
        {index && !dims.length && (
          <Over>{restoring
            ? <StateMessage icon="map" title="正在恢复备份" hint="做完了再画新的。" />
            : <StateMessage icon="map" title="还是一张白纸" hint="头一次开服时会生成世界，有人走过的地方会慢慢画出来。" />}</Over>
        )}
      </Sheet>
      <Note role="status">{note}</Note>
    </>
  );
}

function Sheet({ dim, index, children }: { dim: string; index: MapIndex | null; children: ReactNode }) {
  const paper = useRef<HTMLCanvasElement>(null);
  const land = useRef<HTMLDivElement>(null);
  const ink = useRef<HTMLCanvasElement>(null);
  const where = useRef<HTMLOutputElement>(null);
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
  useEffect(() => () => {
    cancelAnimationFrame(paint.current);
    paint.current = 0;
  }, []);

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
      // 平时不描岛的外沿，那是给排查卡顿看的；只标出事的那几片。 / Only islands in trouble are outlined.
      islands: [...byId.values()].filter((island) => island.dim === dim && island.state !== "ok"),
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
      if (canvas.width === wide && canvas.height === high) return;
      canvas.width = wide;
      canvas.height = high;
      drawPaper(sheet, sheet.clientWidth, sheet.clientHeight);
      // 画布一变大小就空了，这一帧里就补上，不闪。 / Resizing clears it, so refill before it shows.
      drawMap(canvas, sight.get(), ratio, scene.current);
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

  const whole = () => {
    const box = regionsBox(regions);
    if (!box || !land.current) return;
    hand.touched.current = true;
    hand.fly(fit(box, land.current.clientWidth, land.current.clientHeight));
  };
  const zoom = (times: number) => {
    hand.touched.current = true;
    hand.zoom(times);
  };
  const ready = Boolean(index?.dims.length);
  return (
    <Frame>
      <canvas ref={paper} aria-hidden />
      <Land
        ref={land}
        tabIndex={0}
        role="group"
        aria-label={`${dimensionName(dim)}的地图。方向键挪，加减号放大缩小，回车看中间那一处`}
        onPointerMove={(event) => {
          if (event.pointerType !== "mouse" || !where.current || !ready) return;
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
        {placed && ready && <Marks dim={dim} sight={sight} land={land as RefObject<HTMLElement | null>} hand={hand} spot={spot} onSpot={setSpot} />}
        {children}
        {ready && (
          <Tools>
            <Button type="button" $size="small" $square aria-label="放大" title="放大" onClick={() => zoom(2)}><Glyph name="plus" /></Button>
            <Button type="button" $size="small" $square aria-label="缩小" title="缩小" onClick={() => zoom(0.5)}><Glyph name="minimize" /></Button>
            <Button type="button" $size="small" $square aria-label="看全部去过的地方" title="看全部去过的地方" disabled={!regions.length} onClick={whole}><Glyph name="maximize" /></Button>
          </Tools>
        )}
        <Where ref={where} aria-hidden />
      </Land>
    </Frame>
  );
}

/** 点开的一处：地上一点，或者一堆人。人用编号记，他走动时跟着走。 */
export type Spot =
  | { kind: "land"; x: number; z: number; key: boolean }
  | { kind: "people"; who: readonly number[]; key: boolean };

export type Sight = Store<View>;
