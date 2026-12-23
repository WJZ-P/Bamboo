import { memo } from "react";

import { grassBlockIcon } from "./blockIcon";
import { GLYPHS, type GlyphName, HEAD, ITEMS, type ItemName, PALETTE } from "./pixels";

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
function toArt(rows: readonly string[], name: string): Art {
  const width = rows[0].length;
  const paths = new Map<string, string>();
  rows.forEach((row, y) => {
    if (import.meta.env.DEV && row.length !== width) {
      throw new Error(`像素图 ${name} 第 ${y} 行宽 ${row.length}，应该是 ${width}`);
    }
    let x = 0;
    while (x < row.length) {
      const char = row[x];
      let end = x + 1;
      while (end < row.length && row[end] === char) {
        end += 1;
      }
      if (char !== ".") {
        const color = char === "#" ? "currentColor" : PALETTE[char];
        if (import.meta.env.DEV && !color) {
          throw new Error(`像素图 ${name} 用了调色板里没有的字符 ${char}`);
        }
        paths.set(color, `${paths.get(color) ?? ""}M${x} ${y}h${end - x}v1H${x}z`);
      }
      x = end;
    }
  });
  return { width, height: rows.length, layers: [...paths] };
}

const cache = new Map<string, Art>();

function artOf(name: ItemName | GlyphName | "head") {
  let art = cache.get(name);
  if (!art) {
    const rows = name === "head" ? HEAD : name in ITEMS ? ITEMS[name as ItemName] : GLYPHS[name as GlyphName];
    art = toArt(rows, name);
    cache.set(name, art);
  }
  return art;
}

interface SpriteProps {
  name: ItemName | GlyphName | "head";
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

export type { GlyphName, ItemName };
