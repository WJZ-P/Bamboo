// 生成 App 图标的源图：把 `src/art/pixels.ts` 里那张 16×16 的竹子标志放大 64 倍，
// 写成 1024×1024 的 PNG。不依赖任何包，PNG 是手写的最小编码。
//
//   node scripts/make-icon.mjs            # 写到 src-tauri/icons/icon-source.png
//   corepack pnpm tauri icon src-tauri/icons/icon-source.png
//
// `tauri icon` 会多生成一批别的平台用的图，只留 tauri.conf.json 里列的那几张和 icon.png。
//
// Build the app icon source: the 16×16 bamboo mark scaled 64× into a 1024×1024 PNG,
// written with a minimal hand-rolled encoder and no dependencies.
import { writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

import { ITEMS, PALETTE } from "../src/art/pixels.ts";

const ART = ITEMS.bamboo;
const SCALE = 64;
const size = ART.length * SCALE;

const pixels = Buffer.alloc(size * size * 4);
ART.forEach((row, artY) => {
  [...row].forEach((char, artX) => {
    if (char === ".") {
      return;
    }
    const color = Number.parseInt(PALETTE[char].slice(1), 16);
    for (let y = artY * SCALE; y < (artY + 1) * SCALE; y += 1) {
      for (let x = artX * SCALE; x < (artX + 1) * SCALE; x += 1) {
        const offset = (x + y * size) * 4;
        pixels[offset] = (color >> 16) & 255;
        pixels[offset + 1] = (color >> 8) & 255;
        pixels[offset + 2] = color & 255;
        pixels[offset + 3] = 255;
      }
    }
  });
});

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(body));
  return Buffer.concat([length, body, checksum]);
}

const header = Buffer.alloc(13);
header.writeUInt32BE(size, 0);
header.writeUInt32BE(size, 4);
header.set([8, 6, 0, 0, 0], 8); // 8 位、RGBA、不隔行

// 每行前面一个滤波字节 0。
const raw = Buffer.alloc((size * 4 + 1) * size);
for (let y = 0; y < size; y += 1) {
  pixels.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
}

const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk("IHDR", header),
  chunk("IDAT", deflateSync(raw, { level: 9 })),
  chunk("IEND", Buffer.alloc(0)),
]);

const target = resolve(dirname(fileURLToPath(import.meta.url)), "../src-tauri/icons/icon-source.png");
writeFileSync(target, png);
console.log(`${target}  ${size}×${size}  ${png.length} 字节`);
