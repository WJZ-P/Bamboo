/**
 * 「BAMBOO」方块字标：自己设计的 5×7 点阵字母，每个点画成一小块竹绿色的方块，
 * 上亮下暗，右下方带一层挤出来的厚度，最外面一圈黑描边。画在 canvas 上导出成图片。
 *
 * The BAMBOO block wordmark: an original 5×7 dot-matrix alphabet, each dot rendered as
 * a small bamboo-green block with a bevel, an extruded depth and a black outline.
 */

const LETTERS: Record<string, readonly string[]> = {
  B: ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."],
  A: [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
  M: ["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#"],
  O: [".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
};

const CELL = 5;
const GAP = 5;
const DEPTH = 3;
const ROWS = 7;
const COLUMNS = 5;

/** 从上到下七行的面色：上面嫩绿，下面深绿，中间两道竹节。 */
const FACE = ["#b4ec74", "#9be05f", "#84d04c", "#6fbf3f", "#5fae3c", "#4f9a30", "#438a28"];

let cached: { url: string; width: number; height: number } | null = null;

export function wordmark(text = "BAMBOO") {
  if (cached) {
    return cached;
  }
  const width = text.length * COLUMNS * CELL + (text.length - 1) * GAP + DEPTH + 2;
  const height = ROWS * CELL + DEPTH + 2;
  // 0 空，1 字面，2 厚度，3 描边。
  const layer = new Uint8Array(width * height);
  const row = new Uint8Array(width * height);
  const at = (x: number, y: number) =>
    x < 0 || y < 0 || x >= width || y >= height ? 0 : layer[x + y * width];

  [...text].forEach((letter, index) => {
    const glyph = LETTERS[letter];
    const left = 1 + index * (COLUMNS * CELL + GAP);
    glyph.forEach((line, gy) => {
      [...line].forEach((mark, gx) => {
        if (mark !== "#") {
          return;
        }
        for (let y = 0; y < CELL; y += 1) {
          for (let x = 0; x < CELL; x += 1) {
            const px = left + gx * CELL + x;
            const py = 1 + gy * CELL + y;
            layer[px + py * width] = 1;
            row[px + py * width] = gy;
          }
        }
      });
    });
  });

  // 厚度：字面往右下方挪 1 到 DEPTH 格，空着的地方填上。
  const face = layer.slice();
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      if (face[x + y * width] === 1) {
        continue;
      }
      for (let step = 1; step <= DEPTH; step += 1) {
        if (x - step >= 0 && y - step >= 0 && face[x - step + (y - step) * width] === 1) {
          layer[x + y * width] = 2;
          break;
        }
      }
    }
  }
  // 描边：挨着字的空格子。
  const solid = layer.slice();
  const filled = (x: number, y: number) =>
    x >= 0 && y >= 0 && x < width && y < height && solid[x + y * width] !== 0;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      if (solid[x + y * width] === 0 && (filled(x - 1, y) || filled(x + 1, y) || filled(x, y - 1) || filled(x, y + 1))) {
        layer[x + y * width] = 3;
      }
    }
  }

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  if (!context) {
    return { url: "", width, height };
  }
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const kind = layer[x + y * width];
      if (kind === 0) {
        continue;
      }
      let color = "#06140a";
      if (kind === 2) {
        color = at(x - 1, y) === 1 || at(x - 1, y - 1) === 1 ? "#1f5a14" : "#174a0f";
      } else if (kind === 1) {
        const gy = row[x + y * width];
        color = FACE[gy];
        // 每个小方块左上亮、右下暗；第三、第五行顶上压一道竹节。
        if (at(x, y - 1) !== 1) {
          color = "#e2fbb0";
        } else if (at(x - 1, y) !== 1) {
          color = "#c4f08a";
        } else if (at(x, y + 1) !== 1 || at(x + 1, y) !== 1) {
          color = "#35781f";
        } else if ((gy === 2 || gy === 5) && (y - 1) % CELL === 0) {
          color = "#3f8f27";
        }
      }
      context.fillStyle = color;
      context.fillRect(x, y, 1, 1);
    }
  }
  cached = { url: canvas.toDataURL(), width, height };
  return cached;
}
