import {
  grass_block_side as side,
  grass_block_side_overlay as fringe,
  grass_block_top as top,
} from "../../../../tools/pages/terrain.generated.json";
import { blockTexture } from "./blockTexture";

// 与网站共用仓库内的 16×16 原版贴图。只给灰度草叶染色，泥土保留原色。
function texture(face: typeof top) {
  const pixel = blockTexture(face);
  return (u: number, v: number) => {
    const x = Math.min(15, Math.floor(u * 16));
    const y = Math.min(15, Math.floor(v * 16));
    return pixel(x, y);
  };
}

const grassTop = texture(top);
const grassEdge = texture(fringe);
const dirtSide = texture(side);
const cache = new Map<number, string>();

/** 逐像素反投影到三个面，避免三张贴图直接拼接时在棱线处露缝。 */
export function grassBlockIcon(size: number): string {
  const cached = cache.get(size);
  if (cached) return cached;

  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const ctx = canvas.getContext("2d");
  if (!ctx) return "";
  const image = ctx.createImageData(size, size);
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const dx = (x + 0.5) / size - 0.5;
      const dy = (y + 0.5) / size;
      const edge = Math.abs(dx) / 2;
      if (dy < edge || dy >= 1 - edge) continue;
      const onTop = dy < 0.5 - edge;
      const u = dx < 0 ? 1 + 2 * dx : 2 * dx;
      const v = 2 * (dy - 0.5 + edge);
      const leaf = onTop ? grassTop(2 * dy + dx, 2 * dy - dx) : grassEdge(u, v);
      const tinted = (leaf & 255) !== 0;
      const rgba = tinted ? leaf : dirtSide(u, v);
      const light = onTop ? 1 : dx < 0 ? 0.82 : 0.62;
      const i = (y * size + x) * 4;
      image.data[i] = (rgba >>> 24) * light * (tinted ? 0.78 : 1);
      image.data[i + 1] = ((rgba >>> 16) & 255) * light * (tinted ? 1.08 : 1);
      image.data[i + 2] = ((rgba >>> 8) & 255) * light * (tinted ? 0.49 : 1);
      image.data[i + 3] = 255;
    }
  }
  ctx.putImageData(image, 0, 0);
  const url = canvas.toDataURL();
  cache.set(size, url);
  return url;
}
