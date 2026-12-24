/**
 * 按 UUID 画一张 8×8 的像素脸，不用联网取皮肤。
 *
 * 同一个 UUID 永远得到同一张脸：肤色、发色、发型、眼睛、嘴和胡子都从 UUID 的十六进制位
 * 里取。画法是自己定的一套规则，和任何现成的皮肤都没有关系。
 *
 * Draw an 8×8 pixel face from a UUID, with no network access. The same UUID always
 * gives the same face.
 */

const SIZE = 8;
const SKINS = ["#f6d2a9", "#eebb8c", "#d99e6e", "#b97a4c", "#8d5a34", "#6b4226"];
const HAIRS = ["#2a1d14", "#4a2f1b", "#7a4a22", "#b8762c", "#e3c05a", "#c9482b", "#3a3a44", "#dcdce4", "#2f7a22", "#6a3fc0"];
const EYES = ["#2c1e12", "#27549e", "#2f7a22", "#1f9aa6", "#6a3fc0"];

const cache = new Map<string, string>();

const shade = (hex: string, factor: number) => {
  const value = Number.parseInt(hex.slice(1), 16);
  const channel = (shift: number) =>
    Math.max(0, Math.min(255, Math.round(((value >> shift) & 255) * factor)));
  return `rgb(${channel(16)}, ${channel(8)}, ${channel(0)})`;
};

const digitsOf = (uuid: string) => {
  const digits = uuid.replaceAll("-", "") || "0";
  return (index: number) => Number.parseInt(digits[index % digits.length], 16) || 0;
};

/** 这张脸的头发和肤色，画 3D 小人的侧面和手用。 / The same face's hair and skin, for the doll. */
export function hairOf(uuid: string) {
  const at = digitsOf(uuid);
  return { hair: HAIRS[(at(1) * 3 + at(9)) % HAIRS.length], skin: SKINS[(at(0) + at(7)) % SKINS.length] };
}

export function avatarOf(uuid: string): string {
  const cached = cache.get(uuid);
  if (cached !== undefined) {
    return cached;
  }
  const canvas = document.createElement("canvas");
  canvas.width = SIZE;
  canvas.height = SIZE;
  const context = canvas.getContext("2d");
  if (!context) {
    return "";
  }

  const at = digitsOf(uuid);
  const { hair, skin } = hairOf(uuid);
  const eye = EYES[(at(2) + at(11)) % EYES.length];
  const style = at(3) % 5;
  const dot = (x: number, y: number, color: string) => {
    context.fillStyle = color;
    context.fillRect(x, y, 1, 1);
  };

  context.fillStyle = skin;
  context.fillRect(0, 0, SIZE, SIZE);
  // 下巴两角暗一点，脸才有体积。
  dot(0, 7, shade(skin, 0.86));
  dot(7, 7, shade(skin, 0.86));

  // 头发：头顶两行，再按发型加刘海或者鬓角。
  context.fillStyle = hair;
  context.fillRect(0, 0, SIZE, style === 4 ? 1 : 2);
  const dark = shade(hair, 0.78);
  for (let x = 0; x < SIZE; x += 1) {
    if ((at(12 + x) & 1) === 0) {
      dot(x, 0, dark);
    }
  }
  if (style === 0) {
    context.fillStyle = hair;
    context.fillRect(0, 2, SIZE, 1);
    dot(3, 2, skin);
    dot(4, 2, skin);
  } else if (style === 1) {
    context.fillStyle = hair;
    context.fillRect(0, 2, 3, 1);
    dot(0, 3, hair);
    dot(7, 2, hair);
  } else if (style === 2) {
    context.fillStyle = hair;
    context.fillRect(0, 2, 1, 5);
    context.fillRect(7, 2, 1, 5);
    context.fillRect(1, 2, 2, 1);
  } else if (style === 3) {
    dot(0, 2, hair);
    dot(7, 2, hair);
    dot(0, 3, dark);
    dot(7, 3, dark);
  }

  // 眼睛：一半的人有眼白，另一半只有两个点。
  if (at(4) % 2 === 0) {
    dot(1, 4, "#ffffff");
    dot(2, 4, eye);
    dot(5, 4, eye);
    dot(6, 4, "#ffffff");
  } else {
    dot(2, 4, eye);
    dot(5, 4, eye);
  }
  if (at(5) % 3 !== 0) {
    dot(3, 5, shade(skin, 0.84));
    dot(4, 5, shade(skin, 0.84));
  }

  // 嘴或者胡子。
  const mouth = at(6) % 4;
  if (mouth === 0) {
    context.fillStyle = hair;
    context.fillRect(1, 6, 6, 2);
    dot(3, 6, shade(skin, 0.7));
    dot(4, 6, shade(skin, 0.7));
  } else if (mouth === 1) {
    context.fillStyle = shade(skin, 0.6);
    context.fillRect(2, 6, 4, 1);
  } else if (mouth === 2) {
    dot(3, 6, "#a8443a");
    dot(4, 6, "#a8443a");
  } else {
    context.fillStyle = shade(skin, 0.66);
    context.fillRect(3, 6, 2, 1);
    dot(2, 5, shade(skin, 0.66));
    dot(5, 5, shade(skin, 0.66));
  }

  const url = canvas.toDataURL();
  cache.set(uuid, url);
  return url;
}
