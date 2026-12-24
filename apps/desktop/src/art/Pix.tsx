import { memo } from "react";

import { grassBlockIcon } from "./blockIcon";
import { GLYPHS, type GlyphName, HEAD, ITEMS, type ItemName, PALETTE } from "./pixels";
import { INK, type ThingName, THINGS } from "./things";

/** 一种颜色的全部像素，合成一条路径。 / Every pixel of one colour as a single path. */
type Layer = readonly [color: string, path: string];

interface Art {
  width: number;
  height: number;
  layers: readonly Layer[];
}

/**
 * 把字符画变成几条路径，每种颜色一条，同一行连着的像素并成一个横条。每个横条各画一个 `<rect>` 的话，
 * 一个图标平均 34 个，能占到整页节点的七八成；合起来平均不到 3 条。
 *
 * Turns rows of characters into one path per colour. One `<rect>` per run averaged 34 per icon and
 * made icons most of the page's nodes; paths average fewer than three.
 */
function toArt(rows: readonly string[], name: string, palette: Record<string, string>): Art {
  const width = rows[0].length;
  const paths = new Map<string, string>();
  rows.forEach((row, y) => {
    if (import.meta.env.DEV && row.length !== width) {
      throw new Error(`Row ${y} of the pixel art "${name}" is ${row.length} wide, not ${width}`);
    }
    let x = 0;
    while (x < row.length) {
      const char = row[x];
      let end = x + 1;
      while (end < row.length && row[end] === char) {
        end += 1;
      }
      if (char !== ".") {
        const color = char === "#" ? "currentColor" : palette[char];
        if (import.meta.env.DEV && !color) {
          throw new Error(`The pixel art "${name}" uses "${char}", which is not in the palette`);
        }
        paths.set(color, `${paths.get(color) ?? ""}M${x} ${y}h${end - x}v1H${x}z`);
      }
      x = end;
    }
  });
  return { width, height: rows.length, layers: [...paths] };
}

const cache = new Map<string, Art>();

/** 画得出来的全部名字，草方块除外：它是三面拼出来的图片。 */
export type SpriteName = ItemName | GlyphName | ThingName | "head";

function artOf(name: SpriteName) {
  let art = cache.get(name);
  if (!art) {
    const thing = name in THINGS;
    const rows = thing ? THINGS[name as ThingName]
      : name === "head" ? HEAD : name in ITEMS ? ITEMS[name as ItemName] : GLYPHS[name as GlyphName];
    art = toArt(rows, name, thing ? INK : PALETTE);
    cache.set(name, art);
  }
  return art;
}

interface SpriteProps {
  name: SpriteName;
  /** 一格多大，可以是算式。 / The size of one art pixel, any CSS length. */
  size: string;
  className?: string;
}

export function Sprite({ name, size, className }: SpriteProps) {
  const { width, height, layers } = artOf(name);
  return (
    <svg
      className={className}
      viewBox={`0 0 ${width} ${height}`}
      shapeRendering="crispEdges"
      aria-hidden="true"
      style={{ flex: "none", display: "block", width: `calc(${size} * ${width})`, height: `calc(${size} * ${height})` }}
    >
      {layers.map(([color, path]) => (
        <path key={color} fill={color} d={path} />
      ))}
    </svg>
  );
}

/** 单色符号做成蒙版，画在没法放元素的地方：勾选框里的勾。 / A glyph as a CSS mask. */
export function glyphMask(name: GlyphName) {
  const { width, height, layers } = artOf(name);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${width} ${height}" shape-rendering="crispEdges"><path d="${layers[0][1]}"/></svg>`;
  return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
}

interface ItemProps {
  name: ItemName | "head" | "grass";
  /** 一个美术像素放大成几个 CSS 像素，缺省 2。 */
  scale?: number;
  className?: string;
}

/** 一个彩色的物品图标。 */
export const Item = memo(function Item({ name, scale = 2, className }: ItemProps) {
  if (name === "head") {
    return <Sprite name="head" size={`${scale * 2}px`} className={className} />;
  }
  if (name === "grass") {
    const size = 16 * scale;
    return (
      <img
        className={className}
        src={grassBlockIcon(size)}
        width={size}
        height={size}
        alt=""
        draggable={false}
        style={{ flex: "none", display: "block", imageRendering: "pixelated" }}
      />
    );
  }
  return <Sprite name={name} size={`${scale}px`} className={className} />;
});

interface GlyphProps {
  name: GlyphName;
  scale?: number;
  className?: string;
}

/** 一个单色小符号，颜色跟着文字走。 */
export const Glyph = memo(function Glyph({ name, scale = 2, className }: GlyphProps) {
  return <Sprite name={name} size={`${scale}px`} className={className} />;
});

const pictures = new Map<string, string>();

/**
 * 一整排东西合成一张图：十颗心只占一个节点，几百人的名单才滚得动。`rows` 已经拼好，颜色查 `INK`。
 *
 * A whole strip as one picture. Ten hearts cost one node, which is what keeps long lists smooth.
 */
export function pictureOf(key: string, make: () => readonly string[]) {
  let url = pictures.get(key);
  if (url === undefined) {
    const rows = make();
    const canvas = document.createElement("canvas");
    canvas.width = rows[0].length;
    canvas.height = rows.length;
    const pen = canvas.getContext("2d");
    rows.forEach((row, y) =>
      [...row].forEach((char, x) => {
        if (!pen || !INK[char]) return;
        pen.fillStyle = INK[char];
        pen.fillRect(x, y, 1, 1);
      }),
    );
    url = canvas.toDataURL();
    pictures.set(key, url);
  }
  return url;
}

export type { GlyphName, ItemName, ThingName };
