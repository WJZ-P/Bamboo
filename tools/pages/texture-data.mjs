// 贴图来自 extract-textures.py。首行在顶部，透明像素也保留原始 RGB。
// The first row is the top of the image. Keep RGB even where alpha is zero.
import textures from "./textures.generated.json" with { type: "json" };

export function pixels(name, atlas = textures) {
  if (!Object.hasOwn(atlas, name)) throw new Error(`Unknown texture: ${name}`);
  const { palette, rows } = atlas[name];
  const width = rows[0].length, height = rows.length;
  const colors = palette.map(hex => Number.parseInt(hex, 16));
  const data = new Uint8Array(width * height * 4);
  const view = new DataView(data.buffer);
  for (let y = 0; y < height; y++) {
    if (rows[y].length !== width) throw new Error(`Invalid row in ${name}: ${y}`);
    for (let x = 0; x < width; x++) {
      const rgba = colors[rows[y].charCodeAt(x) - 33];
      if (rgba === undefined) throw new Error(`Invalid color in ${name}: ${x},${y}`);
      view.setUint32((y * width + x) * 4, rgba);
    }
  }
  return { width, height, data };
}
