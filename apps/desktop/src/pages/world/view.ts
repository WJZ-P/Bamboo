/** 地图看哪、多大，怎么把离得近的头像合到一起。只有算法，`scripts/test-world-map.mjs` 单独测。 / Map arithmetic only. */

/** 画面正中是哪个方块，一个方块画成几个 CSS 像素。 */
export interface View {
  x: number;
  z: number;
  scale: number;
}

/** 一张瓦片盖多少方块。 */
export const REGION = 512;
export const MIN_SCALE = 1 / 32;
export const MAX_SCALE = 8;
export const clampScale = (scale: number) => Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));

/** 三种比例的瓦片里用哪种：取一格不小于一个屏幕像素的，不糊也不多取。 / `size` is device pixels per block. */
export const levelFor = (size: number): 0 | 1 | 2 => (size >= 1 ? 0 : size >= 0.25 ? 1 : 2);

/** 换个大小，`dx`、`dz`（离画面正中几个 CSS 像素）底下的那个方块不动。 / Keeps what is under the pointer still. */
export function zoomAbout(view: View, scale: number, dx = 0, dz = 0): View {
  const to = clampScale(scale);
  return { x: view.x + dx / view.scale - dx / to, z: view.z + dz / view.scale - dz / to, scale: to };
}

export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** 把一片全放进画面。 */
export function fit({ left, top, right, bottom }: Box, width: number, height: number, most = 2): View {
  const scale = Math.min(width / Math.max(1, right - left), height / Math.max(1, bottom - top), most);
  return { x: (left + right) / 2, z: (top + bottom) / 2, scale: clampScale(scale) };
}

/** 几个点外面留一圈，至少这么宽。没有点就是 null。 */
export function around(points: readonly { x: number; z: number }[], margin: number): Box | null {
  if (!points.length) return null;
  const box = { left: Infinity, top: Infinity, right: -Infinity, bottom: -Infinity };
  for (const { x, z } of points) {
    box.left = Math.min(box.left, x - margin);
    box.right = Math.max(box.right, x + margin);
    box.top = Math.min(box.top, z - margin);
    box.bottom = Math.max(box.bottom, z + margin);
  }
  return box;
}

export const regionsBox = (regions: Iterable<readonly [x: number, z: number, version: number]>): Box | null => {
  let box: Box | null = null;
  for (const [x, z] of regions) {
    box ??= { left: Infinity, top: Infinity, right: -Infinity, bottom: -Infinity };
    box.left = Math.min(box.left, x * REGION);
    box.right = Math.max(box.right, (x + 1) * REGION);
    box.top = Math.min(box.top, z * REGION);
    box.bottom = Math.max(box.bottom, (z + 1) * REGION);
  }
  return box;
};

/** 一堆头像画出来多宽：一个头、两个头、三个头加「还有几个」。 / How wide a pin of so many heads is. */
const wide = (count: number) => (count === 1 ? 40 : count === 2 ? 68 : 120);
const HIGH = 32;
/** 画面上会叠在一起的头像合成一堆。只看大小，拖动时不用重算。 / Pins that would overlap become one. */
export function gather<T extends { x: number; z: number }>(items: readonly T[], scale: number) {
  const groups: { x: number; z: number; items: T[] }[] = [];
  for (const item of items) {
    const group = { x: item.x, z: item.z, items: [item] };
    // 合完变宽了，可能又碰到别的，所以从头再找。 / A merged pin is wider and may touch the next one.
    for (let i = 0; i < groups.length;) {
      const other = groups[i];
      const reach = (wide(group.items.length) + wide(other.items.length)) / 2;
      if (Math.abs(other.x - group.x) * scale >= reach || Math.abs(other.z - group.z) * scale >= HIGH) {
        i += 1;
        continue;
      }
      // 停在人多的那一边。 / Stay where most of them are.
      if (other.items.length >= group.items.length) Object.assign(group, { x: other.x, z: other.z });
      group.items = [...other.items, ...group.items];
      groups.splice(i, 1);
      i = 0;
    }
    groups.push(group);
  }
  return groups;
}

/** 岛的外沿：挨着没加载的那些边，连成横线和竖线，单位是方块。 / The outline of the loaded chunks. */
export type Edge = readonly [x: number, z: number, length: number, down: boolean];
export function outline(cells: readonly { x: number; z: number; chunks: number }[]): Edge[] {
  const loaded = new Set<string>();
  const list: [number, number][] = [];
  for (const cell of cells) {
    for (let bit = 0; bit < 16; bit += 1) {
      if (!(cell.chunks & (1 << bit))) continue;
      const x = cell.x / 16 + (bit % 4);
      const z = cell.z / 16 + (bit >> 2);
      loaded.add(`${x},${z}`);
      list.push([x, z]);
    }
  }
  const across: [line: number, at: number][] = [];
  const down: [line: number, at: number][] = [];
  for (const [x, z] of list) {
    if (!loaded.has(`${x},${z - 1}`)) across.push([z, x]);
    if (!loaded.has(`${x},${z + 1}`)) across.push([z + 1, x]);
    if (!loaded.has(`${x - 1},${z}`)) down.push([x, z]);
    if (!loaded.has(`${x + 1},${z}`)) down.push([x + 1, z]);
  }
  const join = (edges: [number, number][], vertical: boolean) => {
    edges.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    const joined: Edge[] = [];
    for (let i = 0; i < edges.length;) {
      const [line, from] = edges[i];
      let to = from + 1;
      i += 1;
      while (i < edges.length && edges[i][0] === line && edges[i][1] <= to) {
        to = edges[i][1] + 1;
        i += 1;
      }
      joined.push(vertical ? [line * 16, from * 16, (to - from) * 16, true] : [from * 16, line * 16, (to - from) * 16, false]);
    }
    return joined;
  };
  return [...join(across, false), ...join(down, true)];
}
