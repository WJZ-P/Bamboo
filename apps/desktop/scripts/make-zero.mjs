/**
 * 生成 src/assets/fonts/zero.ttf：只有一个字的字体，一个中间空着的「0」。
 *
 * 像素字体原来的「0」中间有一道斜杠，放到 16px 就糊成一团，和「8」分不清（10 看着像 18）。这一个是自己画的，
 * 宽窄高低和原来的一样；字母 O 比它宽两格，不会混。
 *
 * One hand-drawn glyph: a zero without the slash that made it look like an 8 at body size.
 *
 *     node scripts/make-zero.mjs
 */
import { writeFileSync } from "node:fs";

const DOT = 100;
const EM = 12 * DOT;
const outer = [[0, 1], [0, 8], [1, 8], [1, 9], [4, 9], [4, 8], [5, 8], [5, 1], [4, 1], [4, 0], [1, 0], [1, 1]];
// 笔画往里多出一点点：放到 16px 时才和别的字一样是两个像素粗，12px 和 24px 不受影响。
// A hair thicker inwards, so that at 16px the strokes round to two pixels like every other glyph.
const S = 1.16;
const inner = [[S, S], [5 - S, S], [5 - S, 9 - S], [S, 9 - S]];
const points = [...outer, ...inner];

const u8 = (...values) => Buffer.from(values);
const u16 = (...values) => {
  const out = Buffer.alloc(values.length * 2);
  values.forEach((value, at) => out.writeUInt16BE(value & 0xffff, at * 2));
  return out;
};
const u32 = (...values) => {
  const out = Buffer.alloc(values.length * 4);
  values.forEach((value, at) => out.writeUInt32BE(value >>> 0, at * 4));
  return out;
};
const pad = (data) => Buffer.concat([data, Buffer.alloc((4 - (data.length % 4)) % 4)]);
const steps = (axis) => u16(...points.map((point, at) => Math.round(point[axis] * DOT) - (at ? Math.round(points[at - 1][axis] * DOT) : 0)));

const glyph = pad(Buffer.concat([
  u16(2, 0, 0, 5 * DOT, 9 * DOT), u16(outer.length - 1, points.length - 1), u16(0),
  u8(...points.map(() => 1)), steps(0), steps(1),
]));
const name = (() => {
  const texts = [[1, "Bamboo Zero"], [2, "Regular"], [4, "Bamboo Zero"], [6, "BambooZero"]].map(([id, text]) => [id, Buffer.from(text, "utf16le").swap16()]);
  let at = 0;
  const records = texts.map(([id, text]) => {
    const record = u16(3, 1, 0x409, id, text.length, at);
    at += text.length;
    return record;
  });
  return Buffer.concat([u16(0, texts.length, 6 + texts.length * 12), ...records, ...texts.map(([, text]) => text)]);
})();
const map = Buffer.concat([u16(4, 32, 0, 4, 4, 1, 0), u16(0x30, 0xffff), u16(0), u16(0x30, 0xffff), u16(1 - 0x30, 1), u16(0, 0)]);
const tables = {
  "OS/2": Buffer.concat([
    u16(4, 6 * DOT, 400, 5, 0), u16(650, 700, 0, 140, 650, 700, 0, 480, 60, 300), u16(0), Buffer.alloc(10), u32(1, 0, 0, 0),
    Buffer.from("WJZP"), u16(0x40, 0x30, 0x30), u16(13 * DOT, -3 * DOT, 0, 13 * DOT, 3 * DOT), u32(1, 0), u16(6 * DOT, 9 * DOT, 0, 0x20, 1),
  ]),
  cmap: Buffer.concat([u16(0, 1, 3, 1), u32(12), map]),
  glyf: glyph,
  head: Buffer.concat([u32(0x10000, 0x10000, 0, 0x5f0f3cf5), u16(3, EM), Buffer.alloc(16), u16(0, 0, 5 * DOT, 9 * DOT, 0, 12, 2, 0, 0)]),
  hhea: Buffer.concat([u32(0x10000), u16(13 * DOT, -3 * DOT, 0, 6 * DOT, 0, DOT, 5 * DOT, 1, 0, 0, 0, 0, 0, 0, 0, 2)]),
  hmtx: u16(6 * DOT, 0, 6 * DOT, 0),
  loca: u16(0, 0, glyph.length / 2),
  maxp: Buffer.concat([u32(0x10000), u16(2, points.length, 2, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0)]),
  name,
  post: u32(0x30000, 0, 0, 0, 0, 0, 0, 0),
};

const sum = (data) => {
  let total = 0;
  for (let at = 0; at < data.length; at += 4) total = (total + data.readUInt32BE(at)) >>> 0;
  return total;
};
const tags = Object.keys(tables);
let offset = 12 + tags.length * 16;
const entries = tags.map((tag) => {
  const data = pad(tables[tag]);
  const entry = Buffer.concat([Buffer.from(tag), u32(sum(data), offset, tables[tag].length)]);
  offset += data.length;
  return entry;
});
const font = Buffer.concat([u32(0x10000), u16(tags.length, 128, 3, tags.length * 16 - 128), ...entries, ...tags.map((tag) => pad(tables[tag]))]);
const head = 12 + tags.length * 16 + tags.slice(0, tags.indexOf("head")).reduce((total, tag) => total + pad(tables[tag]).length, 0);
font.writeUInt32BE((0xb1b0afba - sum(font)) >>> 0, head + 8);
writeFileSync(new URL("../src/assets/fonts/zero.ttf", import.meta.url), font);
console.log(`zero.ttf ${font.length} bytes`);
