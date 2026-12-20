import { deepslate } from "../../../../tools/pages/terrain.generated.json";
import { stone } from "../../../../tools/pages/textures.generated.json";
import { blockTexture } from "../art/blockTexture";

// 石头和深板岩使用原版纹理，其余界面材质用固定种子生成，统一以 32px 平铺。
const SIZE = 16;

function createRandom(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

type Painter = (x: number, y: number, random: () => number) => string;

function tile(seed: number, paint: Painter) {
  const canvas = document.createElement("canvas");
  canvas.width = SIZE;
  canvas.height = SIZE;
  const context = canvas.getContext("2d");
  if (!context) {
    return "none";
  }
  const random = createRandom(seed);
  for (let y = 0; y < SIZE; y += 1) {
    for (let x = 0; x < SIZE; x += 1) {
      context.fillStyle = paint(x, y, random);
      context.fillRect(x, y, 1, 1);
    }
  }
  // CSP 只放行 data: 图片，所以用 toDataURL 而不是 blob。
  return `url(${canvas.toDataURL()})`;
}

const pick = (random: () => number, shades: readonly string[]) =>
  shades[Math.floor(random() * shades.length)];

/** 保留原版纹理，压低亮度，给按钮和标题栏上的白字留出对比度。 */
function block(face: typeof stone, light: number) {
  const pixel = blockTexture(face);
  return tile(0, (x, y) => {
    const rgba = pixel(x, y);
    return `rgb(${(rgba >>> 24) * light} ${((rgba >>> 16) & 255) * light} ${((rgba >>> 8) & 255) * light})`;
  });
}

export function installTextures() {
  const textures: Record<string, string> = {
    stone: block(stone, 0.86),
    deepslate: block(deepslate, 0.53),
    bamboo: tile(57, (x, y, random) => {
      const stalk = x % 4;
      if (y % 8 === 3) {
        return stalk === 3 ? "#1f5a12" : "#2a6b1a";
      }
      if (y % 8 === 4) {
        return stalk === 3 ? "#2f7a1c" : "#58ad36";
      }
      if (stalk === 3) {
        return "#2a6b1a";
      }
      if (stalk === 0) {
        return pick(random, ["#4fa32f", "#54a833"]);
      }
      return pick(random, ["#439429", "#3f8f27", "#47992c"]);
    }),
    redstone: tile(73, (_x, _y, random) => {
      const roll = random();
      if (roll < 0.07) {
        return "#ff6a55";
      }
      if (roll < 0.2) {
        return "#8f1a12";
      }
      return pick(random, ["#b3271d", "#ba2b20", "#a9241a", "#c02f23"]);
    }),
    plank: tile(89, (x, y, random) => {
      const board = y % 8;
      if (board === 7) {
        return "#5c4322";
      }
      const offset = y < 8 ? 5 : 12;
      if (x === offset) {
        return "#6a4e29";
      }
      return random() < 0.16
        ? "#8a6a3a"
        : pick(random, ["#a37f47", "#a9854c", "#9d7942"]);
    }),
    grain: tile(105, (_x, _y, random) => {
      const roll = random();
      if (roll < 0.1) {
        return "rgba(255, 255, 255, 0.045)";
      }
      if (roll < 0.26) {
        return "rgba(0, 0, 0, 0.16)";
      }
      return "rgba(0, 0, 0, 0)";
    }),
  };
  for (const [name, value] of Object.entries(textures)) {
    document.documentElement.style.setProperty(`--tex-${name}`, value);
  }
}
