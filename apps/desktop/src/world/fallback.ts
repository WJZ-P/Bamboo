/**
 * 没有 WebGL2 时的静态背景：一张低分辨率的像素天空，加三层山影和一条水面。
 * 用 canvas 2D 画一次，昼夜各一个样子，不做动画。
 *
 * The static backdrop used without WebGL2: a low-resolution pixel sky with three hill
 * silhouettes and a strip of water, drawn once on a 2D canvas.
 */

const BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

type Color = [number, number, number];

const mix = (a: Color, b: Color, t: number): Color => [
  a[0] + (b[0] - a[0]) * t,
  a[1] + (b[1] - a[1]) * t,
  a[2] + (b[2] - a[2]) * t,
];

function createRandom(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

/** 一条随机游走出来的山脊线，高度以像素计。 */
function ridge(width: number, seed: number, base: number, roughness: number) {
  const random = createRandom(seed);
  const heights: number[] = [];
  let height = base;
  let run = 0;
  let slope = 0;
  for (let x = 0; x < width; x += 1) {
    if (run <= 0) {
      run = 3 + Math.floor(random() * 9);
      slope = Math.floor(random() * 3) - 1;
    }
    run -= 1;
    if (random() < roughness) {
      height += slope;
    }
    height = Math.max(base - 14, Math.min(base + 18, height));
    heights.push(height);
  }
  return heights;
}

export function drawFallback(canvas: HTMLCanvasElement, cssWidth: number, cssHeight: number, day: boolean) {
  const scale = 4;
  const width = Math.max(1, Math.ceil(cssWidth / scale));
  const height = Math.max(1, Math.ceil(cssHeight / scale));
  canvas.width = width;
  canvas.height = height;
  canvas.style.width = `${width * scale}px`;
  canvas.style.height = `${height * scale}px`;
  const context = canvas.getContext("2d");
  if (!context) {
    return;
  }

  const zenith: Color = day ? [84, 148, 236] : [7, 9, 26];
  const horizon: Color = day ? [184, 222, 255] : [34, 44, 92];
  const horizonY = Math.round(height * 0.46);
  const image = context.createImageData(width, height);
  const random = createRandom(5);
  const stars = new Set<number>();
  if (!day) {
    for (let index = 0; index < (width * horizonY) / 90; index += 1) {
      stars.add(Math.floor(random() * width) + Math.floor(random() * horizonY * 0.9) * width);
    }
  }

  const layers = [
    { line: ridge(width, 11, horizonY - 20, 0.7), color: day ? [124, 168, 196] : [26, 34, 74] },
    { line: ridge(width, 23, horizonY - 9, 0.6), color: day ? [86, 142, 110] : [18, 26, 56] },
    { line: ridge(width, 37, horizonY - 2, 0.45), color: day ? [66, 124, 62] : [12, 20, 42] },
  ] as const;
  const water: Color = day ? [52, 120, 190] : [14, 28, 72];

  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const dither = (BAYER[(x & 3) + (y & 3) * 4] + 0.5) / 16;
      const up = Math.max(0, 1 - y / horizonY);
      const band = Math.min(1, Math.floor(Math.sqrt(up) * 10 + dither) / 10);
      let color = mix(horizon, zenith, band);
      if (stars.has(x + y * width)) {
        color = [220, 230, 255];
      }
      for (const layer of layers) {
        if (y >= layer.line[x]) {
          color = [...layer.color] as Color;
        }
      }
      if (y >= horizonY + 6) {
        const depth = Math.min(1, (y - horizonY - 6) / (height - horizonY));
        const ripple = (x + y * 3) % 11 === 0 ? 1.12 : 1;
        color = mix(water, mix(water, zenith, 0.5), depth).map((value) => value * ripple) as Color;
      }
      const offset = (x + y * width) * 4;
      image.data[offset] = color[0];
      image.data[offset + 1] = color[1];
      image.data[offset + 2] = color[2];
      image.data[offset + 3] = 255;
    }
  }
  context.putImageData(image, 0, 0);

  // 方形的太阳或月亮。
  const size = Math.max(6, Math.round(height / 12));
  const left = Math.round(width * 0.74);
  const top = Math.round(horizonY * 0.3);
  context.fillStyle = day ? "#ffe27a" : "#f4f8ff";
  context.fillRect(left, top, size, size);
  context.fillStyle = day ? "#fffce0" : "#e2e9f6";
  context.fillRect(left + 1, top + 1, size - 2, size - 2);
}
