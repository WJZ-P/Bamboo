// 像素字体只留界面写得到的字。整份 701 KB、三万七千多个字形，界面上写的只有一千多个；开发和构建时扫一遍源码
// 现切，几十 KB。玩家打的字、服主起的名字里有别的字时，浏览器才去取整份的（theme/base.css）。只用 Node 自带的
// 东西，不用装字体工具。只认这一份字体的构造，换了别的会直接报错，不会悄悄切坏。
//
// Cuts the pixel font down to the characters the sources write: tens of KB instead of 701. Anything people
// type beyond that makes the browser fetch the full file. Runs on every build with nothing but Node, and
// knows just this one font, so a different one fails loudly.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { brotliCompressSync, brotliDecompressSync, constants } from "node:zlib";

const FULL = "src/assets/fonts/fusion-pixel-12px-proportional-zh_hans.otf.woff2";
const CUT = "src/assets/fonts/pixel.woff2";

/** WOFF2 里常见表的编号，只列这份字体用得到的。 / Table numbers from the WOFF2 spec. */
const TAGS = {
  cmap: 0, head: 1, hhea: 2, hmtx: 3, maxp: 4, name: 5, "OS/2": 6, post: 7, "CFF ": 13, vhea: 23, vmtx: 24, GPOS: 27,
  GSUB: 28,
};
const NAMES = Object.fromEntries(Object.entries(TAGS).map(([tag, number]) => [number, tag]));

// ---------------------------------------------------------------- 读写字节

const u16 = (...values) => {
  const out = Buffer.alloc(values.length * 2);
  values.forEach((value, index) => out.writeUInt16BE(value & 0xffff, index * 2));
  return out;
};
const u32 = (value) => {
  const out = Buffer.alloc(4);
  out.writeUInt32BE(value);
  return out;
};

/** WOFF2 的变长整数。 */
function base128(value) {
  const bytes = [value & 127];
  for (let rest = value >>> 7; rest; rest >>>= 7) bytes.unshift((rest & 127) | 128);
  return Buffer.from(bytes);
}

/** 解开 WOFF2，得到每张表。 */
function readTables(file) {
  assert.equal(file.toString("latin1", 0, 8), "wOF2OTTO", "像素字体应该是 CFF 的 WOFF2");
  let at = 48;
  const number = () => {
    let value = 0;
    for (;;) {
      const byte = file[at++];
      value = value * 128 + (byte & 127);
      if (byte < 128) return value;
    }
  };
  const sizes = [];
  for (let left = file.readUInt16BE(12); left; left--) {
    const flags = file[at++];
    assert.ok(flags < 63 && NAMES[flags], `不认得的字体表 ${flags}`);
    sizes.push([NAMES[flags], number()]);
  }
  const data = brotliDecompressSync(file.subarray(at, at + file.readUInt32BE(20)));
  const tables = {};
  let from = 0;
  for (const [tag, size] of sizes) {
    tables[tag] = data.subarray(from, from + size);
    from += size;
  }
  return tables;
}

function writeWoff2(tables) {
  const list = Object.entries(tables).sort(([a], [b]) => (a < b ? -1 : 1));
  const directory = Buffer.concat(list.map(([tag, data]) => Buffer.concat([Buffer.from([TAGS[tag]]), base128(data.length)])));
  const body = brotliCompressSync(Buffer.concat(list.map(([, data]) => data)), {
    params: {
      [constants.BROTLI_PARAM_MODE]: constants.BROTLI_MODE_FONT,
      [constants.BROTLI_PARAM_QUALITY]: 11,
      [constants.BROTLI_PARAM_LGWIN]: 24,
    },
  });
  const plain = list.reduce((sum, [, data]) => sum + Math.ceil(data.length / 4) * 4, 12 + 16 * list.length);
  const pad = Buffer.alloc((4 - ((48 + directory.length + body.length) % 4)) % 4);
  const header = Buffer.alloc(48);
  header.write("wOF2OTTO", "latin1");
  header.writeUInt32BE(48 + directory.length + body.length + pad.length, 8);
  header.writeUInt16BE(list.length, 12);
  header.writeUInt32BE(plain, 16);
  header.writeUInt32BE(body.length, 20);
  header.writeUInt16BE(1, 24);
  return Buffer.concat([header, directory, body, pad]);
}

// ---------------------------------------------------------------- CFF：字形

function readIndex(data, at) {
  const count = data.readUInt16BE(at);
  if (count === 0) return { items: [], end: at + 2 };
  const size = data[at + 2];
  const offset = (index) => data.readUIntBE(at + 3 + index * size, size);
  const base = at + 2 + (count + 1) * size;
  return {
    items: Array.from({ length: count }, (_, index) => data.subarray(base + offset(index), base + offset(index + 1))),
    end: base + offset(count),
  };
}

function writeIndex(items) {
  if (items.length === 0) return u16(0);
  const offsets = Buffer.alloc((items.length + 1) * 4);
  let at = 1;
  items.forEach((item, index) => {
    offsets.writeUInt32BE(at, index * 4);
    at += item.length;
  });
  offsets.writeUInt32BE(at, items.length * 4);
  return Buffer.concat([u16(items.length), Buffer.from([4]), offsets, ...items]);
}

/** 顶层字典拆成一条一条：运算符 → 它前面那串操作数的原样字节。 */
function readDict(data) {
  const entries = new Map();
  let start = 0;
  for (let at = 0; at < data.length; ) {
    const byte = data[at];
    if (byte <= 21) {
      const size = byte === 12 ? 2 : 1;
      entries.set(byte === 12 ? 1200 + data[at + 1] : byte, data.subarray(start, at));
      at += size;
      start = at;
    } else if (byte === 30) {
      do at++;
      while ((data[at] & 15) !== 15 && data[at] >> 4 !== 15);
      at++;
    } else {
      at += byte === 28 ? 3 : byte === 29 ? 5 : byte >= 247 ? 2 : 1;
    }
  }
  return entries;
}

const integer = (value) => Buffer.concat([Buffer.from([29]), u32(value)]);
const operand = (bytes) => (bytes[0] === 29 ? bytes.readInt32BE(1) : bytes[0] === 28 ? bytes.readInt16BE(1) : bytes[0] - 139);

function readGlyphs(cff) {
  const names = readIndex(cff, cff[2]);
  const top = readIndex(cff, names.end);
  const strings = readIndex(cff, top.end);
  const shared = readIndex(cff, strings.end);
  assert.equal(shared.items.length, 0, "这份像素字体原本没有共用的子程序");
  const dict = readDict(top.items[0]);
  assert.ok(!dict.has(1230) && !dict.has(1236), "像素字体不该是按 CID 编的");
  return { matrix: dict.get(1207), box: dict.get(5), shapes: readIndex(cff, operand(dict.get(17))).items };
}

function writeGlyphs({ matrix, box }, shapes, names) {
  const top = (charset, glyphs, end) =>
    Buffer.concat([
      matrix, Buffer.from([12, 7]), box, Buffer.from([5]), integer(charset), Buffer.from([15]), integer(glyphs),
      Buffer.from([17]), integer(0), integer(end), Buffer.from([18]),
    ]);
  const front = (dict) =>
    Buffer.concat([Buffer.from([1, 0, 4, 4]), writeIndex([Buffer.from("Pixel")]), writeIndex([dict]), writeIndex(names), writeIndex([])]);
  // 字典里的数一律写成五个字节，先量一遍长度，再把真的位置填进去。 / Fixed-size numbers, so measure first.
  const at = front(top(0, 0, 0)).length;
  // 头一个字形没有名字；391 之前是标准里已经有的。 / 391 standard names come before our own.
  const charset = Buffer.concat([Buffer.from([2]), u16(391, names.length - 1)]);
  const glyphs = writeIndex(shapes);
  return Buffer.concat([front(top(at, at + charset.length, at + charset.length + glyphs.length)), charset, glyphs]);
}

// ---------------------------------------------------------------- 别的表

/** 码位 → 字形。只看 4 号格式：界面用不到基本平面以外的字。 */
function readCmap(cmap) {
  const at = Array.from({ length: cmap.readUInt16BE(2) }, (_, index) => cmap.readUInt32BE(8 + index * 8))
    .find((from) => cmap.readUInt16BE(from) === 4);
  assert.ok(at, "像素字体里没有 4 号格式的对照表");
  const width = cmap.readUInt16BE(at + 6);
  const [ends, starts, deltas, ranges] = [14, 16 + width, 16 + width * 2, 16 + width * 3].map((offset) => at + offset);
  const map = new Map();
  for (let run = 0; run < width; run += 2) {
    const range = cmap.readUInt16BE(ranges + run);
    const first = cmap.readUInt16BE(starts + run);
    for (let code = first; code <= cmap.readUInt16BE(ends + run) && code < 0xffff; code++) {
      const raw = range ? cmap.readUInt16BE(ranges + run + range + (code - first) * 2) : code;
      if (range === 0 || raw) map.set(code, (raw + cmap.readUInt16BE(deltas + run)) & 0xffff);
    }
  }
  return map;
}

/** 4 号格式，每个浏览器都认。字形按码位排，所以每段的差值不变。 */
function writeCmap(codes) {
  const runs = [];
  codes.forEach((code, index) => {
    const last = runs.at(-1);
    if (last && last.end === code - 1) last.end = code;
    else runs.push({ start: code, end: code, delta: index + 1 - code });
  });
  runs.push({ start: 0xffff, end: 0xffff, delta: 1 });
  const power = Math.floor(Math.log2(runs.length));
  const body = Buffer.concat([
    u16(0, runs.length * 2, 2 << power, power, runs.length * 2 - (2 << power)),
    u16(...runs.map((run) => run.end)), u16(0), u16(...runs.map((run) => run.start)), u16(...runs.map((run) => run.delta)),
    u16(...runs.map(() => 0)),
  ]);
  return Buffer.concat([u16(0, 1, 3, 1), u32(12), u16(4, body.length + 4), body]);
}

/** 字距：原字体只有「左 + 右」成对的一种，值全是收紧一个像素。 */
function readKerning(gpos) {
  const lookups = gpos.readUInt16BE(8);
  assert.equal(gpos.readUInt16BE(lookups), 1);
  const lookup = lookups + gpos.readUInt16BE(lookups + 2);
  const pairs = lookup + gpos.readUInt16BE(lookup + 6);
  assert.deepEqual([gpos.readUInt16BE(lookup), gpos.readUInt16BE(pairs), gpos.readUInt16BE(pairs + 4)], [2, 1, 4]);
  const table = pairs + gpos.readUInt16BE(pairs + 2);
  const left = [];
  if (gpos.readUInt16BE(table) === 1) {
    for (let index = 0; index < gpos.readUInt16BE(table + 2); index++) left.push(gpos.readUInt16BE(table + 4 + index * 2));
  } else {
    for (let index = 0; index < gpos.readUInt16BE(table + 2); index++) {
      const range = table + 4 + index * 6;
      for (let glyph = gpos.readUInt16BE(range); glyph <= gpos.readUInt16BE(range + 2); glyph++) left.push(glyph);
    }
  }
  return new Map(
    left.map((glyph, index) => {
      const set = pairs + gpos.readUInt16BE(pairs + 10 + index * 2);
      const right = Array.from({ length: gpos.readUInt16BE(set) }, (_, at) => [
        gpos.readUInt16BE(set + 2 + at * 4),
        gpos.readInt16BE(set + 4 + at * 4),
      ]);
      return [glyph, right];
    }),
  );
}

function writeKerning(kerning, renumber) {
  const sets = [];
  for (const [left, right] of kerning) {
    const kept = right.flatMap(([glyph, value]) => (renumber.has(glyph) ? [[renumber.get(glyph), value]] : []));
    if (renumber.has(left) && kept.length) sets.push([renumber.get(left), kept.sort((a, b) => a[0] - b[0])]);
  }
  if (sets.length === 0) return null;
  sets.sort((a, b) => a[0] - b[0]);
  const coverage = u16(1, sets.length, ...sets.map(([glyph]) => glyph));
  const bodies = sets.map(([, right]) => u16(right.length, ...right.flat()));
  let at = 10 + sets.length * 2 + coverage.length;
  const offsets = bodies.map((body) => {
    const own = at;
    at += body.length;
    return own;
  });
  const pairs = Buffer.concat([u16(1, 10 + sets.length * 2, 4, 0, sets.length, ...offsets), coverage, ...bodies]);
  const features = (tag) => Buffer.concat([u16(1), Buffer.from(tag), u16(8, 0, 1, 0)]);
  const scripts = Buffer.concat([u16(1), Buffer.from("DFLT"), u16(8, 4, 0, 0, 0xffff, 1, 0)]);
  const kern = features("kern");
  return Buffer.concat([
    u16(1, 0, 10, 10 + scripts.length, 10 + scripts.length + kern.length), scripts, kern, u16(1, 4), u16(2, 0, 1, 8), pairs,
  ]);
}

/**
 * 两个数字中间的冒号抬高一格（21:05）。这张表只有一条规则，位置都是死的，换掉里面的字形编号就行。
 *
 * One rule: a colon between digits sits a pixel higher. Same bytes, new glyph numbers.
 */
function rewriteColon(gsub, renumber, digit, colon) {
  assert.equal(gsub.length, 108, "字体里抬高冒号的那条规则变了");
  const out = Buffer.from(gsub);
  assert.deepEqual([out.readUInt16BE(82), out.readUInt16BE(84), out.readUInt16BE(106)], [digit, digit + 9, colon]);
  out.writeUInt16BE(renumber.get(digit), 82);
  out.writeUInt16BE(renumber.get(digit + 9), 84);
  out.writeUInt16BE((renumber.get(raised(gsub, colon)) - renumber.get(colon)) & 0xffff, 100);
  out.writeUInt16BE(renumber.get(colon), 106);
  return out;
}

/** 抬高的那个冒号是哪个字形。 */
const raised = (gsub, colon) => (colon + gsub.readUInt16BE(100)) & 0xffff;

function writeName() {
  const entries = [
    [0, "Copyright (c) 2022, TakWolf (https://takwolf.com)"],
    [1, "Pixel"],
    [2, "Regular"],
    [4, "Pixel, cut from Fusion Pixel 12px"],
    [6, "Pixel-Regular"],
    [13, "This Font Software is licensed under the SIL Open Font License, Version 1.1"],
    [14, "https://openfontlicense.org"],
  ].map(([id, text]) => [id, Buffer.from(text, "utf16le").swap16()]);
  let at = 0;
  const records = entries.map(([id, text]) => {
    const record = u16(3, 1, 1033, id, text.length, at);
    at += text.length;
    return record;
  });
  return Buffer.concat([u16(0, entries.length, 6 + entries.length * 12), ...records, ...entries.map(([, text]) => text)]);
}

// ---------------------------------------------------------------- 切

/** 从整份字体里只留下 `text` 里的字。`missing` 是字体里本来就没有的。 */
export function cutFont(file, text) {
  const tables = readTables(file);
  const map = readCmap(tables.cmap);
  const wanted = [...new Set([...text].map((char) => char.codePointAt(0)))].sort((a, b) => a - b);
  const codes = wanted.filter((code) => map.has(code));
  const colon = map.get(58);
  const kept = [0, ...codes.map((code) => map.get(code)), raised(tables.GSUB, colon)];
  const renumber = new Map(kept.map((glyph, index) => [glyph, index]));

  const glyphs = readGlyphs(tables["CFF "]);
  const names = kept.slice(1).map((_, index) => Buffer.from(index < codes.length ? `u${codes[index].toString(16)}` : "colon.up"));
  const hmtx = Buffer.concat(kept.map((glyph) => tables.hmtx.subarray(glyph * 4, glyph * 4 + 4)));
  const hhea = Buffer.from(tables.hhea);
  assert.equal(hhea.readUInt16BE(34), tables.maxp.readUInt16BE(4), "每个字形都该有自己的宽度");
  hhea.writeUInt16BE(kept.length, 34);
  const maxp = Buffer.from(tables.maxp);
  maxp.writeUInt16BE(kept.length, 4);
  const os2 = Buffer.from(tables["OS/2"]);
  os2.writeUInt16BE(codes[0], 64);
  os2.writeUInt16BE(codes.at(-1), 66);
  const gpos = writeKerning(readKerning(tables.GPOS), renumber);
  const font = writeWoff2({
    "CFF ": writeGlyphs(glyphs, kept.map((glyph) => glyphs.shapes[glyph]), names),
    ...(gpos && { GPOS: gpos }),
    GSUB: rewriteColon(tables.GSUB, renumber, map.get(48), colon),
    "OS/2": os2, cmap: writeCmap(codes), head: Buffer.from(tables.head), hhea, hmtx, maxp, name: writeName(), post: tables.post,
  });
  return { font, codes, missing: wanted.filter((code) => !map.has(code)).map((code) => String.fromCodePoint(code)) };
}

/** 每个字画成什么样、占多宽，核对切出来的和原来的一样时用。 / For checking a cut against the original. */
export function describe(file) {
  const tables = readTables(file);
  const { shapes } = readGlyphs(tables["CFF "]);
  return new Map(
    [...readCmap(tables.cmap)].map(([code, glyph]) => [
      String.fromCodePoint(code),
      `${tables.hmtx.readUInt16BE(glyph * 4)} ${shapes[glyph].toString("hex")}`,
    ]),
  );
}

/**
 * 要留哪些字：看得见的 ASCII 全留，加上源码里注释以外的每一个字。
 *
 * All printable ASCII plus every other character in the sources outside comments.
 */
export function pixelText(sources) {
  const ascii = Array.from({ length: 95 }, (_, index) => String.fromCharCode(32 + index)).join("");
  // Intl 自己写出来的字，源码里没有。 / Written by Intl, not by us.
  const found = new Set("年月日");
  for (const source of sources) {
    const code = source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(?<!:)\/\/.*$/gm, "");
    for (const char of code) if (char > "\x7f") found.add(char);
  }
  return ascii + [...found].sort().join("");
}

/** 会写到界面上的源码：前端（假数据除外），和桌面后端里给人看的句子。 */
export function pixelSources(root) {
  const read = (folder, kind) =>
    readdirSync(join(root, folder), { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile() && kind.test(entry.name))
      .map((entry) => join(entry.parentPath, entry.name))
      .filter((path) => !path.includes(join("src", "mock")))
      .map((path) => readFileSync(path, "utf8"));
  return [...read("src", /\.tsx?$/), ...read("src-tauri/src", /\.rs$/)];
}

/** 放进 `vite.config.ts`：开始构建、界面上多了新字的时候重新切一份。 */
export function pixelFont() {
  let root = process.cwd();
  let text = "";
  const cut = () => {
    const next = pixelText(pixelSources(root));
    if (next === text) return false;
    text = next;
    const { font } = cutFont(readFileSync(join(root, FULL)), text);
    const file = join(root, CUT);
    if (existsSync(file) && readFileSync(file).equals(font)) return false;
    writeFileSync(file, font);
    return true;
  };
  return {
    name: "pixel-font",
    configResolved(config) {
      root = config.root;
      cut();
    },
    configureServer(server) {
      let timer;
      server.watcher.on("change", (file) => {
        if (!/\.(tsx?|rs)$/.test(file)) return;
        clearTimeout(timer);
        timer = setTimeout(() => {
          try {
            if (cut()) server.ws.send({ type: "full-reload" });
          } catch (reason) {
            server.config.logger.error(String(reason));
          }
        }, 200);
      });
    },
  };
}
