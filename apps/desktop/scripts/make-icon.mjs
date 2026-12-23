// node scripts/make-icon.mjs：从标题栏像素图生成各平台图标，最近邻取样，不混色。
// Generate PNG, ICO and ICNS directly from the title bar sprite without smoothing.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

import { ITEMS, PALETTE } from "../src/art/pixels.ts";

const ART = ITEMS.bamboo;

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(body));
  return Buffer.concat([length, body, checksum]);
}

/** `inset` 是四周留的边，`back` 是底色（`#rrggbb`），不给就是透明的。 */
function png(size, inset = 0, back = null) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 6], 8); // 8-bit RGBA
  const stride = 1 + 4 * size; // 每行第一个字节是滤波方式 0。
  const raw = Buffer.alloc(stride * size);
  const sample = (i) => Math.floor(((i - inset + 0.5) * ART.length) / (size - 2 * inset));
  for (let y = 0; y < size; y++) {
    const line = ART[sample(y)];
    for (let x = 0; x < size; x++) {
      const ch = line?.[sample(x)] ?? ".";
      const color = ch === "." ? back : PALETTE[ch];
      if (!color) continue;
      const offset = stride * y + 1 + x * 4;
      raw.writeUIntBE(Number.parseInt(color.slice(1), 16), offset, 3);
      raw[offset + 3] = 255;
    }
  }
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

const images = new Map([16, 24, 32, 48, 64, 128, 256, 512, 1024].map(size => [size, png(size)]));

// ICO 每个目录项指向一张完整 PNG，宽高 256 用 0 表示。
function ico(sizes) {
  const dir = Buffer.alloc(6 + 16 * sizes.length);
  dir.writeUInt16LE(1, 2);
  dir.writeUInt16LE(sizes.length, 4);
  let offset = dir.length;
  for (const [i, size] of sizes.entries()) {
    const entry = 6 + 16 * i;
    dir[entry] = dir[entry + 1] = size % 256;
    dir.writeUInt16LE(1, entry + 4);
    dir.writeUInt16LE(32, entry + 6);
    dir.writeUInt32LE(images.get(size).length, entry + 8);
    dir.writeUInt32LE(offset, entry + 12);
    offset += images.get(size).length;
  }
  return Buffer.concat([dir, ...sizes.map(size => images.get(size))]);
}

// ICNS 用类型标记区分普通和 Retina 尺寸，块长度含 8 字节头。
function icnsBlock(type, body) {
  const header = Buffer.alloc(8);
  header.write(type);
  header.writeUInt32BE(body.length + 8, 4);
  return Buffer.concat([header, body]);
}

const mac = {
  icp4: 16, icp5: 32, icp6: 64, ic07: 128, ic08: 256, ic09: 512,
  ic11: 32, ic12: 64, ic13: 256, ic14: 512, ic10: 1024,
};
const icons = resolve(dirname(fileURLToPath(import.meta.url)), "../src-tauri/icons");
const save = (name, data) => writeFileSync(resolve(icons, name), data);
save("icon-source.png", images.get(1024));
save("icon.png", images.get(512));
save("128x128@2x.png", images.get(256));
save("128x128.png", images.get(128));
save("32x32.png", images.get(32));
save("icon.ico", ico([16, 24, 32, 48, 64, 256]));
save("icon.icns", icnsBlock("icns", Buffer.concat(
  Object.entries(mac).map(([type, size]) => icnsBlock(type, images.get(size))),
)));
save("../../../../assets/icon.png", images.get(256));

// 网页面板装到手机桌面用的。手机会把图标切成圆的或圆角的，所以铺满底色、竹子缩在中间。
// For the web panel on a phone's home screen. Phones cut icons round, so these fill the background
// and keep the bamboo in the middle.
const web = resolve(icons, "../../public");
mkdirSync(web, { recursive: true });
const BACK = "#26262b";
writeFileSync(resolve(web, "icon-192.png"), png(192));
writeFileSync(resolve(web, "icon-512.png"), png(512));
writeFileSync(resolve(web, "icon-maskable.png"), png(512, 96, BACK));
writeFileSync(resolve(web, "apple-touch-icon.png"), png(180, 26, BACK));
