/**
 * 自己折行：量好每个字多宽，把一条日志切成几个一样高的视觉行。这样整个列表就是最简单的定高列表，几万行也
 * 只画看得见的几十行，跟着最新的走时不会抖。
 *
 * Wraps text itself from measured character widths into rows of one height, so the log is a plain
 * fixed-row list: tens of thousands of lines cost what a screenful does, and following never shakes.
 */
let pen: CanvasRenderingContext2D | null = null;
let font = "";
/** 常用的字直接按编码查，表情这类占两个编码的另放。 / Common characters by code, the rest in a map. */
let widths = new Float32Array(0x10000);
let rare = new Map<string, number>();

/** 照这个盒子的字来量。字体换了、刚到了，量过的都作废。 / Measure with this box's font from now on. */
export function setFont(box: Element, again = false) {
  // 整串的 `font` 有时是空的，自己拼。 / The `font` shorthand may serialise to nothing.
  const { fontSize, fontFamily } = getComputedStyle(box);
  const next = `400 ${fontSize} ${fontFamily}`;
  if (next === font && !again) return;
  font = next;
  pen ??= document.createElement("canvas").getContext("2d");
  if (pen) {
    pen.font = font;
    pen.fontKerning = "none";
  }
  widths = new Float32Array(0x10000);
  rare = new Map();
}

const measure = (char: string) => Math.max(0.01, pen ? pen.measureText(char === "\t" ? "    " : char).width : 8);

/** 每行在这条里的起止，两个一组。 / Start and end of each row, in pairs. */
export type Cut = readonly number[];

export function wrap(text: string, width: number): Cut {
  const cuts: number[] = [];
  let start = 0;
  let wide = 0;
  let space = -1;
  let at = 0;
  while (at < text.length) {
    const code = text.charCodeAt(at);
    if (code === 10) {
      cuts.push(start, at);
      at += 1;
      start = at;
      wide = 0;
      space = -1;
      continue;
    }
    let size = 1;
    let step: number;
    if (code >= 0xd800 && code < 0xdc00) {
      const char = String.fromCodePoint(text.codePointAt(at)!);
      size = char.length;
      step = rare.get(char) ?? 0;
      if (!step) rare.set(char, (step = measure(char)));
    } else {
      step = widths[code];
      if (!step) widths[code] = step = measure(text[at]);
    }
    if (wide + step > width && at > start) {
      // 汉字哪里都能断；拉丁字母二十几个以内有空格就在空格后面断。 / Han breaks anywhere, words after a space.
      const cut = code < 0x2e80 && space >= start && at - space < 28 ? space + 1 : at;
      cuts.push(start, cut);
      start = cut;
      at = cut;
      wide = 0;
      space = -1;
      continue;
    }
    if (code === 32) space = at;
    wide += step;
    at += size;
  }
  cuts.push(start, text.length);
  return cuts;
}

/** 有序的编号里第一个不小于 `id` 的在哪。 / The first index whose id is not below `id`. */
export function firstFrom(lines: readonly { id: number }[], id: number) {
  let low = 0;
  let high = lines.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (lines[middle].id < id) low = middle + 1;
    else high = middle;
  }
  return low;
}
