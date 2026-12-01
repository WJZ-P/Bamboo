import { memo } from "react";

import { GLYPHS, type GlyphName, HEAD, ITEMS, type ItemName, PALETTE } from "./pixels";

/** 一段横着连在一起的同色像素：[x, y, 宽, 颜色]。 */
type Run = readonly [x: number, y: number, width: number, color: string];

interface Sprite {
  width: number;
  height: number;
  runs: readonly Run[];
}

/** 把字符画变成一组矩形，同一行相邻的同色像素并成一条。 */
function toSprite(rows: readonly string[], name: string): Sprite {
  const width = rows[0].length;
  const runs: Run[] = [];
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
        runs.push([x, y, end - x, color]);
      }
      x = end;
    }
  });
  return { width, height: rows.length, runs };
}

const cache = new Map<string, Sprite>();

function spriteOf(key: string, rows: readonly string[]) {
  let sprite = cache.get(key);
  if (!sprite) {
    sprite = toSprite(rows, key);
    cache.set(key, sprite);
  }
  return sprite;
}

function Svg({ sprite, scale, className }: { sprite: Sprite; scale: number; className?: string }) {
  return (
    <svg
      className={className}
      width={sprite.width * scale}
      height={sprite.height * scale}
      viewBox={`0 0 ${sprite.width} ${sprite.height}`}
      shapeRendering="crispEdges"
      aria-hidden="true"
      style={{ flex: "none", display: "block" }}
    >
      {sprite.runs.map(([x, y, width, color]) => (
        <rect key={`${x},${y}`} x={x} y={y} width={width} height={1} fill={color} />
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

/** 草方块是等轴测的小立方体，三面的纹理按规则算出来，不用手画。 */
function grassRows() {
  const rows: string[] = [];
  for (let y = 0; y < 16; y += 1) {
    let row = "";
    for (let x = 0; x < 16; x += 1) {
      const edge = x < 8 ? x : 15 - x;
      const top = 3 - Math.floor(edge / 2);
      const bottom = 4 + Math.floor(edge / 2);
      if (y < top || y > bottom + 8) {
        row += ".";
      } else if (y <= bottom) {
        // 顶面：亮绿，零星几点深绿和高光。
        const speck = (x * 7 + y * 13) % 11;
        row += speck === 0 ? "H" : speck === 4 ? "g" : "h";
      } else {
        const depth = y - bottom - 1;
        const left = x < 8;
        const fringe = 1 + ((edge * 5) % 3 === 0 ? 1 : 0);
        if (depth < fringe) {
          row += left ? "g" : "G";
        } else {
          const pebble = (x * 5 + y * 3) % 9 === 0;
          row += left ? (pebble ? "e" : "d") : pebble ? "d" : "D";
        }
      }
    }
    rows.push(row);
  }
  return rows;
}

/** 一个彩色的物品图标。 */
export const Item = memo(function Item({ name, scale = 2, className }: ItemProps) {
  if (name === "head") {
    return <Svg sprite={spriteOf("head", HEAD)} scale={scale * 2} className={className} />;
  }
  if (name === "grass") {
    let sprite = cache.get("grass");
    if (!sprite) {
      sprite = toSprite(grassRows(), "grass");
      cache.set("grass", sprite);
    }
    return <Svg sprite={sprite} scale={scale} className={className} />;
  }
  return <Svg sprite={spriteOf(`item:${name}`, ITEMS[name])} scale={scale} className={className} />;
});

interface GlyphProps {
  name: GlyphName;
  scale?: number;
  className?: string;
}

/** 一个单色小符号，颜色跟着文字走。 */
export const Glyph = memo(function Glyph({ name, scale = 2, className }: GlyphProps) {
  return <Svg sprite={spriteOf(`glyph:${name}`, GLYPHS[name])} scale={scale} className={className} />;
});

export type { GlyphName, ItemName };
