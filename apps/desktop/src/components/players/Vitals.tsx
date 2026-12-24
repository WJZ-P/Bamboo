import styled from "styled-components";

import { INK, HEART, HEART_EMPTY, HEART_HALF, MEAT, BONE } from "../../art/things";

/** 一排十个的心和肉腿，和游戏里物品栏上面那排一样。画成一张图，几百人时也只是几张共用的图。 */
const strips = new Map<string, string>();

function strip(kind: "heart" | "food", halves: number, count = 10) {
  const key = `${kind}:${halves}:${count}`;
  const known = strips.get(key);
  if (known) return known;
  const canvas = document.createElement("canvas");
  canvas.width = count * 8 + 1;
  canvas.height = 9;
  const pen = canvas.getContext("2d");
  for (let slot = 0; slot < count && pen; slot += 1) {
    const left = halves - slot * 2;
    const rows = kind === "heart" ? (left >= 2 ? HEART : left === 1 ? HEART_HALF : HEART_EMPTY) : left >= 1 ? MEAT : BONE;
    rows.forEach((row, y) => [...row].forEach((char, x) => {
      if (char === ".") return;
      pen.fillStyle = INK[char];
      pen.fillRect(slot * 8 + x, y, 1, 1);
    }));
  }
  const url = canvas.toDataURL();
  strips.set(key, url);
  return url;
}

const Strip = styled.img`
  display: block;
  flex: none;
  height: 18px;
  image-rendering: pixelated;
`;

/** 血量。上限不是二十的，按比例画满十颗心，数字写真的。 */
export function Hearts({ value, max }: { value: number; max: number }) {
  // 剩一点点血也要看得到半颗心。 / A sliver of health still shows half a heart.
  const halves = value <= 0 ? 0 : Math.max(1, Math.round((value / Math.max(1, max)) * 20));
  return <Strip src={strip("heart", halves)} alt="" draggable={false} />;
}

export const Food = ({ value }: { value: number }) => <Strip src={strip("food", value)} alt="" draggable={false} />;

/** 一颗小心，放在字前面。 */
export const Heart = styled.img.attrs<{ $low?: boolean }>(({ $low }) => ({ src: strip("heart", $low ? 1 : 2, 1), alt: "", draggable: false }))`
  flex: none;
  width: 9px;
  height: 9px;
  image-rendering: pixelated;
`;
