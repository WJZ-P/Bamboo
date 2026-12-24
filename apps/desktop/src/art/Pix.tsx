import { memo } from "react";

import { grassBlockIcon } from "./blockIcon";
import { GLYPHS, type GlyphName, HEAD, type ItemName as Icon, ITEMS, PALETTE } from "./pixels";
import { INK, THINGS } from "./things";

/** 一套图里有的都能用：界面图标和方块世界里的东西。 */
type ItemName = Icon | keyof typeof THINGS;

/** 一段横着连在一起的同色像素：[x, y, 宽, 颜色]。 */
type Run = readonly [x: number, y: number, width: number, color: string];

interface Sprite {
  width: number;
  height: number;
  runs: readonly Run[];
}

/** 把字符画变成一组矩形，同一行相邻的同色像素并成一条。 */
function toSprite(rows: readonly string[], name: string, palette: Record<string, string>): Sprite {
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
        const color = char === "#" ? "currentColor" : palette[char];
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

function spriteOf(key: string, rows: readonly string[], palette = PALETTE) {
  let sprite = cache.get(key);
  if (!sprite) {
    sprite = toSprite(rows, key, palette);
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

/** 一个彩色的物品图标。 */
export const Item = memo(function Item({ name, scale = 2, className }: ItemProps) {
  if (name === "head") {
    return <Svg sprite={spriteOf("head", HEAD)} scale={scale * 2} className={className} />;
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
  const sprite = name in THINGS
    ? spriteOf(`thing:${name}`, THINGS[name as keyof typeof THINGS], INK)
    : spriteOf(`item:${name}`, ITEMS[name as Icon]);
  return <Svg sprite={sprite} scale={scale} className={className} />;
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
