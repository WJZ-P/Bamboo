import { mapIndex, type MapIndex, type MapLevel, mapTile } from "../../api";
import { attention } from "../../state/attention";
import { createStore } from "../../state/store";

/**
 * 手上的瓦片和它们的目录。目录隔几秒问一次，只在地图开着、看得见时问（问了后端才会画新的）；瓦片只取画面里
 * 看得见的，离中间近的先取，旧图一直留到新图来，画面不闪。
 *
 * The tiles at hand and their index. The index is asked for every few seconds while the map is open and
 * visible, since asking is what makes the backend draw. Only tiles in view are fetched, nearest first,
 * and an old picture stays until the new one is here.
 */
export interface AtlasView {
  /** 正在看的维度的目录，还没读到时是 null。 */
  index: MapIndex | null;
  error: unknown;
}

interface Tile {
  bitmap: ImageBitmap | null;
  version: number;
  loading: boolean;
  /** 这之前别再要：还没画好，或者刚没取成。 */
  after: number;
  used: number;
}

export interface Wanted {
  x: number;
  z: number;
  version: number;
  /** 离画面中间多远，近的先取。 */
  far: number;
}

const AT_ONCE = 6;
/** 还有要画的，和都画好了。平时 `pending` 也常是 2、3，不是出了事。 */
const SOON_MS = 1500;
const LATER_MS = 6000;
const AGAIN_MS = 1200;
const FAILED_MS = 5000;
/** 图最多占这么多内存，超过就丢最久没画到的。 */
const MOST_BYTES = 120 * 1024 * 1024;
const SIDE = [512, 128, 32] as const;

export const atlas = createStore<AtlasView>({ index: null, error: null });

const tiles = new Map<string, Tile>();
let bytes = 0;
let world: string | null = null;
let dim = "";
let opened = 0;
let timer = 0;
let turn = 0;
let active = 0;
let retry = 0;
let frame = 0;
let queue: { key: string; dim: string; level: MapLevel; want: Wanted }[] = [];
let changed: () => void = () => {};
const forgotten = new Set<() => void>();

const keyOf = (level: MapLevel, x: number, z: number, of = dim) => `${of}|${level}|${x}|${z}`;

function drop(key: string, tile: Tile) {
  if (tile.bitmap) {
    bytes -= tile.bitmap.width * tile.bitmap.height * 4;
    tile.bitmap.close();
  }
  tiles.delete(key);
}

async function ask() {
  window.clearTimeout(timer);
  if (!opened || !attention.getSnapshot().visible) return;
  const mine = ++turn;
  const of = dim;
  try {
    const index = await mapIndex(of);
    if (mine !== turn) return;
    if (index.world !== world) {
      // 换了世界、恢复了备份：旧图一张都不能留。 / Another world: not one old picture may stay.
      if (world !== null) forgotten.forEach((forget) => forget());
      world = index.world;
      for (const [key, tile] of tiles) drop(key, tile);
    }
    atlas.set({ index, error: null });
  } catch (error) {
    if (mine !== turn) return;
    atlas.set({ index: atlas.get().index?.dim === of ? atlas.get().index : null, error });
  }
  if (opened) timer = window.setTimeout(ask, atlas.get().index?.pending || atlas.get().error ? SOON_MS : LATER_MS);
}

/** 换了世界时叫一声，记着的位置也作废。 */
export const onNewWorld = (forget: () => void) => void forgotten.add(forget);

/** 开始看一个维度。`repaint` 在来了新图时叫；返回的函数是不看了。 */
export function openAtlas(of: string, repaint: () => void) {
  opened += 1;
  changed = repaint;
  if (of !== dim) {
    dim = of;
    queue = [];
    // 换维度时先空着，不把别的维度的目录当成这个的。
    atlas.set({ index: null, error: null });
  }
  void ask();
  const stop = attention.subscribe(() => void ask());
  return () => {
    stop();
    opened -= 1;
    if (!opened) {
      window.clearTimeout(timer);
      window.clearTimeout(retry);
      turn += 1;
      queue = [];
    }
  };
}
export const askAgain = () => void ask();

/** 画一块要用的图：要的那种比例没有就先拿别的比例顶着。没有图是 null。 */
export function pictureFor(level: MapLevel, x: number, z: number): ImageBitmap | null {
  const order: MapLevel[] = level === 0 ? [0, 1, 2] : level === 1 ? [1, 2, 0] : [2, 1, 0];
  for (const each of order) {
    const tile = tiles.get(keyOf(each, x, z));
    if (tile?.bitmap) {
      tile.used = frame;
      return tile.bitmap;
    }
  }
  return null;
}

/** 这一帧看得见的几块：没有的、旧了的排队去取。 / Queues what this frame shows and lacks. */
export function want(level: MapLevel, list: readonly Wanted[]) {
  frame += 1;
  queue = list
    .filter(({ x, z, version }) => {
      const tile = tiles.get(keyOf(level, x, z));
      return !tile || (!tile.loading && (!tile.bitmap || tile.version !== version));
    })
    .sort((a, b) => a.far - b.far)
    .map((each) => ({ key: keyOf(level, each.x, each.z), dim, level, want: each }));
  pump();
}

function pump() {
  window.clearTimeout(retry);
  const now = performance.now();
  let next = Infinity;
  const left: typeof queue = [];
  for (const item of queue) {
    const tile = tiles.get(item.key);
    if (tile?.loading) continue;
    if (tile && tile.after > now) {
      next = Math.min(next, tile.after);
      left.push(item);
    } else if (active < AT_ONCE) void load(item);
    else left.push(item);
  }
  queue = left;
  if (opened && Number.isFinite(next)) retry = window.setTimeout(pump, next - now + 5);
}

async function load({ key, dim: of, level, want: { x, z, version } }: (typeof queue)[number]) {
  const tile: Tile = tiles.get(key) ?? { bitmap: null, version: -1, loading: false, after: 0, used: frame };
  tiles.set(key, tile);
  tile.loading = true;
  active += 1;
  const from = world;
  let bitmap: ImageBitmap | null = null;
  let wait = AGAIN_MS;
  try {
    bitmap = await mapTile(of, level, x, z, version);
  } catch {
    // 断线、面板忙：过一会儿自己再要。整张地图都读不到时，目录那边会说。 / The index reports real trouble.
    wait = FAILED_MS;
  }
  active -= 1;
  tile.loading = false;
  if (tiles.get(key) !== tile || from !== world) bitmap?.close();
  else if (bitmap) {
    if (tile.bitmap) {
      bytes -= tile.bitmap.width * tile.bitmap.height * 4;
      tile.bitmap.close();
    }
    tile.bitmap = bitmap;
    tile.version = version;
    tile.used = frame;
    tile.after = 0;
    bytes += SIDE[level] ** 2 * 4;
    if (bytes > MOST_BYTES) sweep();
    changed();
  } else {
    tile.after = performance.now() + wait;
    queue.push({ key, dim: of, level, want: { x, z, version, far: Infinity } });
  }
  pump();
}

function sweep() {
  // 刚画的那一帧用过的不动。 / Whatever the latest frame used stays.
  const old = [...tiles].filter(([, tile]) => tile.bitmap && !tile.loading && tile.used < frame - 1).sort(([, a], [, b]) => a.used - b.used);
  for (const [key, tile] of old) {
    if (bytes <= MOST_BYTES * 0.8) return;
    drop(key, tile);
  }
}
