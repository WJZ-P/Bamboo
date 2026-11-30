/**
 * 界面用的材质瓦片，全部用固定种子的随机数现画，写进 CSS 变量。
 *
 * 每张 16×16，用的时候按 2 倍平铺（`background-size: 32px`），所以一个纹素正好是一个
 * 美术像素。图案是自己设计的：石头是灰底加几块暗斑，深板岩带横向的层理，竹块是竖条加
 * 竹节，红石块是红底加亮晶粒，木板是横木纹加板缝，颗粒是给半透明面板用的一层淡噪点。
 *
 * UI tile textures, drawn from seeded noise at startup and exposed as CSS variables.
 * Every pattern is original; nothing is copied from game assets.
 */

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

/** 几块随机的暗斑：每个纹素归到离它最近的斑点，返回是不是在斑里。 */
function blotches(seed: number, count: number, radius: number) {
  const random = createRandom(seed);
  const spots = Array.from({ length: count }, () => [random() * SIZE, random() * SIZE] as const);
  return (x: number, y: number) =>
    spots.some(([spotX, spotY]) => {
      const dx = Math.min(Math.abs(x - spotX), SIZE - Math.abs(x - spotX));
      const dy = Math.min(Math.abs(y - spotY), SIZE - Math.abs(y - spotY));
      return dx * 0.7 + dy * 1.3 < radius;
    });
}

export function installTextures() {
  const stoneSpots = blotches(3, 5, 2.4);
  const textures: Record<string, string> = {
    stone: tile(26, (x, y, random) =>
      stoneSpots(x, y)
        ? pick(random, ["#5f5f5f", "#646464", "#5a5a5a"])
        : pick(random, ["#707070", "#767676", "#6b6b6b", "#7b7b7b"]),
    ),
    deepslate: tile(41, (_x, y, random) => {
      const layer = [0, 1, 0, 0, 2, 0, 1, 0, 0, 0, 2, 1, 0, 0, 1, 0][y];
      const shades = [
        ["#2b2b30", "#2f2f35", "#28282d"],
        ["#232327", "#26262b", "#202024"],
        ["#34343a", "#37373e", "#313137"],
      ][layer];
      return random() < 0.08 ? "#1c1c20" : pick(random, shades);
    }),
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
